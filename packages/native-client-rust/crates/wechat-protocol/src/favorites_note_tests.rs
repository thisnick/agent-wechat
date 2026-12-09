use super::*;
use crate::favorites::favorite_data_id;

// The expected bodies, text data items and XML below are written by hand.
// Their shapes (the bare `<p>`/`<br/>` fragment and its escaping, one text
// data item with every line that has text, the element and attribute order)
// are the ones a capture of the official Linux client showed when it saved
// notes made of these synthetic lines. The MD5 and Base64 vectors come from
// Python's hashlib and base64.

const LINES: &str = "lab note line one\n\na < b & \"c\" 'd'";
const LINES_HTML: &str =
    "<p>lab note line one</p><br/><p>a &lt; b &amp; &quot;c&quot; &apos;d&apos;</p>";

#[test]
fn a_body_has_a_paragraph_per_line_and_a_break_per_empty_line() {
    assert_eq!(favorite_note_html(LINES), LINES_HTML);
    assert_eq!(LINES_HTML.len(), 78);
    assert_eq!(
        favorite_note_html(&format!("{LINES}\nedited line")),
        format!("{LINES_HTML}<p>edited line</p>")
    );
    assert_eq!(
        favorite_note_html("lab media note line"),
        "<p>lab media note line</p>"
    );
    // A final line break leaves an empty last line, as the editor's cursor
    // line after Return is saved.
    assert_eq!(
        favorite_note_html("lab media note line\n"),
        "<p>lab media note line</p><br/>"
    );
    assert_eq!(
        favorite_note_html("a\r\nb\rc\n\nd"),
        "<p>a</p><p>b</p><p>c</p><br/><p>d</p>"
    );
    assert_eq!(favorite_note_html(""), "<br/>");
}

#[test]
fn the_text_item_holds_every_line_with_text() {
    assert_eq!(
        favorite_note_abstract(LINES),
        "lab note line one\na < b & \"c\" 'd'\n"
    );
    assert_eq!(favorite_note_abstract("\n\r\n"), "");
    assert_eq!(favorite_note_abstract("a\u{fffc}b"), "a b\n");
    let long = "x".repeat(900);
    assert_eq!(favorite_note_abstract(&long), "x".repeat(800));
    let wide = "\u{4e2d}".repeat(801);
    assert_eq!(favorite_note_abstract(&wide).chars().count(), 800);
}

#[test]
fn source_and_device_ids_have_the_official_form() {
    // md5("123" + "1800000000000").
    assert_eq!(
        favorite_note_source_id(1_800_000_000_000, 123),
        "65a89896fc06f30051299549562a4c70"
    );
    // The random number is below 2^31: md5("2147483647" + "1800000000000").
    assert_eq!(
        favorite_note_source_id(1_800_000_000_000, u32::MAX),
        "84d894f168a3bd1f2e6d23dde02b25a5"
    );
    assert_eq!(
        favorite_note_device_id(b"A0123456789abcdef").unwrap(),
        "QTAxMjM0NTY3ODlhYmNkZQ=="
    );
    assert!(favorite_note_device_id(b"short").is_err());
}

#[test]
fn a_body_digest_names_its_size_and_full_md5() {
    let digest = favorite_note_body_digest(LINES_HTML.as_bytes()).unwrap();
    assert_eq!(digest.size, 78);
    assert_eq!(digest.full_md5, "0661a2dbfc34f8e85366ed486fdc0f76");
    // A body under 256 bytes: the MD5 of the whole body, unpadded.
    assert_eq!(digest.head256md5, "0661a2dbfc34f8e85366ed486fdc0f76");
    // A 307-byte body: the MD5 of its first 256 bytes.
    let long = favorite_note_html(&"x".repeat(300));
    let digest = favorite_note_body_digest(long.as_bytes()).unwrap();
    assert_eq!(digest.size, 307);
    assert_eq!(digest.head256md5, "5eac8eae8f8dc1dc603f773b2720e1cf");
    assert_eq!(digest.full_md5, "c2a1542e77c24784c913b6711be2191b");
}

fn note(text: &str) -> FavoriteNoteItem {
    let html = favorite_note_html(text);
    FavoriteNoteItem {
        text: text.into(),
        own_username: "wxid_self".into(),
        device_id: "QTAxMjM0NTY3ODlhYmNkZQ==".into(),
        source_id: "65a89896fc06f30051299549562a4c70".into(),
        created_at: 1_800_000_000,
        version: 1,
        body_data_id: "0123456789abcdef0123456789abcdef".into(),
        body: Some(FavoriteCdnFile {
            url: "synthetic-file-id".into(),
            key: "00112233445566778899aabbccddeeff".into(),
            digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
        }),
        text_data_id: "fedcba9876543210fedcba9876543210".into(),
        tags: vec![],
        tag_ids: vec![],
    }
}

#[test]
fn a_text_note_has_the_official_elements_in_order() {
    let item = note(LINES);
    assert_eq!((item.item_type(), item.source_type().code()), (18, 6));
    let digest = item.body.as_ref().unwrap().digest.clone();
    assert_eq!(
        item.xml().unwrap(),
        format!(
            "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>\
             <deviceid>QTAxMjM0NTY3ODlhYmNkZQ==</deviceid>\
             <source sourcetype=\"6\" sourceid=\"65a89896fc06f30051299549562a4c70\">\
             <fromusr>wxid_self</fromusr><createtime>1800000000</createtime></source>\
             <datalist><dataitem datatype=\"8\" dataid=\"0123456789abcdef0123456789abcdef\" \
             datasourceid=\"65a89896fc06f30051299549562a4c70\" htmlid=\"WeNoteHtmlFile\">\
             <datafmt>.htm</datafmt><datatitle>0123456789abcdef0123456789abcdef.htm</datatitle>\
             <datadesc>78B</datadesc><cdn_dataurl>synthetic-file-id</cdn_dataurl>\
             <cdn_datakey>00112233445566778899aabbccddeeff</cdn_datakey>\
             <head256md5>{}</head256md5><fullmd5>0661a2dbfc34f8e85366ed486fdc0f76</fullmd5>\
             <fullsize>78</fullsize></dataitem>\
             <dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\" htmlid=\"-1\">\
             <datadesc>lab note line one\na &lt; b &amp; \"c\" 'd'\n</datadesc></dataitem>\
             </datalist></favitem>",
            digest.head256md5
        )
    );
}

#[test]
fn a_note_without_a_line_of_text_has_no_text_item() {
    let item = note("\n");
    let xml = item.xml().unwrap();
    assert!(xml.contains("<datadesc>10B</datadesc>"), "{xml}");
    assert!(xml.ends_with("<fullsize>10</fullsize></dataitem></datalist></favitem>"));
    assert!(!xml.contains("datatype=\"1\""));
}

#[test]
fn a_note_needs_its_uploaded_body() {
    let mut item = note(LINES);
    item.body = None;
    assert!(item.xml().is_err());
    let mut item = note(LINES);
    item.text.push('!');
    assert!(item.xml().is_err(), "the body no longer matches the text");
    let mut item = note(LINES);
    item.version = 0;
    assert!(item.xml().is_err());
    let mut item = note(LINES);
    item.body_data_id = favorite_data_id(1, 2);
    item.device_id.clear();
    assert!(!item.xml().unwrap().contains("<deviceid>"));
}
