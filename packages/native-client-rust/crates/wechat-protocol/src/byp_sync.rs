//! `bypsync` (CGI 3673), the sync stream that carries WeChat ClawBot
//! (`@weclaw`) chats. The official client runs it for a ReliableNotify with
//! action 2. It has its own position, separate from the message SyncKey.
use crate::{protobuf as p, wire, AccountState, Service, ServiceRejected};
use anyhow::{ensure, Context, Result};

/// The command number of `bypsync`.
pub const CGI: u16 = 3673;
/// The short-link path of `bypsync`.
pub const PATH: &str = "/cgi-bin/micromsg-bin/bypsync";
/// The selector that carries ClawBot chats.
pub const CLAWBOT_SELECTOR: u32 = 24;
/// The scene of a sync started by a notice.
const SCENE_NOTIFIED: u64 = 3;
/// The item command that adds a message.
const ADD_MESSAGE: u64 = 1;

/// Whether this chat is a WeChat ClawBot chat.
pub fn is_clawbot_chat(id: &str) -> bool {
    id.ends_with("@weclaw")
}

/// One accepted page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BypSyncPage {
    /// The position to send with the next request.
    pub position: Vec<u8>,
    /// Whether the server has more for this selector.
    pub more: bool,
    /// The ClawBot messages, encoded as NewSync's command 5 carries them.
    pub messages: Vec<Vec<u8>>,
    /// The raw items that are no ClawBot message: other commands and chats, and
    /// items this build cannot read. One of them never holds up the page.
    pub skipped: Vec<Vec<u8>>,
}

/// The request for the page after `position`, which is empty the first time.
pub fn request(state: &AccountState, position: &[u8]) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(CLAWBOT_SELECTOR)),
        p::bytes(3, position),
        p::uint(4, SCENE_NOTIFIED),
    ])
}

/// Read a reply. A refusal, or a reply without a position, is an error and
/// leaves the position unchanged.
pub fn response(raw: &[u8]) -> Result<BypSyncPage> {
    let fields = p::decode(raw)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    if let Some(p::Value::Varint(code)) = p::optional(&base, 1)? {
        ServiceRejected::check(Service::ClawBot, *code as u32 as i32)?;
    }
    let position = p::optional_data(&fields, 3)?
        .filter(|position| !position.is_empty())
        .context("ClawBot sync reply has no position")?
        .to_vec();
    let mut page = BypSyncPage {
        position,
        more: false,
        messages: Vec::new(),
        skipped: Vec::new(),
    };
    for field in &fields {
        match (&field.value, field.number) {
            (p::Value::Varint(selector), 2) => {
                page.more |= *selector == u64::from(CLAWBOT_SELECTOR);
            }
            (p::Value::Bytes(item), 4) => match message(item) {
                Ok(Some(message)) => page.messages.push(message),
                Ok(None) | Err(_) => page.skipped.push(item.clone()),
            },
            _ => {}
        }
    }
    Ok(page)
}

/// The message in one item, or nothing for another command or chat.
fn message(item: &[u8]) -> Result<Option<Vec<u8>>> {
    let item = p::decode(item)?;
    if p::scalar(&item, 2)? != ADD_MESSAGE {
        return Ok(None);
    }
    let added = p::decode(p::data(&item, 3)?)?;
    let chat = std::str::from_utf8(p::data(&added, 2)?)?;
    if !is_clawbot_chat(chat) {
        return Ok(None);
    }
    let message = p::data(&added, 1)?;
    ensure!(!message.is_empty(), "Empty ClawBot message");
    Ok(Some(message.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-written wire bytes, not produced by this crate's encoder: base
    /// response 0, more for selector 24, position `{24: 7}` and one message in
    /// the chat `b@weclaw`.
    const REPLY: &str = "0a020800\
        1018\
        1a060a0408181007\
        2215081810011a0f0a03080f10120862407765636c6177";

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn reads_position_continuation_and_clawbot_messages() {
        let page = response(&hex(REPLY)).unwrap();
        assert_eq!(page.position, hex("0a0408181007"));
        assert!(page.more);
        assert_eq!(page.messages, [hex("080f10")]);
        assert!(page.skipped.is_empty());
    }

    #[test]
    fn keeps_what_is_no_clawbot_message_apart() {
        let item = |command: u64, chat: &str| {
            let added = p::message(&[p::bytes(1, &[8, 1]), p::bytes(2, chat.as_bytes())]).unwrap();
            let item = [p::uint(1, 24), p::uint(2, command), p::bytes(3, &added)];
            p::bytes(4, &p::message(&item).unwrap())
        };
        let reply = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(3, &[10, 0]),
            item(1, "other@finder"),
            item(2, "bot@weclaw"),
            // No command, and no protobuf at all.
            p::bytes(4, &p::uint(1, 24)),
            p::bytes(4, &[0xff]),
            item(1, "bot@weclaw"),
        ])
        .unwrap();
        let page = response(&reply).unwrap();
        assert_eq!((page.messages.len(), page.more), (1, false));
        assert_eq!(page.skipped.len(), 4);
        assert_eq!(page.skipped[2..], [p::uint(1, 24), vec![0xff]]);
    }

    #[test]
    fn a_refusal_or_a_missing_position_is_an_error() {
        let refused = p::message(&[p::bytes(1, &p::int32(1, -13)), p::bytes(3, &[10, 0])]).unwrap();
        assert!(crate::is_session_rejected(&response(&refused).unwrap_err()));
        assert!(response(&p::bytes(1, &p::uint(1, 0))).is_err());
    }
}
