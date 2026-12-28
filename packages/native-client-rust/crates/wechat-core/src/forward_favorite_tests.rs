use super::*;

// Handwritten from the shape of mobile Favorites XML, with synthetic IDs and content.
const SAMPLE: &str = r#"<favitem type="18"><ctrlflag>127</ctrlflag><version>1</version>
<source sourceid="random" sourcetype="6"><fromusr>wxid_me</fromusr><createtime>1780000000</createtime></source>
<datalist><dataitem datatype="8" htmlid="WeNoteHtmlFile" dataid="html" datasourceid="random">
<datafmt>.htm</datafmt><datatitle>html.htm</datatitle><datadesc>123B</datadesc>
<cdn_dataurl>private-ref</cdn_dataurl><cdn_datakey>private-key</cdn_datakey>
<fullmd5>00112233445566778899aabbccddeeff</fullmd5><fullsize>123</fullsize></dataitem>
<dataitem datatype="1" htmlid="-1" dataid="txt"><datadesc>A &amp; B
中文 &lt;tag&gt; 👋</datadesc></dataitem></datalist><taglist><tag>private-tag</tag></taglist></favitem>"#;

fn upload(file_id: &str, quality: wechat_protocol::media::MediaQuality) -> UploadedMedia {
    UploadedMedia {
        descriptor: wechat_protocol::media::MediaDescriptor {
            file_id: file_id.into(),
            aes_key: vec![1; 16],
            quality,
            expected_bytes: None,
            expected_md5: None,
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: 42,
        md5: "00112233445566778899aabbccddeeff".into(),
        sha256: "a".repeat(64),
        file_name: "fixture".into(),
        width: None,
        height: None,
    }
}

#[test]
fn requires_media_permission_and_valid_request() {
    let input = |id, peer: &str| ForwardInput::Favorite {
        id,
        destination: peer.into(),
    };
    assert!(input(1, "filehelper").validate(true).is_ok());
    assert!(input(1, "filehelper").validate(false).is_err());
    assert!(input(0, "filehelper").validate(true).is_err());
    assert!(input(1, "bad id").validate(true).is_err());
    let hash = |id, peer| input(id, peer).prepare().unwrap().2;
    assert_ne!(hash(1, "peer"), hash(2, "peer"));
    assert_ne!(hash(1, "peer"), hash(1, "other"));
}

#[test]
fn requires_inline_picture_upload_and_preserves_its_html_anchor() {
    let xml = SAMPLE.replace(
        "</datalist>",
        r#"<dataitem datatype="2" htmlid="WeNote_1" dataid="pic">
<datafmt>png</datafmt><fullsize>42</fullsize><fullmd5>00112233445566778899aabbccddeeff</fullmd5>
<cdn_dataurl>private-image</cdn_dataurl><cdn_datakey>private-key</cdn_datakey></dataitem></datalist>"#,
    );
    let mut card = NoteCard::parse(3, &xml, "wxid_me").unwrap();
    let mut image_only = xml.clone();
    let start = image_only.find("<dataitem datatype=\"1\"").unwrap();
    let end = image_only.find("<dataitem datatype=\"2\"").unwrap();
    image_only.replace_range(start..end, "");
    assert!(NoteCard::parse(3, &image_only, "wxid_me")
        .unwrap()
        .preview
        .is_empty());
    assert!(card.items[2].verify_digest("wrong").is_err());
    use wechat_protocol::media::MediaQuality;
    card.items[0]
        .attach(&upload("chat-body", MediaQuality::File), None)
        .unwrap();
    assert!(card.wire("wxid_me").is_err());
    card.items[2]
        .attach(
            &upload("chat-2", MediaQuality::Original),
            Some(&upload("chat-thumbnail", MediaQuality::Original)),
        )
        .unwrap();
    let wire = card.wire("wxid_me").unwrap();
    assert!(wire.contains("chat-thumbnail"));
    assert!(wire.contains("WeNote_1") && wire.contains("chat-2"));
    assert!(!wire.contains("private"));
}

#[test]
fn stored_plan_preserves_numeric_data_type_strings() {
    let card = NoteCard::parse(3, SAMPLE, "wxid_me").unwrap();
    let json = serde_json::to_string(&card).unwrap();
    assert!(json.contains(r#""datatype":"8""#));
    let restored: NoteCard = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.items[0].kind(), Some(MediaKind::File));
    assert!(serde_json::from_str::<NoteCard>(
        &json.replace(r#""datatype":"8""#, r#""datatype":"08""#)
    )
    .is_err());
}

#[test]
fn verifies_source_and_body() {
    for bad in [
        SAMPLE.replace("</datalist>", "</datalist><datalist/>"),
        SAMPLE.replace("</datalist>", "<unknown/></datalist>"),
        SAMPLE.replace("wxid_me", "wxid_other"),
        SAMPLE.replace("123</fullsize>", "0</fullsize>"),
        SAMPLE.replace(".htm", ".exe"),
        SAMPLE.replace("type=\"18\"", "type=\"1\""),
    ] {
        assert!(NoteCard::parse(3, &bad, "wxid_me").is_err());
    }
}
#[test]
fn preserves_html_and_unicode_without_private_fields() {
    let mut card = NoteCard::parse(3, SAMPLE, "wxid_me").unwrap();
    assert!(card.wire("wxid_me").is_err());
    card.items[0]
        .attach(
            &upload("chat-ref", wechat_protocol::media::MediaQuality::File),
            None,
        )
        .unwrap();
    let wire = card.wire("wxid_me").unwrap();
    assert!(!wire.contains("private"));
    let wrapped = format!("<msg>{wire}</msg>");
    let outer = roxmltree::Document::parse(&wrapped).unwrap();
    let app = xml_child(outer.root_element(), "appmsg").unwrap();
    assert_eq!(xml_field(app, "type").unwrap(), "24");
    let inner = xml_field(app, "recorditem").unwrap();
    let record = roxmltree::Document::parse(&inner).unwrap();
    let items: Vec<_> = record
        .descendants()
        .filter(|n| n.has_tag_name("dataitem"))
        .collect();
    assert_eq!(items.len(), 2);
    assert_eq!(xml_field(items[0], "cdndataurl").unwrap(), "chat-ref");
    assert_eq!(
        xml_field(items[1], "datadesc").unwrap(),
        "A & B\n中文 <tag> 👋"
    );
}

#[test]
fn sends_interleaved_previews_recording_and_location() {
    use wechat_protocol::media::MediaQuality;
    let xml=SAMPLE.replace("</datalist>",r#"<dataitem datatype="3" htmlid="WeNote_1" dataid="voice"><datafmt>speex</datafmt><duration>2100</duration><fullsize>42</fullsize><fullmd5>00112233445566778899aabbccddeeff</fullmd5></dataitem>
<dataitem datatype="1" htmlid="-1" dataid="txt2"><datadesc>After</datadesc></dataitem>
<dataitem datatype="6" htmlid="WeNote_2" dataid="map"><locitem><lat>40</lat><lng>120</lng><label>A &amp; B</label><secret>private</secret></locitem></dataitem></datalist>"#);
    for bad in [
        xml.replace("speex", "wav"),
        xml.replace("2100", "0"),
        xml.replace(">40<", ">NaN<"),
        xml.replace("WeNote_2", "WeNote_1"),
        xml.replace("txt2", "txt"),
    ] {
        assert!(NoteCard::parse(1, &bad, "wxid_me").is_err());
    }
    let mut card = NoteCard::parse(1, &xml, "wxid_me").unwrap();
    card.items[0]
        .attach(&upload("body", MediaQuality::File), None)
        .unwrap();
    assert!(card.wire("wxid_me").is_err());
    card.items[2]
        .attach(&upload("audio", MediaQuality::File), None)
        .unwrap();
    let wire = card.wire("wxid_me").unwrap();
    assert!(!wire.contains("private"));
    let wrapped = format!("<msg>{wire}</msg>");
    let doc = roxmltree::Document::parse(&wrapped).unwrap();
    let record = xml_field(
        xml_child(doc.root_element(), "appmsg").unwrap(),
        "recorditem",
    )
    .unwrap();
    assert!(record.contains("<filetype>5</filetype>"));
    assert!(record.contains("<label>A &amp; B</label>"));
    assert!(record.contains("<datadesc>After</datadesc>"));
}
