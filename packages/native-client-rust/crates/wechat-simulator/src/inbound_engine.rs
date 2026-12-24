//! Inbound text and quoted-text messages in the synthetic service.
//!
//! Plain messages arrive as type-1 `AddMsg` items; replies with `reply_to`
//! arrive as type-49 subtype-57 `<msg><appmsg><refermsg>` items, optionally
//! carrying a verified `<partialtext>` selection, stamped from the simulator's
//! virtual clock.
use super::*;
use wechat_protocol::quote_send::{quote_xml, PartialQuoteText, QuoteReference};

const MSG_TYPE_TEXT: u32 = 1;
const MSG_TYPE_APP: u32 = 49;

pub(super) struct InboundParams<'a> {
    pub(super) account: &'a str,
    pub(super) peer: &'a str,
    pub(super) body: &'a str,
    pub(super) self_sent: bool,
    pub(super) notify: bool,
    pub(super) sender: Option<&'a str>,
    pub(super) reply_to: Option<&'a str>,
    pub(super) partial: Option<&'a InboundQuotePartial>,
}

fn proto_text(fields: &[p::Field], field: u32) -> Result<String> {
    Ok(std::str::from_utf8(p::data(fields, field)?)?.into())
}

fn proto_sk(fields: &[p::Field], field: u32) -> Result<String> {
    proto_text(&p::decode(p::data(fields, field)?)?, 1)
}

fn validate_reply_to(reply_to: &str) -> Result<()> {
    let server_id: u64 = reply_to
        .parse()
        .context(wechat_error::codes::INVALID_QUOTE_REFERENCE)?;
    ensure!(
        server_id > 0 && server_id.to_string() == reply_to,
        wechat_error::codes::INVALID_QUOTE_REFERENCE
    );
    Ok(())
}

fn resolve_partial(
    canonical: &str,
    selection: Option<&InboundQuotePartial>,
) -> Result<Option<PartialQuoteText>> {
    let Some(selection) = selection else {
        return Ok(None);
    };
    ensure!(
        !selection.text.is_empty()
            && selection.text.len() <= 16 * 1024
            && selection.text != canonical
            && selection.text.chars().all(|c| {
                (!c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                    && !matches!(c, '\u{fffe}' | '\u{ffff}')
            }),
        wechat_error::codes::INVALID_QUOTE_PARTIAL_TEXT
    );
    let first_char = selection
        .text
        .chars()
        .next()
        .context(wechat_error::codes::INVALID_QUOTE_PARTIAL_TEXT)?;
    let step = first_char.len_utf8();
    let target_index = selection.occurrence.unwrap_or(0) as usize;
    let mut seen = 0usize;
    let mut start_byte = None;
    let mut search_from = 0usize;
    while let Some(rel) = canonical[search_from..].find(&selection.text) {
        let pos = search_from + rel;
        if seen == target_index {
            start_byte = Some(pos);
        }
        seen += 1;
        if selection.occurrence.is_none() {
            if seen > 1 {
                bail!(wechat_error::codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS);
            }
        } else if seen > target_index {
            break;
        }
        search_from = pos + step;
    }
    let start_byte = start_byte.context(wechat_error::codes::QUOTE_PARTIAL_TEXT_NOT_FOUND)?;
    let partial =
        PartialQuoteText::from_byte_range(canonical, start_byte, start_byte + selection.text.len())
            .context(wechat_error::codes::INVALID_QUOTE_PARTIAL_TEXT)?;
    Ok(Some(partial))
}

fn build_quoted_xml(tx: &Connection, params: &InboundParams<'_>, reply_to: &str) -> Result<String> {
    let raw: String = tx
        .query_row(
            "SELECT command FROM messages WHERE account=?1 AND server_id=?2",
            params![params.account, reply_to],
            |row| row.get(0),
        )
        .optional()?
        .context(wechat_error::codes::QUOTE_TARGET_UNAVAILABLE)?;
    let command: SyncCommand = serde_json::from_str(&raw)?;
    let fields = p::decode(&command.payload)?;
    let orig_from = proto_sk(&fields, 2)?;
    let orig_to = proto_sk(&fields, 3)?;
    let orig_kind = p::scalar(&fields, 4)?;
    let orig_time = u32::try_from(p::scalar(&fields, 9)?)
        .context(wechat_error::codes::QUOTE_CONTENT_UNAVAILABLE)?;

    let own_user = own(params.account);
    let same_thread = (orig_from == params.peer && orig_to == own_user)
        || (orig_from == own_user && orig_to == params.peer);
    ensure!(same_thread, wechat_error::codes::QUOTE_TARGET_UNAVAILABLE);
    ensure!(
        orig_kind == u64::from(MSG_TYPE_TEXT),
        wechat_error::codes::UNSUPPORTED_QUOTE_TYPE
    );
    let orig_body = proto_sk(&fields, 5)?;

    let (refer_from, refer_chat, refer_display_name, refer_content) =
        if params.peer.ends_with("@chatroom") {
            if orig_from == own_user {
                (
                    if params.self_sent {
                        own_user.clone()
                    } else {
                        params.peer.to_owned()
                    },
                    own_user.clone(),
                    groups::label(&own_user).to_owned(),
                    orig_body,
                )
            } else {
                let (orig_sender, stripped) = orig_body
                    .split_once(":\n")
                    .context(wechat_error::codes::QUOTE_CONTENT_UNAVAILABLE)?;
                (
                    params.peer.to_owned(),
                    orig_sender.to_owned(),
                    groups::label(orig_sender).to_owned(),
                    stripped.to_owned(),
                )
            }
        } else {
            (
                orig_from.clone(),
                orig_from.clone(),
                groups::label(&orig_from).to_owned(),
                orig_body,
            )
        };

    let partial_text = resolve_partial(&refer_content, params.partial)?;
    let reference = QuoteReference {
        message_type: i32::try_from(MSG_TYPE_TEXT)?,
        server_id: reply_to.to_owned(),
        from_user: refer_from,
        chat_user: refer_chat,
        display_name: refer_display_name,
        content: refer_content,
        created_at: orig_time,
        msg_source: None,
        partial_text,
    };
    let xml_sender = if params.self_sent {
        own_user.as_str()
    } else {
        params.sender.unwrap_or(params.peer)
    };
    let inner = quote_xml(xml_sender, params.body, &reference)?;
    Ok(format!("<msg>{inner}</msg>"))
}

pub(super) fn receive(db: &mut Connection, params: InboundParams<'_>) -> Result<()> {
    let envelope = if params.self_sent {
        validate_destination(db, params.account, params.peer)?;
        ensure!(params.sender.is_none(), "sender_requires_group");
        String::new()
    } else {
        group_envelope(db, params.account, params.peer, params.sender)?
    };
    ensure!(
        !params.body.is_empty() && params.body.len() <= 64 * 1024,
        "invalid_message"
    );
    match params.reply_to {
        Some(reply_to) => validate_reply_to(reply_to)?,
        None => ensure!(
            params.partial.is_none(),
            wechat_error::codes::INVALID_QUOTE_REFERENCE
        ),
    }
    seed(db, params.account)?;
    let tx = db.transaction()?;
    let time = clock(&tx)?;
    let (kind, payload) = match params.reply_to {
        Some(reply_to) => (
            MSG_TYPE_APP,
            format!("{envelope}{}", build_quoted_xml(&tx, &params, reply_to)?),
        ),
        None => (MSG_TYPE_TEXT, format!("{envelope}{}", params.body)),
    };
    let (from, to) = if params.self_sent {
        (own(params.account), params.peer.to_owned())
    } else {
        (params.peer.to_owned(), own(params.account))
    };
    let (_, command) = store_message(
        &tx,
        params.account,
        kind,
        &from,
        &to,
        (payload.as_bytes(), "<msgsource/>"),
        time,
    )?;
    append(&tx, params.account, &command)?;
    if params.notify {
        notify(&tx, params.account, 1)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial(text: &str, occurrence: Option<u32>) -> InboundQuotePartial {
        InboundQuotePartial {
            text: text.into(),
            occurrence,
        }
    }

    #[test]
    fn validate_reply_to_rejects_malformed_ids() {
        for bad in ["", "0", "01", "-5", "abc", "123 "] {
            let err = validate_reply_to(bad).unwrap_err();
            assert!(
                wechat_error::codes::INVALID_QUOTE_REFERENCE.is_in(&err),
                "expected INVALID_QUOTE_REFERENCE for {bad:?}"
            );
        }
        assert!(validate_reply_to("9007199254740995").is_ok());
    }

    #[test]
    fn resolve_partial_handles_occurrences_overlaps_utf8_and_rejections() {
        let overlap = resolve_partial("aaa", Some(&partial("aa", Some(1))))
            .unwrap()
            .unwrap();
        assert_eq!(overlap.start, 'a');
        assert_eq!(overlap.start_index, 1);
        assert_eq!(overlap.end, 'a');
        assert_eq!(overlap.end_index, 2);

        let cjk = resolve_partial(
            "周二下午三点🚇见，或者五点见",
            Some(&partial("三点🚇", None)),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cjk.start, '三');
        assert_eq!(cjk.end, '🚇');

        let newline_ok = resolve_partial(
            "line one\nline two\nline three",
            Some(&partial("one\nline", None)),
        );
        assert!(newline_ok.unwrap().is_some());

        for bad in ["", "full text", "bad\u{0007}bell", "bad\u{ffff}char"] {
            let err = resolve_partial("full text", Some(&partial(bad, None))).unwrap_err();
            assert!(
                wechat_error::codes::INVALID_QUOTE_PARTIAL_TEXT.is_in(&err),
                "expected INVALID_QUOTE_PARTIAL_TEXT for {bad:?}"
            );
        }

        let missing = resolve_partial("hello world", Some(&partial("absent", None))).unwrap_err();
        assert!(wechat_error::codes::QUOTE_PARTIAL_TEXT_NOT_FOUND.is_in(&missing));

        let out_of_range = resolve_partial("aaa", Some(&partial("aa", Some(2)))).unwrap_err();
        assert!(wechat_error::codes::QUOTE_PARTIAL_TEXT_NOT_FOUND.is_in(&out_of_range));

        let ambiguous = resolve_partial("aaa", Some(&partial("aa", None))).unwrap_err();
        assert!(wechat_error::codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS.is_in(&ambiguous));
    }
}
