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
fn ids_count_only_dataitem_elements() {
    let items = format!(
        "<comment>x</comment>{}<other/>{}",
        text_item("Alice", "a"),
        text_item("Bob", "b")
    );
    let parsed = history(&outer(&record(&items)));
    assert_eq!(ids(&parsed.items), ["0", "1"]);
}

#[test]
fn the_same_nested_history_twice_gets_distinct_ids() {
    // Combining a message that holds a history copies the nested recordinfo unchanged, dataid
    // included, so dataid repeats; positions do not.
    let inner =
        record("<dataitem datatype=\"2\" dataid=\"same\"><datadesc>[Photo]</datadesc></dataitem>");
    let items = nested("One", &inner) + &nested("Two", &inner);
    assert_eq!(
        ids(&history(&outer(&record(&items))).items),
        ["0", "0_0", "1", "1_0"]
    );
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
fn message_xml_inside_an_item_is_never_shown_as_text() {
    let card = escape("<?xml version=\"1.0\"?>\n<msg bigheadimgurl=\"http://example.invalid/a\" username=\"wxid_x\" />");
    let items = format!(
        "<dataitem datatype=\"16\"><datadesc>{card}</datadesc><sourcename>Alice</sourcename></dataitem>\
         <dataitem datatype=\"5\"><datatitle>&lt;msg&gt;x&lt;/msg&gt;</datatitle></dataitem>\
         <dataitem datatype=\"1\"><datadesc>&lt;msg&gt; typed by a person</datadesc></dataitem>"
    );
    let xml = outer(&record(&(items.clone()
        + "<dataitem datatype=\"22\"><datadesc>&lt;finderFeed&gt;&lt;objectId&gt;1&lt;/objectId&gt;&lt;/finderFeed&gt;</datadesc></dataitem>"
        + "<dataitem datatype=\"5\"><datatitle>&lt;3 these</datatitle></dataitem>")));
    let parsed = history(&xml);
    assert_eq!(parsed.items[0].kind, ChatHistoryItemKind::ContactCard);
    assert_eq!(parsed.items[0].text, None);
    assert_eq!(parsed.items[0].sender_name.as_deref(), Some("Alice"));
    assert_eq!(parsed.items[1].title, None);
    assert_eq!(
        parsed.items[2].text.as_deref(),
        Some("<msg> typed by a person")
    );
    assert_eq!(parsed.items[3].text, None);
    assert_eq!(parsed.items[4].title.as_deref(), Some("<3 these"));
    // Telling histories apart still sees the hidden XML.
    let exact = read_exact(&xml).unwrap();
    assert!(exact.items[0]
        .text
        .as_deref()
        .unwrap()
        .contains("bigheadimgurl"));
}

#[test]
fn exact_reads_keep_long_text_whole() {
    let long = "x".repeat(MAX_FIELD_BYTES + 10);
    let xml = outer(&record(&text_item("Alice", &long)));
    assert_eq!(
        history(&xml).items[0].text.as_ref().unwrap().len(),
        MAX_FIELD_BYTES
    );
    assert_eq!(
        read_exact(&xml).unwrap().items[0].text.as_deref(),
        Some(long.as_str())
    );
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
fn item_limit_counts_every_level_and_keeps_ids() {
    let inner: String = (0..MAX_ITEMS)
        .map(|i| text_item("Alice", &format!("message {i}")))
        .collect();
    let parsed = history(&outer(&record(&nested("Big", &record(&inner)))));
    assert!(parsed.truncated);
    let children = parsed.items[0].items.as_ref().unwrap();
    assert_eq!(children.len(), MAX_ITEMS - 1);
    assert_eq!(children.last().unwrap().id, format!("0_{}", MAX_ITEMS - 2));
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
fn only_chat_histories_and_their_stubs_are_read() {
    let inline = format!(
        "<msg><appmsg><title>Stub</title><des>excerpt</des><type>40</type><realinnertype>19</realinnertype><recorditem>{}</recorditem></appmsg></msg>",
        escape(&record(&text_item("Alice", "hello")))
    );
    let stub = read(&inline).unwrap();
    assert_eq!(stub.subtype, 40);
    assert_eq!(stub.description.as_deref(), Some("excerpt"));
    assert_eq!(ids(&stub.history.unwrap().items), ["0"]);
    let bare = read("<msg><appmsg><title>Stub</title><type>40</type><realinnertype>19</realinnertype></appmsg></msg>").unwrap();
    assert!(bare.history.is_none());
    for other in [
        "<msg><appmsg><type>40</type><realinnertype>24</realinnertype></appmsg></msg>",
        "<msg><appmsg><type>5</type></appmsg></msg>",
        "<msg xmlns='x'><appmsg><type>19</type></appmsg></msg>",
    ] {
        assert!(read(other).is_none(), "{other}");
    }
    let empty = read(&outer(&record(""))).unwrap();
    assert_eq!(empty.subtype, 19);
    assert!(empty.history.is_none());
}

#[test]
fn same_history_compares_item_text_exactly_but_not_echoed_metadata() {
    let card = |user: &str| {
        format!("<dataitem datatype=\"16\"><datatitle>{}</datatitle><sourcename>Alice</sourcename></dataitem>",
            escape(&format!("<msg username=\"{user}\" />")))
    };
    let a = outer(&record(&card("wxid_a")));
    let b = outer(&record(&card("wxid_b")));
    // Both read the same once the card XML is hidden, yet they are different histories.
    assert_eq!(read(&a), read(&b));
    assert!(!same_history(&a, &b));
    assert!(same_history(&a, &a));
    let sent = outer(&record("<dataitem datatype=\"1\"><datadesc>hi</datadesc><sourcename>Alice</sourcename><srcMsgCreateTime>1767268800</srcMsgCreateTime></dataitem>"));
    let echo = outer(&record(
        "<dataitem datatype=\"1\"><datadesc>hi</datadesc><sourcename>Alice</sourcename></dataitem>",
    ));
    assert!(same_history(&sent, &echo));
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
