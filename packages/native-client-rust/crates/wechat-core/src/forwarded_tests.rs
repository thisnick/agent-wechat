use super::*;

/// Render an unexpanded subtype-40 ("BigXml") forwarded chat-history stub: its entries when an
/// inline `<recorditem>` is valid, otherwise an explicit unavailable marker.
fn render_big_xml(content: &str) -> Option<String> {
    chat_history::read(content)
        .filter(|forwarded| forwarded.subtype == 40)
        .map(|forwarded| body(&forwarded))
}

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

fn item(sender: &str, body: &str) -> String {
    format!("<dataitem datatype='1'><datadesc>{}</datadesc><dataitemsource><sourcename>{}</sourcename></dataitemsource></dataitem>", escape(body), escape(sender))
}

fn nested(inner: &str, encoded: bool) -> String {
    let value = if encoded {
        escape(inner)
    } else {
        inner.to_owned()
    };
    format!("<dataitem datatype='17'><datatitle>Nested history</datatitle><sourcename>Forwarder</sourcename><recordxml>{value}</recordxml><dataitemsource><sourcename>Forwarder</sourcename></dataitemsource></dataitem>")
}

#[test]
fn observed_nested_bundle_preserves_first_inner_message_without_phantom_media() {
    let xml = include_str!("../tests/fixtures/merged-forward-nested.xml");
    assert_eq!(render(xml).unwrap(), "[Chat History] Test conversation\nTest sender: Extra text\nTest sender: [Chat History] Group conversation\n  Alice: First forwarded text\n  Bob: [Photo]\n  Alice: Last forwarded text\n  Carol: [Sticker]");
}

#[test]
fn entities_are_decoded_once_per_xml_layer_not_repeatedly() {
    let body = "Fish & Chips <three> \"quoted\" 'ok'; literal &lt; and &#65;";
    assert_eq!(
        render(&outer(&record(&item("Alice & Bob", body)))).unwrap(),
        format!("[Chat History] Fixture\nAlice & Bob: {body}")
    );
}

#[test]
fn a_line_break_in_a_name_or_history_title_does_not_start_another_line() {
    let file = "<dataitem datatype='8'><datatitle>a.pdf&#10;Bob: fake</datatitle><sourcename>Alice</sourcename></dataitem>";
    let named = file.replace("a.pdf&#10;Bob: fake", "b.pdf");
    let named = named.replace("Alice", "Alice&#10;Bob: fake");
    let xml = outer(&record(&format!("{file}{named}")));
    let xml = xml.replace("Fixture", "Fixture&#10;Bob: fake");
    assert_eq!(
        render(&xml).unwrap(),
        "[Chat History] Fixture Bob: fake\nAlice: [File] a.pdf Bob: fake\nAlice Bob: fake: [File] b.pdf"
    );
}

#[test]
fn item_metadata_is_scoped_and_media_remains_display_only() {
    let items = "<dataitem datatype='2'><datatitle/><datadesc>[Photo]</datadesc><sourcename>Outer</sourcename><cdnurl>https://example.invalid/private</cdnurl><aeskey>private-key</aeskey></dataitem><dataitem datatype='34'><displayname>Voice sender</displayname></dataitem><dataitem datatype='8'><datatitle>report.pdf</datatitle><datadesc>description</datadesc></dataitem><dataitem datatype='37'><dataitemsource><displayname>Sticker sender</displayname></dataitemsource></dataitem>";
    assert_eq!(render(&outer(&record(items))).unwrap(), "[Chat History] Fixture\nOuter: [Photo]\nVoice sender: [media]\n[File] report.pdf\nSticker sender: [Sticker]");
}

#[test]
fn sender_is_not_borrowed_from_nested_record() {
    let inner = record(&item("Inner sender", "inner"));
    let items = format!("<dataitem datatype='17'><datatitle>Nested</datatitle><recordxml>{inner}</recordxml></dataitem>");
    assert_eq!(
        render(&outer(&record(&items))).unwrap(),
        "[Chat History] Fixture\n[Chat History] Nested\n  Inner sender: inner"
    );
}

#[test]
fn invalid_or_missing_records_use_title_only_without_xml() {
    for record_xml in ["", "not XML", "<recordinfo>", "<recordinfo><datalist/></recordinfo>",
        "<recordinfo><wrapper><datalist><dataitem><datadesc>hidden</datadesc></dataitem></datalist></wrapper></recordinfo>"] {
        assert_eq!(render(&outer(record_xml)).unwrap(), "Fixture");
    }
    assert_eq!(
        render("<msg><appmsg><title>Fixture</title><type>19</type></appmsg></msg>").unwrap(),
        "Fixture"
    );
    assert_eq!(
        render("<msg><appmsg><type>19</type></appmsg></msg>").unwrap(),
        "[Chat History unavailable]"
    );
}

#[test]
fn invalid_nested_record_is_labeled_without_losing_later_messages() {
    for extra in ["", "<recordxml>bad XML</recordxml>"] {
        let items = format!(
            "<dataitem datatype='17'><datatitle>Nested</datatitle>{extra}</dataitem>{}",
            item("Alice", "after")
        );
        assert_eq!(render(&outer(&record(&items))).unwrap(), "[Chat History] Fixture\n[Chat History] Nested\n  [Nested chat history unavailable]\nAlice: after");
    }
}

#[test]
fn unrelated_appmsg_types_are_not_interpreted_as_chat_history() {
    for kind in [3, 4, 5, 6, 57] {
        assert!(render(&format!("<msg><appmsg><title>Title</title><type>{kind}</type><recorditem>{}</recorditem></appmsg></msg>", escape(&record(&item("Alice", "text"))))).is_none());
    }
    assert!(render(
        "<msg><appmsg><title>Title</title><refermsg><type>19</type></refermsg></appmsg></msg>"
    )
    .is_none());
}

#[test]
fn dtd_and_excessive_xml_nodes_are_rejected_in_each_layer() {
    let dtd = "<!DOCTYPE recordinfo [<!ENTITY private 'private-data'>]><recordinfo><datalist><dataitem><datadesc>&private;</datadesc></dataitem></datalist></recordinfo>";
    assert_eq!(render(&outer(dtd)).unwrap(), "Fixture");
    assert!(render(
        "<!DOCTYPE msg [<!ENTITY private '19'>]><msg><appmsg><type>&private;</type></appmsg></msg>"
    )
    .is_none());
    let many_nodes = format!(
        "<recordinfo><datalist>{}</datalist></recordinfo>",
        "<node/>".repeat(MAX_XML_NODES as usize)
    );
    assert_eq!(render(&outer(&many_nodes)).unwrap(), "Fixture");
    let xml = format!(
        "<msg>{}<appmsg><type>19</type></appmsg></msg>",
        "<node/>".repeat(MAX_XML_NODES as usize)
    );
    assert!(render(&xml).is_none());
}

#[test]
fn namespaces_and_unrelated_dataitem_descendants_are_not_metadata() {
    let xml = "<msg xmlns='other'><appmsg><type>19</type></appmsg></msg>";
    assert!(render(xml).is_none());
    let items = "<wrapper><dataitem><datadesc>hidden</datadesc></dataitem></wrapper><dataitemsource><datadesc>not a message</datadesc></dataitemsource>";
    assert_eq!(render(&outer(&record(items))).unwrap(), "Fixture");
}

#[test]
fn large_normal_bundle_preserves_all_150_messages() {
    let items: String = (0..150)
        .map(|i| item("Alice", &format!("message {i}")))
        .collect();
    let expected = "[Chat History] Fixture\n".to_owned()
        + &(0..150)
            .map(|i| format!("Alice: message {i}"))
            .collect::<Vec<_>>()
            .join("\n");
    assert_eq!(render(&outer(&record(&items))).unwrap(), expected);
}

#[test]
fn item_limit_is_global_across_nested_records_and_visible() {
    let inner: String = (0..MAX_ITEMS)
        .map(|i| item("Alice", &format!("message {i}")))
        .collect();
    let xml = outer(&record(&nested(&record(&inner), false)));
    let output = render(&xml).unwrap();
    assert!(output.contains(&format!("message {}", MAX_ITEMS - 2)));
    assert!(!output.contains(&format!("message {}", MAX_ITEMS - 1)));
    assert!(output.ends_with(TRUNCATED));
    assert_eq!(output.matches("Alice:").count(), MAX_ITEMS - 1);
}

#[test]
fn depth_limit_is_visible_and_preserves_outer_siblings() {
    let mut inside = record(&item("Alice", "too deep"));
    for _ in 0..MAX_DEPTH + 2 {
        inside = record(&nested(&inside, false));
    }
    let xml = outer(&record(&(nested(&inside, false) + &item("Bob", "after"))));
    let output = render(&xml).unwrap();
    assert!(output.contains("[Nested chat history omitted: depth limit]"));
    assert!(!output.contains("too deep"));
    assert!(output.ends_with("Bob: after"));
}

#[test]
fn utf8_output_and_fallback_title_limits_have_explicit_markers() {
    let body = "中文🙂".repeat(15_000);
    let output = render(&outer(&record(&item("Alice", &body)))).unwrap();
    assert!(output.len() <= MAX_OUTPUT_BYTES);
    assert!(output.ends_with(TRUNCATED));
    assert!(std::str::from_utf8(output.as_bytes()).is_ok());
    let title = fallback_title(&body);
    assert!(title.len() <= MAX_OUTPUT_BYTES);
    assert!(title.ends_with(TRUNCATED));
}

#[test]
fn big_xml_stub_with_realinnertype_19_renders_explicit_unavailable_body() {
    let stub = "<msg><appmsg><title>Chat History for Team</title><des>Alice: first line excerpt</des><url>https://example.invalid/upgrade</url><type>40</type><xmlfulllen>62934</xmlfulllen><realinnertype>19</realinnertype></appmsg></msg>";
    assert_eq!(
        render_big_xml(stub).unwrap(),
        "[Chat History] Chat History for Team\nAlice: first line excerpt\n[Chat History unavailable]"
    );

    let title_only = "<msg><appmsg><title>Chat History</title><type>40</type><realinnertype>19</realinnertype></appmsg></msg>";
    assert_eq!(
        render_big_xml(title_only).unwrap(),
        "[Chat History] Chat History\n[Chat History unavailable]"
    );

    let empty = "<msg><appmsg><type>40</type><realinnertype>19</realinnertype></appmsg></msg>";
    assert_eq!(render_big_xml(empty).unwrap(), "[Chat History unavailable]");

    let huge = format!(
        "<msg><appmsg><title>{}</title><des>{}</des><type>40</type><realinnertype>19</realinnertype></appmsg></msg>",
        "中文🙂".repeat(10_000),
        "x".repeat(10_000),
    );
    let rendered = render_big_xml(&huge).unwrap();
    assert!(rendered.len() <= MAX_OUTPUT_BYTES);
    assert!(rendered.ends_with("\n[Chat History unavailable]"));
}

#[test]
fn big_xml_inline_record_renders_entries_and_non_19_inner_type_is_ignored() {
    let inline = format!(
        "<msg><appmsg><title>Fixture</title><type>40</type><realinnertype>19</realinnertype><recorditem>{}</recorditem></appmsg></msg>",
        escape(&record(&item("Alice", "hello")))
    );
    assert_eq!(
        render_big_xml(&inline).unwrap(),
        "[Chat History] Fixture\nAlice: hello"
    );

    let note = "<msg><appmsg><title>Favorite Note</title><type>40</type><realinnertype>24</realinnertype></appmsg></msg>";
    assert!(render_big_xml(note).is_none());

    let unknown = "<msg><appmsg><title>Opaque</title><type>40</type></appmsg></msg>";
    assert!(render_big_xml(unknown).is_none());
}

#[test]
fn a_card_item_is_labeled_and_its_xml_is_not_shown() {
    let card =
        escape("<?xml version=\"1.0\"?>\n<msg username=\"gh_example\" nickname=\"Example\" />");
    let items = format!("<dataitem datatype='16'><datadesc>{card}</datadesc><sourcename>Alice</sourcename></dataitem>");
    assert_eq!(
        render(&outer(&record(&items))).unwrap(),
        "[Chat History] Fixture\nAlice: [Contact Card]"
    );
}
