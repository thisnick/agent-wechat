use super::*;
use crate::favorites::{favorite_note_body_digest, favorite_note_html, FavoriteCdnFile};

// The expected request and reply bytes below are written by hand, in the
// field shape a capture of the official Linux client showed for a note edit
// (CGI 426: favorite ID, index count 1, one replace-object index {1, 0},
// object count 0 and the whole XML in field 7; the reply's server copy, new
// sequence, time and device info in field 8). Every value is synthetic. The
// MD5 vector comes from Python's hashlib.

/// A synthetic BaseRequest: field 2 = 42.
const BASE: &[u8] = &[0x10, 0x2a];
const DEVICE: &str = "QTAxMjM0NTY3ODlhYmNkZQ==";
const SOURCE: &str = "65a89896fc06f30051299549562a4c70";

fn hex(text: &str) -> Vec<u8> {
    let digits: String = text.split_whitespace().collect();
    ::hex::decode(digits).unwrap()
}

/// A stored text note in the server's form: the client's elements plus the
/// tag lists, `<startype>` and `<starbizkey>` the server adds.
fn stored(version: u32, device: &str, extra: &str) -> String {
    format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>{version}</version>\
         <deviceid>{device}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"{SOURCE}\">\
         <fromusr>wxid_self</fromusr><createtime>1800000000</createtime></source>\
         <datalist><dataitem datatype=\"8\" dataid=\"0123456789abcdef0123456789abcdef\" \
         datasourceid=\"{SOURCE}\" htmlid=\"WeNoteHtmlFile\"><datafmt>.htm</datafmt>\
         <datatitle>0123456789abcdef0123456789abcdef.htm</datatitle><datadesc>78B</datadesc>\
         <cdn_dataurl>synthetic-file-id</cdn_dataurl>\
         <cdn_datakey>00112233445566778899aabbccddeeff</cdn_datakey>\
         <head256md5>0661a2dbfc34f8e85366ed486fdc0f76</head256md5>\
         <fullmd5>0661a2dbfc34f8e85366ed486fdc0f76</fullmd5><fullsize>78</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\" htmlid=\"-1\">\
         <datadesc>lab note line one\na &lt; b &amp; \"c\" 'd'\n</datadesc></dataitem>{extra}\
         </datalist><taglist></taglist><tagidlist></tagidlist><startype>0</startype>\
         <starbizkey></starbizkey></favitem>"
    )
}

#[test]
fn an_edit_replaces_the_whole_object() {
    assert_eq!(
        edit_body(BASE.to_vec(), 8, "<favitem/>").unwrap(),
        hex("0a02 102a  1008  1801  2204 0801 1000  2800  3a0a 3c6661766974656d2f3e")
    );
    assert!(edit_body(BASE.to_vec(), 0, "<favitem/>").is_err());
    assert!(edit_body(BASE.to_vec(), 8, "").is_err());
}

#[test]
fn an_edit_reply_reads_the_server_copy_sequence_time_and_device() {
    let raw = hex("0a04 0800 1200
         120a 3c6661766974656d2f3e
         18c59b0c
         2000
         28fba4a7da06
         3000
         422b 0a18 515441784d6a4d304e5459334f446c68596d4e6b5a513d3d
              1209 73796e746865746963
              189abad0930f");
    let reply = decode_edit(&raw).unwrap();
    assert!(reply.applied());
    assert_eq!(
        (
            reply.xml.as_str(),
            reply.update_seq,
            reply.update_time,
            reply.device_id.as_str()
        ),
        ("<favitem/>", 200_133, 1_800_000_123, DEVICE)
    );
    assert!(reply.failed_file_ids.is_empty());
    assert_eq!(reply.raw, raw);
}

#[test]
fn a_version_conflict_is_our_own_edit_only_for_our_device_version_and_body() {
    const BODY_ID: &str = "0123456789abcdef0123456789abcdef";
    const BODY_MD5: &str = "0661a2dbfc34f8e85366ed486fdc0f76";
    let server_copy = stored(3, DEVICE, "");
    let raw = [
        hex("0a0d 08cdfcffffffffffffff01 1200"),
        p::bytes(2, server_copy.as_bytes()),
        p::bytes(8, &p::bytes(1, DEVICE.as_bytes())),
    ]
    .concat();
    let reply = decode_edit(&raw).unwrap();
    assert_eq!(reply.ret, EDIT_VERSION_CONFLICT);
    assert!(!reply.applied());
    assert!(reply.is_own_edit(DEVICE, 3, BODY_ID, BODY_MD5));
    assert!(!reply.is_own_edit(DEVICE, 2, BODY_ID, BODY_MD5));
    assert!(!reply.is_own_edit("b3RoZXItZGV2aWNlLWlkLTE=", 3, BODY_ID, BODY_MD5));
    assert!(!reply.is_own_edit("", 3, BODY_ID, BODY_MD5));
    assert!(!reply.is_own_edit(DEVICE, 3, "11111111111111111111111111111111", BODY_MD5));
    assert!(!reply.is_own_edit(DEVICE, 3, "", BODY_MD5));
    assert!(!reply.is_own_edit(DEVICE, 3, BODY_ID, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
    assert!(!reply.is_own_edit(DEVICE, 3, BODY_ID, ""));

    // When `<fullmd5>` is absent from the server copy, matching the body
    // data ID is enough.
    let mut no_md5 = reply.clone();
    no_md5.xml = server_copy.replace(&format!("<fullmd5>{BODY_MD5}</fullmd5>"), "");
    assert!(no_md5.is_own_edit(DEVICE, 3, BODY_ID, BODY_MD5));
    assert!(!no_md5.is_own_edit(DEVICE, 3, "11111111111111111111111111111111", BODY_MD5));

    // A mismatched `<deviceid>` inside the XML is not our edit even if field 8 matches.
    let mut other_xml_device = reply.clone();
    other_xml_device.xml = stored(3, "b3RoZXItZGV2aWNlLWlkLTE=", "");
    assert!(!other_xml_device.is_own_edit(DEVICE, 3, BODY_ID, BODY_MD5));

    let mut other = reply.clone();
    other.ret = -1;
    assert!(!other.is_own_edit(DEVICE, 3, BODY_ID, BODY_MD5));
}

#[test]
fn missing_files_are_named_in_field_7() {
    let raw = hex("0a0d 08f1fcffffffffffffff01 1200
         3a06 0a04 66696c65
         3a00");
    let reply = decode_edit(&raw).unwrap();
    assert_eq!(reply.ret, -399);
    assert_eq!(reply.failed_file_ids, ["file", ""]);
    assert!(reply.xml.is_empty() && reply.device_id.is_empty());
}

#[test]
fn a_stored_text_note_is_read_in_the_server_form() {
    let note = parse_favorite_note(&stored(1, DEVICE, "")).unwrap();
    assert!(note.is_plain_text(), "{note:?}");
    assert_eq!(
        (
            note.version,
            note.device_id.as_str(),
            note.source_id.as_str(),
            note.own_username.as_str(),
            note.created_at,
            note.body_items,
            note.body_data_id.as_str(),
            note.body_full_md5.as_str(),
            note.text_items
        ),
        (
            1,
            DEVICE,
            SOURCE,
            "wxid_self",
            1_800_000_000,
            1,
            "0123456789abcdef0123456789abcdef",
            "0661a2dbfc34f8e85366ed486fdc0f76",
            1
        )
    );
    assert!(note.tags.is_empty() && note.tag_ids.is_empty());

    // A body-only note (no text item) is still plain text.
    let body_only = stored(1, DEVICE, "").replace(
        "<dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\" htmlid=\"-1\">\
         <datadesc>lab note line one\na &lt; b &amp; \"c\" 'd'\n</datadesc></dataitem>",
        "",
    );
    let parsed = parse_favorite_note(&body_only).unwrap();
    assert!(parsed.is_plain_text(), "{parsed:?}");
    assert_eq!((parsed.body_items, parsed.text_items), (1, 0));
}

#[test]
fn an_edit_keeps_the_source_and_gets_a_new_body_and_text_item() {
    let note = parse_favorite_note(&stored(1, "b3RoZXItZGV2aWNlLWlkLTE=", "")).unwrap();
    let text = "lab note line one\n\na < b & \"c\" 'd'\nedited line";
    let mut edit = note
        .edit(
            text,
            DEVICE,
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
        )
        .unwrap();
    let html = favorite_note_html(text);
    edit.item.body = Some(FavoriteCdnFile {
        url: "synthetic-new-file-id".into(),
        key: "ffeeddccbbaa99887766554433221100".into(),
        digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
    });
    assert_eq!(
        edit.xml().unwrap(),
        format!(
            "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>2</version>\
             <deviceid>{DEVICE}</deviceid>\
             <source sourcetype=\"6\" sourceid=\"{SOURCE}\">\
             <fromusr>wxid_self</fromusr><createtime>1800000000</createtime></source>\
             <datalist><dataitem datatype=\"8\" dataid=\"11111111111111111111111111111111\" \
             datasourceid=\"{SOURCE}\" htmlid=\"WeNoteHtmlFile\">\
             <datafmt>.htm</datafmt><datatitle>11111111111111111111111111111111.htm</datatitle>\
             <datadesc>96B</datadesc><cdn_dataurl>synthetic-new-file-id</cdn_dataurl>\
             <cdn_datakey>ffeeddccbbaa99887766554433221100</cdn_datakey>\
             <head256md5>a3506176752a9773c59003b4e02a9fd6</head256md5>\
             <fullmd5>a3506176752a9773c59003b4e02a9fd6</fullmd5>\
             <fullsize>96</fullsize></dataitem>\
             <dataitem datatype=\"1\" dataid=\"22222222222222222222222222222222\" htmlid=\"-1\">\
             <datadesc>lab note line one\na &lt; b &amp; \"c\" 'd'\nedited line\n</datadesc>\
             </dataitem></datalist></favitem>"
        )
    );
}

#[test]
fn a_tagged_note_keeps_its_tags() {
    let xml = stored(4, DEVICE, "").replace(
        "<taglist></taglist><tagidlist></tagidlist>",
        "<taglist><tag>Work &amp; home</tag><tag>B</tag></taglist>\
         <tagidlist><tagid>3</tagid><tagid>7</tagid></tagidlist>",
    );
    let note = parse_favorite_note(&xml).unwrap();
    assert!(note.is_plain_text());
    assert_eq!(note.tags, ["Work & home", "B"]);
    assert_eq!(note.tag_ids, [3, 7]);
    let mut edit = note.edit("x", DEVICE, "a", "b").unwrap();
    edit.item.body = Some(FavoriteCdnFile {
        url: "u".into(),
        key: "k".into(),
        digest: favorite_note_body_digest(b"<p>x</p>").unwrap(),
    });
    let xml = edit.xml().unwrap();
    assert!(xml.contains("<version>5</version>"));
    assert!(xml.ends_with(
        "</datalist><taglist><tag>Work &amp; home</tag><tag>B</tag></taglist>\
         <tagidlist><tagid>3</tagid><tagid>7</tagid></tagidlist></favitem>"
    ));
}

#[test]
fn notes_with_more_than_plain_text_are_not_edited_here() {
    let picture = "<dataitem datatype=\"2\" dataid=\"33333333333333333333333333333333\" \
                   htmlid=\"WeNote_1\"><datafmt>jpg</datafmt></dataitem>";
    let note = parse_favorite_note(&stored(2, DEVICE, picture)).unwrap();
    assert_eq!(note.media_items, 1);
    assert!(!note.is_plain_text());
    assert!(note.edit("x", DEVICE, "a", "b").is_err());

    let titled = stored(2, DEVICE, "").replace(
        "<deviceid>",
        "<title>Conflicting edit(2026-12-8)</title><deviceid>",
    );
    let note = parse_favorite_note(&titled).unwrap();
    assert_eq!(note.title, "Conflicting edit(2026-12-8)");
    assert!(note.other_fields.is_empty());
    assert!(!note.is_plain_text());

    let described = stored(2, DEVICE, "").replace("<deviceid>", "<desc>note</desc><deviceid>");
    let note = parse_favorite_note(&described).unwrap();
    assert_eq!(note.other_fields, ["desc"]);
    assert!(!note.is_plain_text());

    let to_user = stored(2, DEVICE, "").replace("<createtime>", "<tousr>x</tousr><createtime>");
    assert_eq!(
        parse_favorite_note(&to_user).unwrap().other_fields,
        ["source/tousr"]
    );

    let second_text =
        "<dataitem datatype=\"1\" dataid=\"4\" htmlid=\"-1\"><datadesc>y</datadesc></dataitem>";
    assert!(!parse_favorite_note(&stored(2, DEVICE, second_text))
        .unwrap()
        .is_plain_text());

    assert!(parse_favorite_note("<favitem type=\"1\"><desc>t</desc></favitem>").is_err());
    assert!(parse_favorite_note("<favitem type=\"18\">").is_err());
    assert!(
        parse_favorite_note(&stored(1, DEVICE, "").replace("<version>1", "<version>x")).is_err()
    );
}

#[test]
fn conflict_title_uses_unpadded_date() {
    assert_eq!(
        favorite_note_conflict_title("", 2026, 12, 9).unwrap(),
        "Conflicting edit(2026-12-9)"
    );
    assert_eq!(
        favorite_note_conflict_title("", 2026, 1, 5).unwrap(),
        "Conflicting edit(2026-1-5)"
    );
    assert_eq!(
        favorite_note_conflict_title("Existing", 2026, 12, 9).unwrap(),
        "Conflicting edit(2026-12-9)Existing"
    );
    assert!(favorite_note_conflict_title("", 0, 12, 9).is_err());
    assert!(favorite_note_conflict_title("", 2026, 0, 9).is_err());
    assert!(favorite_note_conflict_title("", 2026, 13, 9).is_err());
    assert!(favorite_note_conflict_title("", 2026, 12, 0).is_err());
    assert!(favorite_note_conflict_title("", 2026, 12, 32).is_err());
}

#[test]
fn a_conflict_copy_writes_title_fresh_source_rolled_back_version_and_tags() {
    // Expected XML is written by hand from static analysis of the official
    // Linux client's conflict-copy builder (`<title>` immediately after
    // `<version>` and before `<deviceid>`, pre-edit `<version>`, fresh random
    // `sourceid`, kept `<createtime>`, body/text data items and tag lists).
    const COPY_SOURCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let xml = stored(3, "b3RoZXItZGV2aWNlLWlkLTE=", "").replace(
        "<taglist></taglist><tagidlist></tagidlist>",
        "<taglist><tag>Work &amp; home</tag></taglist><tagidlist><tagid>9</tagid></tagidlist>",
    );
    let note = parse_favorite_note(&xml).unwrap();
    let text = "lab note line one\n\na < b & \"c\" 'd'\nedited line";
    let mut edit = note
        .edit(
            text,
            DEVICE,
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
        )
        .unwrap();
    let html = favorite_note_html(text);
    edit.item.body = Some(FavoriteCdnFile {
        url: "synthetic-new-file-id".into(),
        key: "ffeeddccbbaa99887766554433221100".into(),
        digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
    });
    let title = favorite_note_conflict_title("", 2026, 12, 9).unwrap();
    let copy = edit.conflict_copy(COPY_SOURCE, &title).unwrap();
    let copy_xml = copy.xml().unwrap();
    let expected = format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>3</version>\
         <title>Conflicting edit(2026-12-9)</title>\
         <deviceid>{DEVICE}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"{COPY_SOURCE}\">\
         <fromusr>wxid_self</fromusr><createtime>1800000000</createtime></source>\
         <datalist><dataitem datatype=\"8\" dataid=\"11111111111111111111111111111111\" \
         datasourceid=\"{COPY_SOURCE}\" htmlid=\"WeNoteHtmlFile\">\
         <datafmt>.htm</datafmt><datatitle>11111111111111111111111111111111.htm</datatitle>\
         <datadesc>96B</datadesc><cdn_dataurl>synthetic-new-file-id</cdn_dataurl>\
         <cdn_datakey>ffeeddccbbaa99887766554433221100</cdn_datakey>\
         <head256md5>a3506176752a9773c59003b4e02a9fd6</head256md5>\
         <fullmd5>a3506176752a9773c59003b4e02a9fd6</fullmd5>\
         <fullsize>96</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"22222222222222222222222222222222\" htmlid=\"-1\">\
         <datadesc>lab note line one\na &lt; b &amp; \"c\" 'd'\nedited line\n</datadesc>\
         </dataitem></datalist>\
         <taglist><tag>Work &amp; home</tag></taglist>\
         <tagidlist><tagid>9</tagid></tagidlist></favitem>"
    );
    assert_eq!(copy_xml, expected);

    // Round-trip through parse_favorite_note extracts the conflict title and
    // body digest while still refusing to edit a titled note as plain text.
    let parsed = parse_favorite_note(&copy_xml).unwrap();
    assert_eq!(parsed.title, "Conflicting edit(2026-12-9)");
    assert_eq!(parsed.version, 3);
    assert_eq!(parsed.source_id, COPY_SOURCE);
    assert_eq!(parsed.created_at, 1_800_000_000);
    assert_eq!(parsed.body_full_md5, "a3506176752a9773c59003b4e02a9fd6");
    assert_eq!(parsed.tags, ["Work & home"]);
    assert_eq!(parsed.tag_ids, [9]);
    assert!(!parsed.is_plain_text());

    // Empty source ID, original source ID, or empty title is rejected.
    assert!(edit.conflict_copy("", &title).is_err());
    assert!(edit.conflict_copy(SOURCE, &title).is_err());
    assert!(edit.conflict_copy(COPY_SOURCE, "").is_err());
}

#[test]
fn server_402_note_with_empty_recommendtaglist_and_blank_picture_metadata_is_editable() {
    // Shape observed in a live CGI 402 detail reply for a note containing a
    // picture (not produced by our encoder; all values below are synthetic):
    // server adds `<recommendtaglist></recommendtaglist>` after `</datalist>`
    // and blanks `<datatitle>`/`<datadesc>` on the `datatype="2"` picture item.
    let server_402_xml = format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>\
         <deviceid>{DEVICE}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"{SOURCE}\">\
         <fromusr>synthetic_self</fromusr><createtime>1800000000</createtime></source>\
         <datalist>\
         <dataitem datatype=\"8\" dataid=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" \
         datasourceid=\"{SOURCE}\" htmlid=\"WeNoteHtmlFile\"><datafmt>.htm</datafmt>\
         <datatitle>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.htm</datatitle><datadesc>172B</datadesc>\
         <cdn_dataurl>synthetic-body-id</cdn_dataurl>\
         <cdn_datakey>00112233445566778899aabbccddeeff</cdn_datakey>\
         <head256md5>11111111111111111111111111111111</head256md5>\
         <fullmd5>11111111111111111111111111111111</fullmd5><fullsize>172</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" htmlid=\"-1\">\
         <datadesc>line one&#x0A;line two&#x0A;</datadesc></dataitem>\
         <dataitem datatype=\"2\" dataid=\"cccccccccccccccccccccccccccccccc\" \
         datasourceid=\"{SOURCE}\" htmlid=\"WeNote_1\"><datafmt>png</datafmt>\
         <datatitle></datatitle><datadesc></datadesc><thumbfullsize>6458</thumbfullsize>\
         <cdn_dataurl>synthetic-pic-id</cdn_dataurl>\
         <cdn_datakey>11223344556677889900aabbccddeeff</cdn_datakey>\
         <cdn_thumburl>synthetic-thumb-id</cdn_thumburl>\
         <cdn_thumbkey>ffeeddccbbaa00998877665544332211</cdn_thumbkey>\
         <head256md5>22222222222222222222222222222222</head256md5>\
         <fullmd5>33333333333333333333333333333333</fullmd5>\
         <thumbhead256md5>44444444444444444444444444444444</thumbhead256md5>\
         <thumbfullmd5>55555555555555555555555555555555</thumbfullmd5>\
         <fullsize>94789</fullsize></dataitem>\
         </datalist><recommendtaglist></recommendtaglist><taglist></taglist>\
         <tagidlist></tagidlist><startype>0</startype><starbizkey></starbizkey></favitem>"
    );

    let note = parse_favorite_note(&server_402_xml).unwrap();
    assert!(note.is_editable(), "{note:?}");
    assert!(note.other_fields.is_empty());
    assert_eq!(note.media.len(), 1);
    let pic = &note.media[0];
    assert_eq!(pic.data_id, "cccccccccccccccccccccccccccccccc");
    assert_eq!(pic.html_id, "WeNote_1");
    assert_eq!(pic.format, "png");
    assert!(pic.title.is_empty());
    assert!(pic.desc.is_empty());
    assert!(pic.carried_over);

    // Self-closing and whitespace-only `<recommendtaglist>` are also editable.
    let self_closing = server_402_xml.replace(
        "<recommendtaglist></recommendtaglist>",
        "<recommendtaglist/>",
    );
    assert!(parse_favorite_note(&self_closing).unwrap().is_editable());
    let whitespace_only = server_402_xml.replace(
        "<recommendtaglist></recommendtaglist>",
        "<recommendtaglist> \n\t </recommendtaglist>",
    );
    assert!(parse_favorite_note(&whitespace_only).unwrap().is_editable());

    // Rebuilding an edit keeps the picture with `<dataitemsource/>`, omits
    // empty `<datatitle>`/`<datadesc>`, and does not emit `<recommendtaglist>`.
    let parts = vec![
        FavoriteNotePart::Text("before".into()),
        FavoriteNotePart::Media(Box::new(pic.clone())),
        FavoriteNotePart::Text("after".into()),
    ];
    let mut edit = note
        .edit_parts(
            parts,
            DEVICE,
            "dddddddddddddddddddddddddddddddd",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        )
        .unwrap();
    let html = edit.item.html().unwrap();
    edit.item.body = Some(FavoriteCdnFile {
        url: "synthetic-new-body-id".into(),
        key: "00112233445566778899aabbccddeeff".into(),
        digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
    });
    let rebuilt = edit.xml().unwrap();
    assert!(!rebuilt.contains("recommendtaglist"), "{rebuilt}");
    assert!(rebuilt.contains("dataid=\"cccccccccccccccccccccccccccccccc\""));
    assert!(rebuilt.contains("<datafmt>png</datafmt><thumbfullsize>6458</thumbfullsize>"));
    assert!(rebuilt.contains("<dataitemsource/>"));

    // A non-empty `<recommendtaglist>` is also skipped (the official client
    // ignores and drops it on rebuild without copying entries into `<taglist>`).
    for non_empty in [
        "<recommendtaglist><tag>Work</tag></recommendtaglist>",
        "<recommendtaglist>Work</recommendtaglist>",
    ] {
        let with_rec = server_402_xml.replace("<recommendtaglist></recommendtaglist>", non_empty);
        let parsed = parse_favorite_note(&with_rec).unwrap();
        assert!(parsed.is_editable(), "expected editable for {non_empty}");
        assert!(parsed.other_fields.is_empty());
        assert!(parsed.tags.is_empty());
        let mut rebuilt_edit = parsed
            .edit_parts(
                vec![
                    FavoriteNotePart::Text("x".into()),
                    FavoriteNotePart::Media(Box::new(parsed.media[0].clone())),
                ],
                DEVICE,
                "dddddddddddddddddddddddddddddddd",
                "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            )
            .unwrap();
        let rebuilt_html = rebuilt_edit.item.html().unwrap();
        rebuilt_edit.item.body = Some(FavoriteCdnFile {
            url: "synthetic-new-body-id".into(),
            key: "00112233445566778899aabbccddeeff".into(),
            digest: favorite_note_body_digest(rebuilt_html.as_bytes()).unwrap(),
        });
        let rebuilt_xml = rebuilt_edit.xml().unwrap();
        assert!(!rebuilt_xml.contains("recommendtaglist"), "{rebuilt_xml}");
        assert!(!rebuilt_xml.contains("<taglist>"), "{rebuilt_xml}");
        assert!(rebuilt_xml.contains("<datafmt>png</datafmt><thumbfullsize>6458</thumbfullsize>"));
    }
}
