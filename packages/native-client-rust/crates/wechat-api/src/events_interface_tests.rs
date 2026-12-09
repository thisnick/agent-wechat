//! Generates `interfaces/http/events.txt`, the reviewed listing of the
//! account event log: every event kind, whether it is for consumers or only
//! diagnostic, and every field of each consumer kind's data. See
//! `interfaces/README.md` for the line format.
//!
//! The kinds are `wechat_store::EventKind`, whose doc comments describe them.
//! The fields come from each payload type's JSON schema, which `schemars`
//! derives from the serde attributes, so the listing follows the wire format.
use crate::{
    event_catalogue::payloads,
    schema_listing::{check_file, describe, literal, Direction, Row, Walker},
};
use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use wechat_store::{EventAudience, EventKind};

const HEADER: &str = "# Account event log (`/v1/accounts/{a}/events` and `/events/stream`). Generated from wechat_store::EventKind and the payload types in crates/wechat-api/src/event_catalogue.rs; do not edit.\n# Run `pnpm interfaces` after changing an event kind or payload. Format: ITEM | ATTRIBUTES | DOC\n# `event KIND` is the value of `kind`; `event KIND.field` is a field of `data`. `consumer` kinds are documented and typed; `diagnostic` kinds carry untyped data that may change or disappear without notice.\n# `nullable` means JSON null is sent; a field that is not `required` is sometimes omitted. Clients must ignore kinds and fields they do not know.\n";

/// Each kind's doc comment, from the schema of `EventKind`.
fn kind_docs() -> BTreeMap<String, String> {
    let schema = SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<EventKind>()
        .to_value();
    schema["oneOf"]
        .as_array()
        .expect("EventKind is a list of named values")
        .iter()
        .map(|variant| {
            (
                literal(&variant["const"]),
                describe(variant.get("description")),
            )
        })
        .collect()
}

/// Drops `null` from each optional field that serde omits instead of sending
/// as null, so `nullable` in the listing means null is really sent. A field
/// that sends null when it has no value is marked `x-sends-null`.
fn omitted_not_null(schema: &mut Value) {
    match schema {
        Value::Object(object) => {
            let required: Vec<String> = object
                .get("required")
                .and_then(Value::as_array)
                .map(|names| names.iter().map(literal).collect())
                .unwrap_or_default();
            if let Some(Value::Object(properties)) = object.get_mut("properties") {
                for (key, property) in properties.iter_mut() {
                    let sends_null = property.get("x-sends-null") == Some(&Value::Bool(true));
                    if !required.contains(key) && !sends_null {
                        strip_null(property);
                    }
                }
            }
            object.values_mut().for_each(omitted_not_null);
        }
        Value::Array(items) => items.iter_mut().for_each(omitted_not_null),
        _ => {}
    }
}

fn strip_null(property: &mut Value) {
    let Some(object) = property.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(types)) = object.get_mut("type") {
        types.retain(|kind| kind != "null");
        if types.len() == 1 {
            let only = types[0].clone();
            object.insert("type".into(), only);
        }
    }
    if let Some(Value::Array(branches)) = object.get_mut("anyOf") {
        branches.retain(|branch| branch.get("type").and_then(Value::as_str) != Some("null"));
        if branches.len() == 1 {
            let Some(Value::Object(only)) = branches.pop() else {
                return;
            };
            object.remove("anyOf");
            for (key, value) in only {
                object.entry(key).or_insert(value);
            }
        }
    }
}

fn listing() -> String {
    let docs = kind_docs();
    let payloads: BTreeMap<&str, _> = payloads()
        .into_iter()
        .map(|payload| (payload.kind.as_str(), payload))
        .collect();
    let mut rows = Vec::new();
    for kind in EventKind::ALL {
        let item = format!("event {}", kind.as_str());
        let doc = docs[kind.as_str()].clone();
        if kind.audience() == EventAudience::Diagnostic {
            rows.push(Row {
                item,
                attributes: vec!["diagnostic".into(), "data untyped".into()],
                doc,
            });
            continue;
        }
        let payload = &payloads[kind.as_str()];
        let mut root = (payload.schema)();
        omitted_not_null(&mut root);
        let defs = root
            .get("$defs")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut walker = Walker::new(&defs, Direction::Server);
        walker.rows.push(Row {
            item: item.clone(),
            attributes: vec!["consumer".into(), format!("data {}", payload.type_name)],
            doc,
        });
        let mut body: Map<String, Value> = root.as_object().cloned().unwrap_or_default();
        body.remove("$defs");
        let shape = walker.normalize(&Value::Object(body));
        let branches = shape
            .schema
            .get("oneOf")
            .or_else(|| shape.schema.get("anyOf"))
            .and_then(Value::as_array)
            .cloned();
        match branches {
            Some(branches) => walker.union(&item, &branches),
            None => walker.properties(&item, &shape.schema),
        }
        rows.extend(walker.rows);
    }
    rows.sort_by(|a, b| a.item.cmp(&b.item));
    let mut text = HEADER.to_owned();
    for row in rows {
        text.push_str(&row.render());
        text.push('\n');
    }
    text
}

#[test]
fn events_interface_listing_is_current() {
    check_file("events.txt", &listing());
}

#[test]
fn events_listing_rows_have_unique_sorted_items() {
    let listing = listing();
    let items = listing
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split(" | ").next().unwrap())
        .collect::<Vec<_>>();
    assert!(
        items.windows(2).all(|pair| pair[0] < pair[1]),
        "rows must be sorted by item with no repeats"
    );
}

#[test]
fn events_listing_types_consumer_kinds_and_marks_diagnostic_ones() {
    let listing = listing();
    for expected in [
        "event message.committed | consumer, data MessageCommittedEvent | ",
        "event message.committed.messageId | string, required | ",
        "event message.recalled.messageId | string | ",
        "event send.updated | consumer, data SendUpdatedEvent | ",
        "event moment_notice.committed | consumer, data MomentNotice | ",
        "event account.push | diagnostic, data untyped | ",
    ] {
        assert!(
            listing.lines().any(|line| line.starts_with(expected)),
            "missing row {expected}"
        );
    }
    assert!(
        !listing.contains("event account.push."),
        "diagnostic data is not listed"
    );
}
