use super::*;

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn outer(record: &str) -> String {
    format!("<msg><appmsg><title>Fixture</title><type>19</type><recorditem>{}</recorditem></appmsg></msg>", escape(record))
}

fn record(items: &str) -> String {
    format!("<recordinfo><datalist>{items}</datalist></recordinfo>")
}

fn text_item(sender: &str, body: &str) -> String {
    format!(
        "<dataitem datatype=\"1\"><datadesc>{}</datadesc><sourcename>{}</sourcename></dataitem>",
        escape(body),
        escape(sender)
    )
}

fn nested(title: &str, inner: &str) -> String {
    format!(
        "<dataitem datatype=\"17\"><datatitle>{title}</datatitle><recordxml>{}</recordxml></dataitem>",
        escape(inner)
    )
}

fn history(xml: &str) -> ChatHistory {
    read(xml).unwrap().history.unwrap()
}

fn ids(items: &[ChatHistoryItem]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        out.push(item.id.clone());
        if let Some(children) = &item.items {
            out.extend(ids(children));
        }
    }
    out
}

#[test]
fn item_ids_are_positions_at_each_level() {
    let inner = record(&(text_item("Carol", "c0") + &text_item("Dan", "c1")));
    let deeper = record(&nested("Deeper", &record(&text_item("Eve", "d0"))));
    let items = text_item("Alice", "a")
        + &nested("Team", &inner)
        + &text_item("Bob", "b")
        + &nested("Second", &deeper);
    let parsed = history(&outer(&record(&items)));
    assert_eq!(
        ids(&parsed.items),
        ["0", "1", "1_0", "1_1", "2", "3", "3_0", "3_0_0"]
    );
    assert_eq!(parsed.title.as_deref(), Some("Fixture"));
    assert!(!parsed.truncated);
    let team = &parsed.items[1];
    assert_eq!(team.kind, ChatHistoryItemKind::ChatHistory);
    assert_eq!(team.title.as_deref(), Some("Team"));
    assert_eq!(team.items.as_ref().unwrap()[1].text.as_deref(), Some("c1"));
}

#[test]
fn fields_are_read_from_the_item_and_its_source() {
    let items = concat!(
        "<dataitem datatype=\"8\" dataid=\"abc\">",
        "<datatitle>report.pdf</datatitle><datafmt>pdf</datafmt><datasize>31457280</datasize>",
        "<sourcetime>2026-01-01 12:00</sourcetime><srcMsgCreateTime>1767268800</srcMsgCreateTime>",
        "<cdndataurl>private-transport</cdndataurl><cdndatakey>private-key</cdndatakey>",
        "<dataitemsource><fromusr>wxid_alice</fromusr><sourcename>Alice</sourcename></dataitemsource>",
        "</dataitem>",
        "<dataitem datatype=\"4\"><duration>12</duration><datasize>2048</datasize></dataitem>",
        "<dataitem datatype=\"5\"><datatitle>Article</datatitle><link>https://example.com/a?b=1</link></dataitem>",
        "<dataitem datatype=\"5\"><link>javascript:alert(1)</link></dataitem>",
        "<dataitem datatype=\"99\"><datadesc>new kind</datadesc></dataitem>",
        "<dataitem><datadesc>no type</datadesc></dataitem>",
    );
    let parsed = history(&outer(&record(items)));
    let file = &parsed.items[0];
    assert_eq!(file.kind, ChatHistoryItemKind::File);
    assert_eq!(file.data_type, Some(8));
    assert_eq!(file.sender_name.as_deref(), Some("Alice"));
    assert_eq!(file.sender_id.as_deref(), Some("wxid_alice"));
    assert_eq!(file.sent_at_unix, Some(1_767_268_800));
    assert_eq!(file.sent_at_text.as_deref(), Some("2026-01-01 12:00"));
    assert_eq!(file.title.as_deref(), Some("report.pdf"));
    assert_eq!(file.file_extension.as_deref(), Some("pdf"));
    assert_eq!(file.advertised_byte_length, Some(31_457_280));
    assert_eq!(file.duration_seconds, None);
    let printed = format!("{parsed:?}");
    assert!(
        !printed.contains("private") && !printed.contains("abc"),
        "{printed}"
    );
    let video = &parsed.items[1];
    assert_eq!(video.kind, ChatHistoryItemKind::Video);
    assert_eq!(video.duration_seconds, Some(12));
    assert_eq!(
        parsed.items[2].url.as_deref(),
        Some("https://example.com/a?b=1")
    );
    assert_eq!(parsed.items[3].url, None);
    assert_eq!(parsed.items[4].kind, ChatHistoryItemKind::Other);
    assert_eq!(parsed.items[4].data_type, Some(99));
    assert_eq!(parsed.items[5].kind, ChatHistoryItemKind::Other);
    assert_eq!(parsed.items[5].data_type, None);
}

#[test]
fn implausible_send_times_and_identifiers_are_dropped() {
    let items = concat!(
        "<dataitem datatype=\"1\"><datadesc>a</datadesc><srcMsgCreateTime>1767268800000</srcMsgCreateTime>",
        "<dataitemsource><fromusr>has space</fromusr></dataitemsource><datafmt>p d f</datafmt></dataitem>",
    );
    let item = &history(&outer(&record(items))).items[0];
    assert_eq!(item.sent_at_unix, None);
    assert_eq!(item.sender_id, None);
    assert_eq!(item.file_extension, None);
}

#[test]
fn unreadable_and_too_deep_nested_histories_say_why() {
    let mut deep = record(&text_item("Alice", "too deep"));
    for level in 0..=MAX_DEPTH {
        deep = record(&nested(&format!("Level {level}"), &deep));
    }
    let items = "<dataitem datatype=\"17\"><datatitle>Missing</datatitle></dataitem>".to_owned()
        + "<dataitem datatype=\"17\"><recordxml>not xml</recordxml></dataitem>"
        + &nested("Deep", &deep);
    let parsed = history(&outer(&record(&items)));
    assert_eq!(
        parsed.items[0].unavailable,
        Some(ChatHistoryUnavailable::Unreadable)
    );
    assert_eq!(
        parsed.items[1].unavailable,
        Some(ChatHistoryUnavailable::Unreadable)
    );
    let mut level = &parsed.items[2];
    let mut depth = 0;
    while let Some(children) = &level.items {
        level = &children[0];
        depth += 1;
    }
    assert_eq!(depth, MAX_DEPTH);
    assert_eq!(level.unavailable, Some(ChatHistoryUnavailable::DepthLimit));
    assert!(parsed.items[0].items.is_none());
}

#[test]
fn text_budget_cuts_long_fields_and_stops_later_items() {
    let long = "中文🙂".repeat(10_000);
    let items: String = (0..6).map(|_| text_item("Alice", &long)).collect();
    let parsed = history(&outer(&record(&items)));
    assert!(parsed.truncated);
    assert_eq!(parsed.items.len(), 4);
    let text = parsed.items[0].text.as_ref().unwrap();
    assert!(text.len() <= MAX_FIELD_BYTES && long.starts_with(text.as_str()));
}

#[test]
fn total_xml_parse_budget_is_bounded() {
    let xml = format!(
        "<recorditem>{}</recorditem>",
        escape(&record(&text_item("Alice", "text")))
    );
    let document = parse(&xml).unwrap();
    let mut walker = Walker {
        parsed_bytes: MAX_PARSED_BYTES,
        ..Walker::default()
    };
    assert_eq!(
        walker.embedded(document.root_element(), "", 0),
        Some(vec![])
    );
    assert!(walker.truncated);
    assert!(parse(&" ".repeat(MAX_XML_BYTES + 1)).is_none());
}

#[test]
fn item_media_reaches_only_listed_items_and_redacts_debug() {
    let items = concat!(
        "<dataitem datatype=\"2\"><cdndataurl>private-id</cdndataurl><cdndatakey>private-key</cdndatakey>",
        "<datasize>10</datasize><thumbfiletype>0</thumbfiletype></dataitem>",
    );
    let xml = outer(&record(items));
    let (item, media) = item_media(&xml, "0").unwrap();
    assert_eq!(item.kind, ChatHistoryItemKind::Image);
    assert_eq!(media.data_url.as_deref(), Some("private-id"));
    assert_eq!(media.data_size, Some(10));
    assert_eq!(media.thumb_file_type, None);
    assert!(!format!("{media:?}").contains("private"));
    assert!(item_media(&xml, "1").is_none());
    assert!(item_media(&xml, "0_0").is_none());
}

/// Redacted structural fixtures based on real Combine and Forward messages, so these bytes did
/// not come from an encoder of ours.
#[test]
fn reads_redacted_real_message_fixtures() {
    let flat = history(include_str!("../fixtures/merged-forward.xml"));
    let senders: Vec<_> = flat
        .items
        .iter()
        .map(|i| i.sender_name.as_deref().unwrap())
        .collect();
    assert_eq!(senders, ["Alice", "Bob", "Alice", "Carol"]);
    let kinds: Vec<_> = flat.items.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        [
            ChatHistoryItemKind::Text,
            ChatHistoryItemKind::Image,
            ChatHistoryItemKind::Text,
            ChatHistoryItemKind::Sticker
        ]
    );
    assert_eq!(flat.items[0].text.as_deref(), Some("First forwarded text"));
    let nested = history(include_str!("../fixtures/merged-forward-nested.xml"));
    let inner = nested
        .items
        .iter()
        .find(|item| item.kind == ChatHistoryItemKind::ChatHistory)
        .unwrap();
    assert_eq!(inner.items.as_ref().unwrap().len(), 4);
    assert_eq!(ids(&nested.items).len(), nested.items.len() + 4);
}
