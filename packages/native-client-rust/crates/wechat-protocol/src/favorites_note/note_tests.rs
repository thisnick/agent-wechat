use super::*;

const SOURCE: &str = "1aaaaaaa1aaaaaaa1aaaaaaa1aaaaaaa";
const BODY: &str = "2bbbbbbb2bbbbbbb2bbbbbbb2bbbbbbb";
const SUMMARY: &str = "3ccccccc3ccccccc3ccccccc3ccccccc";

fn note() -> UploadedTextNote {
    let document = TextNoteDocument::new("第一段", &["<img src=bad> & 🪁\nnext".into()]).unwrap();
    assert!(std::str::from_utf8(document.html())
        .unwrap()
        .contains("&lt;img src=bad&gt; &amp; 🪁<br/>next"));
    let transfer = |hash| {
        NoteDocumentUpload::from_completed_transfer(
            "02.fixture".into(),
            [4; 16],
            hash,
            document.html().len() as u32,
        )
        .unwrap()
    };
    let bind = |data| {
        UploadedTextNote::bind(
            &document,
            data,
            "41700000000".into(),
            SOURCE.into(),
            BODY.into(),
            SUMMARY.into(),
            1_700_000_000,
        )
    };
    assert!(bind(transfer([0; 16])).is_err());
    bind(transfer(
        crate::favorites_note::crypto::md5(document.html())
            .try_into()
            .unwrap(),
    ))
    .unwrap()
}

#[test]
fn favorites_note_registers_the_uploaded_body_and_independent_summary() {
    let note = note();
    let wire = p::decode(&note.encode(p::bytes(1, b"BASE"), "owner").unwrap()).unwrap();
    assert_eq!(p::data(&wire, 1).unwrap(), b"BASE");
    assert_eq!(p::data(&wire, 2).unwrap(), b"41700000000");
    assert_eq!(p::scalar(&wire, 3).unwrap(), 18);
    assert_eq!(p::scalar(&wire, 4).unwrap(), 6);
    assert_eq!(p::data(&wire, 5).unwrap(), SOURCE.as_bytes());
    let content = p::data(&wire, 6).unwrap().to_vec();
    let xml = roxmltree::Document::parse(std::str::from_utf8(&content).unwrap()).unwrap();
    let root = xml.root_element();
    assert_eq!(
        unique_child(root, "source").unwrap().attribute("sourceid"),
        Some(SOURCE)
    );
    assert_eq!(unique_child(root, "ctrlflag").unwrap().text(), Some("127"));
    let parts: Vec<_> = unique_child(root, "datalist")
        .unwrap()
        .children()
        .filter(|n| n.is_element())
        .collect();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].attribute("htmlid"), Some(DOCUMENT_ROLE));
    assert_eq!(
        unique_child(parts[0], "cdn_dataurl").unwrap().text(),
        Some("02.fixture")
    );
    assert_eq!(parts[1].attribute("htmlid"), Some("-1"));
    assert!(unique_child(parts[1], "datadesc")
        .unwrap()
        .text()
        .unwrap()
        .contains("<img src=bad>"));
    assert!(!std::str::from_utf8(&content).unwrap().contains("<html>"));
    let mut detail = Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content,
    };
    assert!(note.matches_readback(&detail, 61, "owner"));
    assert!(!note.matches_readback(&detail, 60, "owner"));
    assert!(!note.matches_readback(&detail, 61, "other"));
    let original = detail.content.clone();
    detail.content = String::from_utf8(original.clone())
        .unwrap()
        .replace("WeNoteHtmlFile", "wrong-role")
        .into_bytes();
    assert!(!note.matches_readback(&detail, 61, "owner"));
    detail.content = original;
    detail.deleted = true;
    assert!(!note.matches_readback(&detail, 61, "owner"));
}

#[test]
fn favorites_mixed_document_preserves_native_objects_and_order() {
    let doc = MixedNoteDocument::new(
        "Title",
        &[
            MixedNoteBlock::Text("first".into()),
            MixedNoteBlock::Image,
            MixedNoteBlock::Text("<script>fail</script>".into()),
            MixedNoteBlock::Video,
        ],
    )
    .unwrap();
    let markup = std::str::from_utf8(doc.html()).unwrap();
    assert!(markup.contains(concat!(
        "<p>first</p><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>",
        "<p>&lt;script&gt;fail&lt;/script&gt;</p>",
        "<object data-type=\"4\" id=\"WeNote_2\" name=\"WeNote_2\" class=\"item item-\"></object>"
    )));
    assert_eq!(doc.media()[0].block_index, 1);
    assert_eq!(doc.media()[0].kind, MixedNoteMediaKind::Image);
    assert_eq!(doc.media()[1].block_index, 3);
    assert_eq!(doc.media()[1].html_id, "WeNote_2");
    assert_eq!(doc.media()[1].kind, MixedNoteMediaKind::Video);
    assert!(MixedNoteDocument::new("", &[]).is_err());
    assert!(MixedNoteDocument::new(
        "",
        &(0..17).map(|_| MixedNoteBlock::Image).collect::<Vec<_>>()
    )
    .is_err());
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDRfixture";
const MP4: &[u8] = b"\0\0\0\x10ftypisom\0\0\0\0";
const JPG: &[u8] = b"\xff\xd8\xff\xe0fixture\xff\xd9";
const IMAGE_ID: &str = "4ddddddd4ddddddd4ddddddd4ddddddd";
const VIDEO_ID: &str = "5eeeeeee5eeeeeee5eeeeeee5eeeeeee";

fn mixed_document() -> MixedNoteDocument {
    MixedNoteDocument::new(
        "Title <&>",
        &[
            MixedNoteBlock::Image,
            MixedNoteBlock::Text("first\r\nsecond".into()),
            MixedNoteBlock::Video,
        ],
    )
    .unwrap()
}

fn body_upload(doc: &MixedNoteDocument) -> NoteDocumentUpload {
    NoteDocumentUpload::from_completed_transfer(
        "body.fixture".into(),
        [1; 16],
        crate::favorites_note::crypto::md5_array(doc.html()),
        doc.html().len() as u32,
    )
    .unwrap()
}

fn original_upload(
    format: MixedNoteMediaFormat,
    id: &str,
    bytes: &[u8],
) -> MixedNoteOriginalUpload {
    MixedNoteOriginalUpload::from_completed_transfer(
        format,
        id.into(),
        [3; 16],
        crate::favorites_note::crypto::md5_array(bytes),
        bytes.len() as u32,
        bytes,
    )
    .unwrap()
}

fn thumbnail_upload(id: &str) -> MixedNoteThumbnailUpload {
    MixedNoteThumbnailUpload::from_completed_transfer(
        id.into(),
        [4; 16],
        crate::favorites_note::crypto::md5_array(JPG),
        JPG.len() as u32,
        JPG,
    )
    .unwrap()
}

fn mixed_attachments(doc: &MixedNoteDocument) -> Vec<UploadedMixedNoteAttachment> {
    vec![
        UploadedMixedNoteAttachment::bind(
            &doc.media()[0],
            IMAGE_ID.into(),
            original_upload(MixedNoteMediaFormat::Png, "image.fixture", PNG),
            thumbnail_upload("image-thumb.fixture"),
        )
        .unwrap(),
        UploadedMixedNoteAttachment::bind(
            &doc.media()[1],
            VIDEO_ID.into(),
            original_upload(MixedNoteMediaFormat::Mp4, "video.fixture", MP4),
            thumbnail_upload("video-thumb.fixture"),
        )
        .unwrap(),
    ]
}

fn bind_mixed(
    doc: &MixedNoteDocument,
    attachments: Vec<UploadedMixedNoteAttachment>,
) -> Result<UploadedMixedNote> {
    UploadedMixedNote::bind(
        doc,
        body_upload(doc),
        attachments,
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: SUMMARY.into(),
            created: 1_700_000_000,
        },
    )
}

#[test]
fn favorites_inline_link_only_uploads_body_and_uses_plain_label_summary() {
    let label = "查看 <示例> & 说明";
    let address = r#"https://example.invalid/?q="literal"&tag='a'"#;
    let link = |address: &str| MixedNoteBlock::Link {
        text: label.into(),
        address: address.into(),
    };
    let document = MixedNoteDocument::new("", &[link(address)]).unwrap();
    assert!(document.has_structured_blocks());
    assert!(document.media().is_empty());
    assert_eq!(document.summary.as_deref().map(String::as_str), Some(label));
    let html = std::str::from_utf8(document.html()).unwrap();
    assert!(html.contains(concat!(
        r#"<p><a href="https://example.invalid/?q=&quot;literal&quot;&amp;tag=&#39;a&#39;">"#,
        "查看 &lt;示例&gt; &amp; 说明</a></p>"
    )));
    assert!(!html.contains("<object"));
    let different =
        MixedNoteDocument::new("", &[link("https://example.invalid/actually-other")]).unwrap();
    assert!(UploadedMixedNote::bind(
        &document,
        body_upload(&different),
        Vec::new(),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: SUMMARY.into(),
            created: 1_700_000_000,
        },
    )
    .is_err());
    let note = bind_mixed(&document, Vec::new()).unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    assert_eq!(p::scalar(&wire, 3).unwrap(), 18);
    assert_eq!(xml.matches("<dataitem ").count(), 2);
    assert_eq!(xml.matches("<cdn_dataurl>").count(), 1);
    assert!(xml.contains("<desc>查看 &lt;示例&gt; &amp; 说明</desc>"));
    assert!(xml.contains("<datadesc>查看 &lt;示例&gt; &amp; 说明</datadesc>"));
    assert!(!xml.contains("example.invalid"));
    assert!(!xml.contains("weburlitem"));
    let mut detail = Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content: xml.as_bytes().to_vec(),
    };
    assert!(note.matches_readback(&detail, 61, "owner"));
    detail.content = xml
        .replace(
            "</datalist>",
            r#"<dataitem datatype="5" htmlid="WeNote_1"/></datalist>"#,
        )
        .into_bytes();
    assert!(!note.matches_readback(&detail, 61, "owner"));
}

#[test]
fn favorites_inline_link_does_not_occupy_mixed_media_reference_order() {
    let document = MixedNoteDocument::new(
        "",
        &[
            MixedNoteBlock::Image,
            MixedNoteBlock::Link {
                text: " Link label ".into(),
                address: "https://example.invalid/path?a=1&b=2".into(),
            },
            MixedNoteBlock::Text("after".into()),
            MixedNoteBlock::Video,
        ],
    )
    .unwrap();
    assert_eq!(document.media()[0].block_index, 0);
    assert_eq!(document.media()[0].html_id, "WeNote_1");
    assert_eq!(document.media()[1].block_index, 3);
    assert_eq!(document.media()[1].html_id, "WeNote_2");
    assert_eq!(
        document.summary.as_deref().map(String::as_str),
        Some(" Link label \nafter"),
    );
    let html = std::str::from_utf8(document.html()).unwrap();
    let at = [
        "id=\"WeNote_1\"",
        r#"<p><a href="https://example.invalid/path?a=1&amp;b=2"> Link label </a></p>"#,
        "<p>after</p>",
        "id=\"WeNote_2\"",
    ]
    .map(|needle| html.find(needle).unwrap());
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(bind_mixed(&document, mixed_attachments(&document)).is_ok());
    assert!(bind_mixed(&document, Vec::new()).is_err());
}

#[test]
fn favorites_inline_link_rejects_unsafe_inputs_and_accounts_for_full_address() {
    let build = |label: &str, address: &str| {
        MixedNoteDocument::new(
            "",
            &[MixedNoteBlock::Link {
                text: label.into(),
                address: address.into(),
            }],
        )
    };
    for address in [
        "javascript:alert(1)",
        "file:///tmp/doc",
        "http:///missing-host",
        "https://guest:pass@example.invalid",
        "https://guest@example.invalid/",
        "https://example.invalid/bad\\path",
        "https://example.invalid/a b",
    ] {
        assert!(build("safe label", address).is_err(), "{address}");
    }
    let base = "https://example.invalid/";
    for label in [
        "",
        " \u{3000}",
        "two\nlines",
        "two\rlines",
        "a\u{2028}b",
        "a\u{202e}b",
        "a\u{200b}b",
        "a\u{206e}b",
        "a\0b",
    ] {
        assert!(build(label, base).is_err(), "{label:?}");
    }
    let address = format!("{base}{}", "a".repeat(2048 - base.len()));
    let label = "b".repeat(256);
    assert!(build(&label, &address).is_ok());
    assert!(build(&format!("{label}a"), &address).is_err());
    assert!(build(&label, &format!("{address}a")).is_err());
    let remaining = MAX_STRUCTURED_NOTE_TEXT - label.len() - address.len();
    let link = || MixedNoteBlock::Link {
        text: label.clone(),
        address: address.clone(),
    };
    assert!(
        MixedNoteDocument::new("", &[link(), MixedNoteBlock::Text("a".repeat(remaining))]).is_ok()
    );
    assert!(MixedNoteDocument::new(
        "",
        &[link(), MixedNoteBlock::Text("a".repeat(remaining + 1))]
    )
    .is_err());
}

const SELECTED_LOCATION: &str = concat!(
    "<favitem type='6'><title>Uncopied source title</title><datatitle>目的地 &amp; &lt;站&gt;</datatitle>",
    "<locitem><lng>+103.8200</lng><lat>-0.0000</lat><scale>1.50e1</scale>",
    "<label>门口&#13;北</label><poiname>公园</poiname><poiid>native-fixture-id</poiid></locitem></favitem>"
);
const FIRST_LOCATION_ID: &str = "cbc4eeac2f1f97cf828cb801be7f9308";
const THIRD_LOCATION_ID: &str = "695036a3cd503e169951e542b33c985b";

fn location_fixture(xml: &str) -> Detail {
    Detail {
        id: 7,
        sequence: 9,
        updated: 100,
        deleted: false,
        content: xml.as_bytes().to_vec(),
    }
}

#[test]
fn favorites_location_descriptor_admits_only_a_bounded_standalone_native_record() {
    assert!(
        FavoriteNoteLocation::from_favorite_detail(&location_fixture(SELECTED_LOCATION)).is_ok()
    );
    for (old, new) in [
        ("type='6'", "type='18'"),
        ("<favitem ", "<favitem xmlns='urn:other' "),
        ("<locitem>", "<locitem coordtype='WGS84'>"),
        ("<locitem>", "<locitem xmlns='urn:foreign'>"),
        ("<lng>", "<lng><x/>"),
        ("<label>", "<label source='map'>"),
        ("+103.8200", "180.00001"),
        ("-0.0000", "-90.0001"),
        ("1.50e1", "NaN"),
        ("1.50e1", "1e400"),
        ("<scale>1.50e1</scale>", ""),
        ("<scale>", "<scale>0</scale><scale>"),
        (
            "<scale>1.50e1</scale>",
            "<locitiem_scale>15</locitiem_scale>",
        ),
        ("<label>", "<cdndataurl>private.locator</cdndataurl><label>"),
        ("</locitem>", "</locitem><ignored><locitem/></ignored>"),
        ("</locitem>", "</locitem><datalist><dataitem/></datalist>"),
        (
            "<datatitle>",
            "<datatitle>copy twice</datatitle><datatitle>",
        ),
        ("native-fixture-id", ""),
    ] {
        assert!(
            FavoriteNoteLocation::from_favorite_detail(&location_fixture(
                &SELECTED_LOCATION.replace(old, new)
            ))
            .is_err(),
            "{new}"
        );
    }
    let missing = SELECTED_LOCATION.replace("native-fixture-id", &"x".repeat(1025));
    assert!(FavoriteNoteLocation::from_favorite_detail(&location_fixture(&missing)).is_err());
    assert!(FavoriteNoteLocation::from_favorite_detail(&Detail {
        deleted: true,
        ..location_fixture(SELECTED_LOCATION)
    })
    .is_err());
    assert!(FavoriteNoteLocation::from_favorite_detail(&Detail {
        id: 0,
        ..location_fixture(SELECTED_LOCATION)
    })
    .is_err());
}

#[test]
fn favorites_location_only_uses_body_and_exact_descriptor_without_summary_or_media() {
    let location =
        FavoriteNoteLocation::from_favorite_detail(&location_fixture(SELECTED_LOCATION)).unwrap();
    let doc = MixedNoteDocument::new("", &[MixedNoteBlock::Location(location)]).unwrap();
    assert!(doc.has_structured_blocks());
    assert!(doc.media().is_empty());
    assert!(doc.summary.is_none());
    let html = std::str::from_utf8(doc.html()).unwrap();
    assert!(html.contains(
        r#"<object data-type="6" id="WeNote_1" name="WeNote_1" class="item item-"></object>"#
    ));
    assert!(!html.contains("+103.8200"));
    let note = UploadedMixedNote::bind(
        &doc,
        body_upload(&doc),
        Vec::new(),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: String::new(),
            created: 1_700_000_000,
        },
    )
    .unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    let expected = format!(
        concat!(
            "<dataitem datatype=\"6\" dataid=\"{}\" htmlid=\"WeNote_1\">",
            "<datatitle>目的地 &amp; &lt;站&gt;</datatitle><locitem>",
            "<lng>+103.8200</lng><lat>-0.0000</lat><scale>1.50e1</scale>",
            "<label>门口&#13;北</label><poiname>公园</poiname>",
            "<poiid>native-fixture-id</poiid></locitem></dataitem>"
        ),
        FIRST_LOCATION_ID
    );
    assert!(xml.contains(&expected));
    assert_eq!(xml.matches("<dataitem ").count(), 2);
    assert_eq!(xml.matches("<cdn_dataurl>").count(), 1);
    assert!(!xml.contains("<desc>"));
    assert!(!xml.contains("Uncopied source title"));
    let detail = |content: String| Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content: content.into_bytes(),
    };
    assert!(note.matches_readback(&detail(xml.to_owned()), 61, "owner"));
    assert!(note.matches_readback(
        &detail(xml.replace("目的地 &amp;", "目的地 &#38;")),
        61,
        "owner"
    ));
    assert!(!note.matches_readback(&detail(xml.to_owned()), 61, "other"));
    assert!(!note.matches_readback(&detail(xml.to_owned()), 62, "owner"));
    for (old, new) in [
        ("1.50e1", "15"),
        ("+103.8200", "103.8200"),
        ("-0.0000", "0"),
        ("native-fixture-id", "substituted"),
        ("目的地", "其他地点"),
        (FIRST_LOCATION_ID, BODY),
        ("htmlid=\"WeNote_1\"", "htmlid=\"WeNote_2\""),
        (
            "<locitem>",
            "<cdn_dataurl>unreviewed.locator</cdn_dataurl><locitem>",
        ),
        ("<locitem>", "<fullsize>0</fullsize><locitem>"),
        ("</favitem>", "<locitem/></favitem>"),
        ("<datalist>", "<datalist count='1'>"),
        ("</version>", "</version><desc/>"),
    ] {
        assert!(
            !note.matches_readback(&detail(xml.replace(old, new)), 61, "owner"),
            "{new}"
        );
    }
}

#[test]
fn favorites_location_shares_order_and_limits_without_reusing_any_role_identity() {
    let derived =
        FavoriteNoteLocation::from_favorite_detail(&location_fixture(SELECTED_LOCATION)).unwrap();
    let second = FavoriteNoteLocation::from_favorite_detail(&location_fixture(
        "<favitem type='6'><locitem><lng>180</lng><lat>-90</lat><scale>0</scale></locitem></favitem>",
    )).unwrap();
    let doc = MixedNoteDocument::new(
        "",
        &[
            MixedNoteBlock::Location(derived.clone()),
            MixedNoteBlock::Image,
            MixedNoteBlock::Location(second),
            MixedNoteBlock::Video,
        ],
    )
    .unwrap();
    assert_eq!(doc.media().len(), 2);
    assert_eq!(doc.media()[0].html_id, "WeNote_2");
    assert_eq!(doc.media()[1].html_id, "WeNote_4");
    let note = bind_mixed(&doc, mixed_attachments(&doc)).unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    let positions =
        [FIRST_LOCATION_ID, IMAGE_ID, THIRD_LOCATION_ID, VIDEO_ID].map(|id| xml.find(id).unwrap());
    assert!(positions.windows(2).all(|pos| pos[0] < pos[1]));
    assert!(xml.contains(&format!(
        "dataid=\"{THIRD_LOCATION_ID}\" htmlid=\"WeNote_3\"><locitem>"
    )));
    let mut conflicting = mixed_attachments(&doc);
    conflicting[0].data_id = FIRST_LOCATION_ID.into();
    assert!(bind_mixed(&doc, conflicting).is_err());
    assert!(UploadedMixedNote::bind(
        &doc,
        body_upload(&doc),
        mixed_attachments(&doc),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: FIRST_LOCATION_ID.into(),
            summary_id: SUMMARY.into(),
            created: 1_700_000_000,
        },
    )
    .is_err());
    let mut blocks = (0..15)
        .map(|_| MixedNoteBlock::Location(derived.clone()))
        .collect::<Vec<_>>();
    blocks.push(MixedNoteBlock::Image);
    assert!(MixedNoteDocument::new("", &blocks).is_ok());
    blocks.push(MixedNoteBlock::Location(derived));
    assert!(MixedNoteDocument::new("", &blocks).is_err());
}

#[test]
fn favorites_structured_divider_only_has_body_and_no_summary_or_attachment_rows() {
    let doc = MixedNoteDocument::new("", &[MixedNoteBlock::Divider]).unwrap();
    assert!(doc.has_structured_blocks());
    assert!(doc.media().is_empty());
    assert!(doc.summary.is_none());
    assert_eq!(
        doc.html(),
        b"<html><head><meta charset=\"utf-8\"></head><body><hr/></body></html>"
    );
    let note = UploadedMixedNote::bind(
        &doc,
        body_upload(&doc),
        Vec::new(),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: String::new(),
            created: 1_700_000_000,
        },
    )
    .unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    assert_eq!(xml.matches("<dataitem ").count(), 1);
    assert!(!xml.contains("<desc>"));
    assert!(!xml.contains("htmlid=\"-1\""));
    assert!(!xml.contains("<hr"));
    let detail = |content: Vec<u8>| Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content,
    };
    assert!(note.matches_readback(&detail(xml.as_bytes().to_vec()), 61, "owner"));
    assert!(!note.matches_readback(&detail(xml.as_bytes().to_vec()), 61, "other"));
    assert!(!note.matches_readback(&detail(xml.as_bytes().to_vec()), 62, "owner"));
    for (old, new) in [
        ("</datalist>", "<unsupported/></datalist>"),
        (
            "</datalist>",
            "<dataitem datatype=\"50\" htmlid=\"WeNote_1\"/></datalist>",
        ),
        (
            "</datalist>",
            "<dataitem datatype=\"1\" htmlid=\"-1\"/></datalist>",
        ),
        ("</version>", "</version><desc/>"),
        ("head256md5", "unknown-digest"),
        ("body.fixture", "other.fixture"),
    ] {
        assert!(
            !note.matches_readback(&detail(xml.replace(old, new).into_bytes()), 61, "owner",),
            "{new}"
        );
    }
    let untyped = MixedNoteDocument::new("", &[MixedNoteBlock::Text("<hr/>".into())]).unwrap();
    assert!(!untyped.has_structured_blocks());
    assert!(bind_mixed(&untyped, Vec::new()).is_err());
}

#[test]
fn favorites_structured_todo_only_escapes_exact_text_and_binds_checkbox_state() {
    let text = "先核对 & <附件>";
    let task = |checked| {
        MixedNoteDocument::new(
            "",
            &[MixedNoteBlock::Todo {
                text: text.into(),
                checked,
            }],
        )
        .unwrap()
    };
    let checked = task(true);
    let unchecked = task(false);
    assert!(checked.has_structured_blocks());
    assert_eq!(checked.summary.as_deref().map(String::as_str), Some(text));
    assert!(std::str::from_utf8(checked.html())
        .unwrap()
        .contains("<wn-todo checked=\"1\">先核对 &amp; &lt;附件&gt;</wn-todo>"));
    assert!(std::str::from_utf8(unchecked.html())
        .unwrap()
        .contains("<wn-todo checked=\"0\">先核对 &amp; &lt;附件&gt;</wn-todo>"));
    assert!(UploadedMixedNote::bind(
        &checked,
        body_upload(&unchecked),
        Vec::new(),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: SUMMARY.into(),
            created: 1_700_000_000,
        },
    )
    .is_err());
    let note = bind_mixed(&checked, Vec::new()).unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    assert_eq!(xml.matches("<dataitem ").count(), 2);
    assert!(xml.contains("<desc>先核对 &amp; &lt;附件&gt;</desc>"));
    assert!(xml.contains("<datadesc>先核对 &amp; &lt;附件&gt;</datadesc>"));
    assert!(!xml.contains("<wn-todo"));
    let mut detail = Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content: xml.as_bytes().to_vec(),
    };
    assert!(note.matches_readback(&detail, 61, "owner"));
    detail.content = xml.replace("先核对", "不相同").into_bytes();
    assert!(!note.matches_readback(&detail, 61, "owner"));
}

#[test]
fn favorites_structured_with_media_preserves_order_and_rejects_replayed_receipts() {
    let doc = MixedNoteDocument::new(
        "title",
        &[
            MixedNoteBlock::Text("before".into()),
            MixedNoteBlock::Image,
            MixedNoteBlock::Divider,
            MixedNoteBlock::Todo {
                text: "next".into(),
                checked: false,
            },
            MixedNoteBlock::Video,
            MixedNoteBlock::Todo {
                text: "done".into(),
                checked: true,
            },
        ],
    )
    .unwrap();
    assert_eq!(
        doc.summary.as_deref().map(String::as_str),
        Some("title\nbefore\nnext\ndone")
    );
    assert_eq!(doc.media()[0].block_index, 1);
    assert_eq!(doc.media()[1].block_index, 4);
    let html = std::str::from_utf8(doc.html()).unwrap();
    let positions = [
        "<p>before</p>",
        "name=\"WeNote_1\"",
        "<hr/>",
        ">next</wn-todo>",
        "name=\"WeNote_2\"",
        ">done</wn-todo>",
    ]
    .map(|value| html.find(value).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(bind_mixed(&doc, mixed_attachments(&doc)).is_ok());
    assert!(bind_mixed(&doc, Vec::new()).is_err());
    let mut reordered = mixed_attachments(&doc);
    reordered.reverse();
    assert!(bind_mixed(&doc, reordered).is_err());
    let mut repeated = mixed_attachments(&doc);
    repeated[1].original.receipt.file_id = repeated[0].original.receipt.file_id.clone();
    assert!(bind_mixed(&doc, repeated).is_err());
}

#[test]
fn favorites_structured_rejects_empty_multiline_and_oversized_tasks() {
    for text in [
        "",
        " \t\u{3000}",
        "a\rb",
        "a\nb",
        "a\u{85}b",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\0b",
    ] {
        assert!(
            MixedNoteDocument::new(
                "",
                &[MixedNoteBlock::Todo {
                    text: text.into(),
                    checked: false
                }]
            )
            .is_err(),
            "{text:?}"
        );
    }
    let title = "题";
    let task = |len| MixedNoteBlock::Todo {
        text: "b".repeat(len),
        checked: false,
    };
    let text = || MixedNoteBlock::Text("prefix".into());
    let remaining = MAX_STRUCTURED_NOTE_TEXT - title.len() - "prefix".len();
    assert!(MixedNoteDocument::new(title, &[text(), task(remaining)]).is_ok());
    assert!(MixedNoteDocument::new(title, &[text(), task(remaining + 1)]).is_err());
}

fn pdf_fixture(header: &[u8]) -> Vec<u8> {
    let mut bytes = vec![b' '; 264];
    bytes[..header.len()].copy_from_slice(header);
    bytes[256..].copy_from_slice(b"%%EOF\t\r\n");
    bytes
}

#[test]
fn favorites_pdf_validates_exact_utf8_basename_and_bounded_opaque_envelope() {
    for name in ["账单 & <档案>.PdF", "year.final.pdf", "x.PDF"] {
        assert!(valid_favorite_pdf_name(name), "{name:?}");
    }
    assert!(valid_favorite_pdf_name(&format!("{}.pdf", "a".repeat(236))));
    assert!(!valid_favorite_pdf_name(&format!(
        "{}.pdf",
        "账".repeat(79)
    )));
    for name in [
        ".pdf",
        " .pdf",
        "report.pdf.exe",
        "report.pdf ",
        " /x.pdf",
        "/x.pdf",
        "..\\x.pdf",
        "C:x.pdf",
        "a\rx.pdf",
        "a\u{009f}x.pdf",
        "a\u{202e}x.pdf",
        "a\u{2067}x.pdf",
        "a\u{200f}x.pdf",
        "a\u{061c}x.pdf",
    ] {
        assert!(!valid_favorite_pdf_name(name), "{name:?}");
    }
    for header in [b"%PDF-1.0\n", b"%PDF-1.7\r", b"%PDF-2.0\n"] {
        assert!(favorite_pdf_bytes(&pdf_fixture(header)));
    }
    for header in [b"%PDF-1.8\n", b"%PDF-2.1\n", b"%PDF-1.5 ", b"%PDF-1.7x"] {
        assert!(!favorite_pdf_bytes(&pdf_fixture(header)));
    }
    let mut pdf = pdf_fixture(b"%PDF-1.7\n");
    pdf.push(b'X');
    assert!(!favorite_pdf_bytes(&pdf));
    assert!(!favorite_pdf_bytes(&pdf[..255]));
    let mut max = vec![b' '; MAX_PDF];
    max[..9].copy_from_slice(b"%PDF-1.7\n");
    max[MAX_PDF - 5..].copy_from_slice(b"%%EOF");
    assert!(favorite_pdf_bytes(&max));
    max.push(b'\n');
    assert!(!favorite_pdf_bytes(&max));
}

#[test]
fn favorites_pdf_metadata_roundtrips_file_only_note_and_rejects_changed_readback() {
    let doc = MixedNoteDocument::new("", &[MixedNoteBlock::File]).unwrap();
    assert!(std::str::from_utf8(doc.html()).unwrap().contains(
        "<object data-type=\"8\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>"
    ));
    let pdf = pdf_fixture(b"%PDF-2.0\n");
    let title = "账单 & <档案>.PdF";
    let attachment = UploadedMixedNoteAttachment::bind_file(
        &doc.media()[0],
        IMAGE_ID.into(),
        title.into(),
        original_upload(MixedNoteMediaFormat::Pdf, "pdf.fixture", &pdf),
    )
    .unwrap();
    assert_eq!(
        attachment.revision_identity(),
        (&doc.media()[0], IMAGE_ID, "pdf.fixture", None)
    );
    let note = bind_mixed(&doc, vec![attachment]).unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    let xml = std::str::from_utf8(p::data(&wire, 6).unwrap()).unwrap();
    let parsed = roxmltree::Document::parse(xml).unwrap();
    let root = parsed.root_element();
    assert!(unique_child(root, "desc").is_none());
    let mut rows = unique_child(root, "datalist")
        .unwrap()
        .children()
        .filter(roxmltree::Node::is_element);
    assert_eq!(
        rows.next().unwrap().attribute("htmlid"),
        Some("WeNoteHtmlFile")
    );
    let row = rows.next().unwrap();
    assert!(rows.next().is_none());
    assert_eq!(row.attribute("datatype"), Some("8"));
    assert_eq!(row.attribute("htmlid"), Some("WeNote_1"));
    assert_eq!(row.attribute("dataid"), Some(IMAGE_ID));
    assert_eq!(xml_value(row, "datatitle"), Some(title));
    assert_eq!(xml_value(row, "datafmt"), Some("pdf"));
    assert_eq!(xml_value(row, "cdn_dataurl"), Some("pdf.fixture"));
    assert_eq!(xml_value(row, "fullsize"), Some("264"));
    assert_eq!(
        xml_value(row, "fullmd5"),
        Some(digest(crate::favorites_note::crypto::md5_array(&pdf)).as_str())
    );
    assert_eq!(
        xml_value(row, "head256md5"),
        Some(digest(head256(&pdf)).as_str())
    );
    assert!(!xml.contains("thumb"));
    let mut detail = Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content: xml.as_bytes().to_vec(),
    };
    assert!(note.matches_readback(&detail, 61, "owner"));
    assert!(!note.matches_readback(&detail, 61, "other-owner"));
    assert!(!note.matches_readback(&detail, 62, "owner"));
    for (old, new) in [
        ("档案", "附件"),
        (".PdF", ".pdf"),
        ("</datatitle>", " </datatitle>"),
        ("</datatitle>", "</datatitle><datatitle>new.pdf</datatitle>"),
        ("<datafmt>pdf", "<datafmt>jpg"),
        (
            "<datafmt>pdf",
            "<cdn_thumburl>unexpected.fixture</cdn_thumburl><datafmt>pdf",
        ),
        (
            "<datafmt>pdf",
            "<thumbfullsize>0</thumbfullsize><datafmt>pdf",
        ),
        ("<fullsize>264", "<fullsize>263"),
        ("pdf.fixture", "other.fixture"),
    ] {
        detail.content = xml.replace(old, new).into_bytes();
        assert!(!note.matches_readback(&detail, 61, "owner"), "{new}");
    }
}

#[test]
fn favorites_pdf_rejects_missing_reordered_wrong_role_and_reused_receipts() {
    let doc = MixedNoteDocument::new("", &[MixedNoteBlock::File, MixedNoteBlock::Image]).unwrap();
    let pdf = pdf_fixture(b"%PDF-1.7\n");
    let file = |locator| {
        UploadedMixedNoteAttachment::bind_file(
            &doc.media()[0],
            VIDEO_ID.into(),
            "report.pdf".into(),
            original_upload(MixedNoteMediaFormat::Pdf, locator, &pdf),
        )
        .unwrap()
    };
    let image = |thumb| {
        UploadedMixedNoteAttachment::bind(
            &doc.media()[1],
            IMAGE_ID.into(),
            original_upload(MixedNoteMediaFormat::Png, "image.fixture", PNG),
            thumbnail_upload(thumb),
        )
        .unwrap()
    };
    assert!(bind_mixed(&doc, vec![file("pdf.fixture"), image("thumb.fixture")]).is_ok());
    assert!(bind_mixed(&doc, vec![file("pdf.fixture")]).is_err());
    assert!(bind_mixed(&doc, vec![image("thumb.fixture"), file("pdf.fixture")]).is_err());
    assert!(bind_mixed(&doc, vec![file("image.fixture"), image("thumb.fixture")]).is_err());
    assert!(bind_mixed(&doc, vec![file("thumb.fixture"), image("thumb.fixture")]).is_err());
    assert!(bind_mixed(&doc, vec![file("body.fixture"), image("thumb.fixture")]).is_err());
    assert!(UploadedMixedNoteAttachment::bind(
        &doc.media()[0],
        VIDEO_ID.into(),
        original_upload(MixedNoteMediaFormat::Pdf, "pdf.fixture", &pdf),
        thumbnail_upload("thumb.fixture"),
    )
    .is_err());
    assert!(UploadedMixedNoteAttachment::bind_file(
        &doc.media()[0],
        VIDEO_ID.into(),
        "report.pdf".into(),
        original_upload(MixedNoteMediaFormat::Png, "image.fixture", PNG),
    )
    .is_err());
    assert!(UploadedMixedNoteAttachment::bind_file(
        &doc.media()[0],
        VIDEO_ID.into(),
        "../report.pdf".into(),
        original_upload(MixedNoteMediaFormat::Pdf, "pdf.fixture", &pdf),
    )
    .is_err());
    let mut wrong = crate::favorites_note::crypto::md5_array(&pdf);
    wrong[0] ^= 1;
    assert!(MixedNoteOriginalUpload::from_completed_transfer(
        MixedNoteMediaFormat::Pdf,
        "pdf.fixture".into(),
        [3; 16],
        wrong,
        pdf.len() as u32,
        &pdf,
    )
    .is_err());
}

#[test]
fn favorites_mixed_metadata_roundtrips_independent_receipts_in_object_order() {
    let doc = mixed_document();
    let note = bind_mixed(&doc, mixed_attachments(&doc)).unwrap();
    let wire = p::decode(
        &note
            .encode_registration(p::bytes(1, b"BASE"), "owner")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(p::data(&wire, 1).unwrap(), b"BASE");
    assert_eq!(p::data(&wire, 2).unwrap(), b"41700000000");
    assert_eq!(p::scalar(&wire, 3).unwrap(), 18);
    assert_eq!(p::scalar(&wire, 4).unwrap(), 6);
    assert_eq!(p::data(&wire, 5).unwrap(), SOURCE.as_bytes());
    let xml = String::from_utf8(p::data(&wire, 6).unwrap().to_vec()).unwrap();
    let parsed = roxmltree::Document::parse(&xml).unwrap();
    let root = parsed.root_element();
    let rows = unique_child(root, "datalist")
        .unwrap()
        .children()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].attribute("htmlid"), Some(DOCUMENT_ROLE));
    assert_eq!(rows[1].attribute("htmlid"), Some("-1"));
    assert_eq!(
        xml_value(rows[1], "datadesc"),
        Some("Title <&>\nfirst\nsecond")
    );
    for (row, kind, id, fmt, prefix, bytes) in [
        (rows[2], "2", IMAGE_ID, "png", "image", PNG),
        (rows[3], "4", VIDEO_ID, "mp4", "video", MP4),
    ] {
        assert_eq!(row.attribute("datatype"), Some(kind));
        assert_eq!(row.attribute("dataid"), Some(id));
        assert_eq!(xml_value(row, "datafmt"), Some(fmt));
        assert_eq!(
            xml_value(row, "fullmd5"),
            Some(digest(crate::favorites_note::crypto::md5_array(bytes)).as_str())
        );
        assert_eq!(
            xml_value(row, "head256md5"),
            Some(digest(head256(bytes)).as_str())
        );
        assert_eq!(
            xml_value(row, "cdn_dataurl"),
            Some(format!("{prefix}.fixture").as_str())
        );
        assert_eq!(
            xml_value(row, "cdn_thumburl"),
            Some(format!("{prefix}-thumb.fixture").as_str())
        );
        assert_eq!(
            xml_value(row, "cdn_thumbkey"),
            Some(hex::encode([4u8; 16]).as_str())
        );
        assert_eq!(
            xml_value(row, "thumbfullmd5"),
            Some(digest(crate::favorites_note::crypto::md5_array(JPG)).as_str())
        );
        assert_eq!(
            xml_value(row, "thumbhead256md5"),
            Some(digest(head256(JPG)).as_str())
        );
    }
    assert_eq!(rows[2].attribute("htmlid"), Some("WeNote_1"));
    assert_eq!(rows[3].attribute("htmlid"), Some("WeNote_2"));
    assert!(!xml.contains("<html>"));
    assert!(!xml.contains("<duration>"));
    let mut detail = Detail {
        id: 61,
        sequence: 1,
        updated: 1,
        deleted: false,
        content: xml.as_bytes().to_vec(),
    };
    assert!(note.matches_readback(&detail, 61, "owner"));
    assert!(!note.matches_readback(&detail, 61, "another-account"));
    assert!(!note.matches_readback(&detail, 62, "owner"));
    for (old, new) in [
        ("video-thumb.fixture", "wrong-thumbnail"),
        ("<datafmt>mp4</datafmt>", "<datafmt>mov</datafmt>"),
        ("htmlid=\"WeNote_2\"", "htmlid=\"WeNote_1\""),
        ("thumbhead256md5", "unknown-field"),
        ("<createtime>1700000000", "<createtime>1700000001"),
    ] {
        detail.content = xml.replace(old, new).into_bytes();
        assert!(!note.matches_readback(&detail, 61, "owner"), "{old}");
    }
}

#[test]
fn favorites_mixed_metadata_rejects_replayed_missing_reordered_or_wrong_kind_receipts() {
    let doc = mixed_document();
    assert!(bind_mixed(&doc, vec![]).is_err());
    let mut reversed = mixed_attachments(&doc);
    reversed.swap(0, 1);
    assert!(bind_mixed(&doc, reversed).is_err());
    let mut duplicate_id = mixed_attachments(&doc);
    duplicate_id[1].data_id = IMAGE_ID.into();
    assert!(bind_mixed(&doc, duplicate_id).is_err());
    let mut duplicate_locator = mixed_attachments(&doc);
    duplicate_locator[1].metadata =
        MixedNoteAttachmentMetadata::Visual(thumbnail_upload("image-thumb.fixture"));
    assert!(bind_mixed(&doc, duplicate_locator).is_err());
    let mut bad_body = body_upload(&doc);
    bad_body.md5 = [0; 16];
    assert!(UploadedMixedNote::bind(
        &doc,
        bad_body,
        mixed_attachments(&doc),
        MixedNoteIdentity {
            client_id: "41700000000".into(),
            source_id: SOURCE.into(),
            body_id: BODY.into(),
            summary_id: SUMMARY.into(),
            created: 1_700_000_000,
        },
    )
    .is_err());
    assert!(UploadedMixedNoteAttachment::bind(
        &doc.media()[0],
        IMAGE_ID.into(),
        original_upload(MixedNoteMediaFormat::Mp4, "video.fixture", MP4),
        thumbnail_upload("image-thumb.fixture"),
    )
    .is_err());
    assert!(UploadedMixedNoteAttachment::bind(
        &doc.media()[0],
        IMAGE_ID.into(),
        original_upload(MixedNoteMediaFormat::Png, "same.fixture", PNG),
        thumbnail_upload("same.fixture"),
    )
    .is_err());
}

#[test]
fn favorites_media_only_note_omits_both_summary_fields_and_requires_every_receipt() {
    let source = MixedNoteDocument::new(
        " \r\n",
        &[
            MixedNoteBlock::Image,
            MixedNoteBlock::Text("\n \t\u{3000}".into()),
            MixedNoteBlock::Video,
        ],
    )
    .unwrap();
    assert!(source.summary.is_none());
    let bind = |summary_id: &str, receipts| {
        UploadedMixedNote::bind(
            &source,
            body_upload(&source),
            receipts,
            MixedNoteIdentity {
                client_id: "41700000000".into(),
                source_id: SOURCE.into(),
                body_id: BODY.into(),
                summary_id: summary_id.into(),
                created: 1_700_000_000,
            },
        )
    };
    let mut incomplete = mixed_attachments(&source);
    incomplete.pop();
    assert!(bind("", incomplete).is_err());
    assert!(bind(BODY, mixed_attachments(&source)).is_err());
    for summary_id in ["", SUMMARY] {
        let note = bind(summary_id, mixed_attachments(&source)).unwrap();
        let request = note
            .encode_registration(crate::protobuf::bytes(1, b"fixture"), "owner")
            .unwrap();
        let fields = crate::protobuf::decode(&request).unwrap();
        let xml = std::str::from_utf8(crate::protobuf::data(&fields, 6).unwrap()).unwrap();
        let document = roxmltree::Document::parse(xml).unwrap();
        let root = document.root_element();
        assert!(!root.children().any(|node| node.has_tag_name("desc")));
        let types = unique_child(root, "datalist")
            .unwrap()
            .children()
            .filter_map(|row| row.attribute("datatype"))
            .collect::<Vec<_>>();
        assert_eq!(types, ["8", "2", "4"]);
        assert!(!xml.contains(SUMMARY));
        let summary_row = "<dataitem datatype='1' dataid='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' htmlid='-1'><datadesc>not authored</datadesc></dataitem>";
        for (xml, valid) in [
            (xml.to_owned(), true),
            (xml.replace("</version>", "</version><desc />"), false),
            (
                xml.replace("</version>", "</version><desc>not authored</desc>"),
                false,
            ),
            (
                xml.replace("</datalist>", &format!("{summary_row}</datalist>")),
                false,
            ),
            (
                xml.replace("</version>", "</version><desc>not authored</desc>")
                    .replace("</datalist>", &format!("{summary_row}</datalist>")),
                false,
            ),
            (
                xml.replace("video-thumb.fixture", "substituted.fixture"),
                false,
            ),
        ] {
            let detail = Detail {
                id: 61,
                updated: 6,
                sequence: 7,
                deleted: false,
                content: xml.into_bytes(),
            };
            assert_eq!(note.matches_readback(&detail, 61, "owner"), valid);
        }
    }
}

#[test]
fn favorites_mixed_note_retains_authored_summary_after_leading_whitespace_budget() {
    let source = MixedNoteDocument::new(
        "",
        &[
            MixedNoteBlock::Text(" ".repeat(2048)),
            MixedNoteBlock::Image,
            MixedNoteBlock::Text("真正内容".into()),
        ],
    )
    .unwrap();
    assert_eq!(source.summary.as_ref().unwrap().as_str(), "真正内容");
}

#[test]
fn favorites_mixed_media_receipts_bind_container_digest_and_size_without_urls() {
    let digest = crate::favorites_note::crypto::md5_array(PNG);
    for (format, id, md5, size) in [
        (
            MixedNoteMediaFormat::Mp4,
            "valid.fixture",
            digest,
            PNG.len() as u32,
        ),
        (
            MixedNoteMediaFormat::Png,
            "https://public.invalid/",
            digest,
            PNG.len() as u32,
        ),
        (
            MixedNoteMediaFormat::Png,
            "//public.invalid/",
            digest,
            PNG.len() as u32,
        ),
        (
            MixedNoteMediaFormat::Png,
            "valid.fixture",
            [0; 16],
            PNG.len() as u32,
        ),
        (MixedNoteMediaFormat::Png, "valid.fixture", digest, 0),
    ] {
        assert!(MixedNoteOriginalUpload::from_completed_transfer(
            format,
            id.into(),
            [1; 16],
            md5,
            size,
            PNG
        )
        .is_err());
    }
    assert!(MixedNoteThumbnailUpload::from_completed_transfer(
        "thumb.fixture".into(),
        [1; 16],
        digest,
        PNG.len() as u32,
        PNG
    )
    .is_err());
}

#[test]
fn favorites_note_head_digest_uses_zero_padded_first_256_bytes() {
    let mut padded = [0u8; 256];
    padded[0] = b'a';
    assert_eq!(
        head256(b"a"),
        crate::favorites_note::crypto::md5_array(&padded)
    );
    assert_ne!(
        head256(b"a"),
        crate::favorites_note::crypto::md5_array(b"a")
    );
    let mut large = [42u8; 257];
    large[256] = 33;
    assert_eq!(
        head256(&large),
        crate::favorites_note::crypto::md5_array(&[42u8; 256])
    );
}

#[test]
fn favorites_note_rejects_forbidden_or_empty_input() {
    assert!(TextNoteDocument::new(" ", &["\n ".into()]).is_err());
    assert!(TextNoteDocument::new("ok", &["\0".into()]).is_err());
    assert!(TextNoteDocument::new("ok", &["a".repeat(MAX_NOTE_TEXT + 1)]).is_err());
    assert!(NoteDocumentUpload::from_completed_transfer(
        "https://example.test/".into(),
        [0; 16],
        [0; 16],
        3
    )
    .is_err());
}
