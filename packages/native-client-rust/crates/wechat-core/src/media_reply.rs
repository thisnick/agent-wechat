//! Some replies carry a media payload and just an ID and timestamp for the
//! target. Never infer a sender from the XML or copy the target's content.
use crate::downloads::{MSG_TYPE_IMAGE, MSG_TYPE_STICKER, MSG_TYPE_SYSTEM_MIN, MSG_TYPE_VIDEO};
use crate::quotes::{child, leaf};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use wechat_profile::Message;

// Photo and video replies have been observed with a reference time three
// seconds later than the matching local row. Never match by time alone.
const MAX_SKEW_SECONDS: u64 = 3;

type Key = (String, String);

struct Reference {
    target: Key,
    created: i64,
}

fn reference(msg: &Message) -> Option<Reference> {
    let payload = match msg.message_type {
        MSG_TYPE_STICKER => "emoji",
        MSG_TYPE_IMAGE => "img",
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
    let created = leaf(child(node, "createtime")?)?
        .trim()
        .parse::<i64>()
        .ok()?;
    if created <= 0
        || created > msg.create_time.saturating_add(MAX_SKEW_SECONDS as i64)
        || msg.server_message_id.as_ref() == Some(&server)
    {
        return None;
    }
    Some(Reference {
        target: (thread.to_owned(), server),
        created,
    })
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
        .filter_map(|(i, m)| Some((i, reference(m)?)))
        .collect();
    let targets: Vec<_> = refs
        .iter()
        .map(|(_, r)| r.target.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut matches = BTreeMap::new();
    for chunk in targets.chunks(200) {
        let Ok(recalled) = core.store.recalled_targets(account, chunk) else {
            continue;
        };
        let mut batch = BTreeMap::new();
        let result = reader.visit_messages_by_server_ids::<anyhow::Error>(chunk, own, |original| {
            let (Some(thread), Some(server)) = (&original.peer, &original.server_message_id) else {
                return Ok(());
            };
            let key = (thread.clone(), server.clone());
            let pending = original.outgoing == Some(true)
                && matches!(original.raw_fields.get("status"), Some(wechat_profile::SqlValue::Integer(n)) if n == "7");
            let cleared = recalled.contains(&key) || super::official_recall(&original).is_some()
                || (pending && core.observe_profile_recall(account, &original)?.is_some());
            // A second observation makes the ID ambiguous, even if only one time matches.
            batch.entry(key).and_modify(|entry| *entry = None)
                .or_insert_with(|| Some((original.create_time, quote(&original, server, cleared)?)));
            Ok(())
        });
        if result.is_ok() {
            matches.extend(batch);
        }
    }
    refs.into_iter()
        .filter_map(|(i, r)| {
            let (created, quote) = matches.get(&r.target)?.as_ref()?;
            (created.abs_diff(r.created) <= MAX_SKEW_SECONDS).then(|| (i, quote.clone()))
        })
        .collect()
}

fn quote(original: &Message, server: &str, cleared: bool) -> Option<Value> {
    let kind = original.message_type;
    if cleared {
        return Some(json!({"serverId": server, "type": kind, "state": "recalled"}));
    }
    let sender = original.sender.as_deref()?;
    if sender.is_empty() || !(1..MSG_TYPE_SYSTEM_MIN).contains(&kind) {
        return None;
    }
    // The reply carries no embedded body. Only return attribution.
    Some(json!({
        "serverId": server, "type": kind, "state": "missing",
        "senderId": sender,
        "direction": if original.outgoing? { "outgoing" } else { "incoming" }
    }))
}
