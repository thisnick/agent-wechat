//! The walker's own tests live with it in `wechat_protocol::chat_history`. These cover the API
//! types core builds from it.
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

fn history(xml: &str) -> ChatHistory {
    read(xml).unwrap().history.unwrap()
}

#[test]
fn api_fields_carry_rfc3339_times_and_never_transport_fields() {
    let items = concat!(
        "<dataitem datatype=\"8\" dataid=\"abc\">",
        "<datatitle>report.pdf</datatitle><datafmt>pdf</datafmt><datasize>31457280</datasize>",
        "<sourcetime>2026-01-01 12:00</sourcetime><srcMsgCreateTime>1767268800</srcMsgCreateTime>",
        "<cdndataurl>private-transport</cdndataurl><cdndatakey>private-key</cdndatakey>",
        "<dataitemsource><fromusr>wxid_alice</fromusr><sourcename>Alice</sourcename></dataitemsource>",
        "</dataitem>",
        "<dataitem datatype=\"17\"><datatitle>Missing</datatitle></dataitem>",
    );
    let parsed = history(&outer(&record(items)));
    let file = &parsed.items[0];
    assert_eq!(file.kind, ChatHistoryItemKind::File);
    assert_eq!(file.sent_at.as_deref(), Some("2026-01-01T12:00:00+00:00"));
    assert_eq!(file.sender_id.as_deref(), Some("wxid_alice"));
    let json = serde_json::to_string(&parsed).unwrap();
    assert!(!json.contains("private") && !json.contains("abc"), "{json}");
    let missing = serde_json::to_value(&parsed.items[1]).unwrap();
    assert_eq!(missing["kind"], "chat_history");
    assert_eq!(missing["unavailable"], "unreadable");
    assert!(missing.get("items").is_none());
    let (item, media) = item_media(&outer(&record(items)), "0").unwrap();
    assert_eq!(&item, file);
    assert_eq!(media.data_key.as_deref(), Some("private-key"));
}

#[test]
fn same_history_tells_apart_histories_whose_body_text_matches() {
    let card = |user: &str| {
        format!("<dataitem datatype=\"16\"><datatitle>{}</datatitle><sourcename>Alice</sourcename></dataitem>",
            escape(&format!("<msg username=\"{user}\" />")))
    };
    let a = outer(&record(&card("wxid_a")));
    let b = outer(&record(&card("wxid_b")));
    assert_eq!(crate::forwarded::render(&a), crate::forwarded::render(&b));
    assert!(!same_history(&a, &b));
    assert!(same_history(&a, &a));
}
