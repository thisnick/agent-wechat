//! A photo, voice note, video or sticker sent as a reply carries only the original's server ID
//! (and its time) in `extcommoninfo/refermsg`. The official client looks that ID up among the
//! saved messages of the same chat, ignoring the time and `signature`, and shows the original's
//! sender. Do the same: never infer a sender from the XML or copy the original's content.
use crate::downloads::{
    MSG_TYPE_IMAGE, MSG_TYPE_STICKER, MSG_TYPE_SYSTEM_MIN, MSG_TYPE_VIDEO, MSG_TYPE_VOICE,
};
use crate::quotes::{canonical_partial_quote_text, child, leaf};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use wechat_profile::Message;
use wechat_protocol::quote_send::PartialQuoteText;

type Key = (String, String);

/// The chat, server ID, and optional `<partialtext>` this message replies to, when it is a reply
/// of a supported kind.
fn reference(msg: &Message) -> Option<(Key, Option<PartialQuoteText>)> {
    let payload = match msg.message_type {
        MSG_TYPE_STICKER => "emoji",
        MSG_TYPE_IMAGE => "img",
        MSG_TYPE_VOICE => "voicemsg",
        MSG_TYPE_VIDEO => "videomsg",
        _ => return None,
    };
    let thread = msg.peer.as_deref()?;
    let xml = crate::message_summary::strip_group_sender_prefix(
        Some(thread),
        msg.sender.as_deref(),
        msg.content.text.as_deref()?,
    )
    .trim();
    if xml.len() > 256 * 1024 || !xml.contains("<refermsg") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("msg") || root.tag_name().namespace().is_some() {
        return None;
    }
    child(root, payload)?;
    let node = child(child(root, "extcommoninfo")?, "refermsg")?;
    let server = super::exact_server(leaf(child(node, "svrid")?)?.trim())?;
    if msg.server_message_id.as_ref() == Some(&server) {
        return None;
    }
    let partial = if msg.message_type == MSG_TYPE_VOICE {
        None
    } else {
        child(node, "partialtext").and_then(|p| PartialQuoteText::parse_xml(&xml[p.range()]))
    };
    Some(((thread.to_owned(), server), partial))
}

pub(super) fn attach(mut row: Value, quote: Option<Value>) -> Value {
    if let Some(quote) = quote {
        if row.get("recall").is_none() {
            row["quote"] = quote;
        }
    }
    row
}

/// Keep this optional lookup separate from mandatory app quote recall checks.
/// If a shard is unreadable, discard all partial matches for that batch.
pub(super) fn resolve(
    core: &crate::Core,
    account: &str,
    messages: &[Message],
    own: Option<&str>,
    reader: &wechat_profile::ProfileReader,
) -> BTreeMap<usize, Value> {
    let refs: Vec<_> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let (target, partial) = reference(m)?;
            Some((i, target, partial))
        })
        .collect();
    let targets: Vec<_> = refs
        .iter()
        .map(|(_, target, _)| target.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut matches: BTreeMap<Key, Option<(Message, String, bool)>> = BTreeMap::new();
    for chunk in targets.chunks(200) {
        let Ok(recalled) = core.store.recalled_targets(account, chunk) else {
            continue;
        };
        let mut batch: BTreeMap<Key, Option<(Message, String, bool)>> = BTreeMap::new();
        let result = reader.visit_messages_by_server_ids::<anyhow::Error>(chunk, own, |original| {
            let (Some(thread), Some(server)) = (&original.peer, &original.server_message_id) else {
                return Ok(());
            };
            let key = (thread.clone(), server.clone());
            let pending = super::pending_own(&original);
            let cleared = recalled.contains(&key)
                || super::official_recall(&original).is_some()
                || (pending && core.observe_profile_recall(account, &original)?.is_some());
            let server = server.clone();
            // A second row with the same ID makes the reference ambiguous.
            batch
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| Some((original, server, cleared)));
            Ok(())
        });
        if result.is_ok() {
            matches.extend(batch);
        }
    }
    refs.into_iter()
        .filter_map(|(i, target, partial)| {
            let (original, server, cleared) = matches.get(&target)?.as_ref()?;
            Some((i, quote(original, server, *cleared, partial.as_ref())?))
        })
        .collect()
}

fn quote(
    original: &Message,
    server: &str,
    cleared: bool,
    partial: Option<&PartialQuoteText>,
) -> Option<Value> {
    let kind = original.message_type;
    if cleared {
        // The row's type, as the API lists it: the original's, or the recall notice's once the
        // official row has been replaced and the original's type is no longer stored.
        return Some(json!({"serverId": server, "type": kind, "state": "recalled"}));
    }
    let sender = original.sender.as_deref()?;
    if sender.is_empty() || !(1..MSG_TYPE_SYSTEM_MIN).contains(&kind) {
        return None;
    }
    // The reply carries no embedded body. Only return attribution, plus a verified partial
    // excerpt when the reply itself carried a matching `<partialtext>` descriptor.
    let mut value = json!({
        "serverId": server, "type": kind, "state": "missing",
        "senderId": sender,
        "direction": if original.outgoing? { "outgoing" } else { "incoming" }
    });
    if let Some(partial) = partial {
        if let Some(resolved) = canonical_partial_quote_text(original).and_then(|text| {
            partial
                .resolve(&text)
                .filter(|r| r.text.len() <= 16384)
                .map(|r| (r.text.to_owned(), r.truncated_before, r.truncated_after))
        }) {
            value["partial"] = json!({
                "text": resolved.0,
                "truncatedBefore": resolved.1,
                "truncatedAfter": resolved.2,
            });
        }
    }
    Some(value)
}
