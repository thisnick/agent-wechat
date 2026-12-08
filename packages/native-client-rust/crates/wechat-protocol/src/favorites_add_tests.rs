use super::*;
use crate::favorites::{FavoriteCdnFile, FavoriteFileDigest};

/// Hex with spaces for readability.
fn hex(text: &str) -> Vec<u8> {
    hex::decode(text.split_whitespace().collect::<String>()).unwrap()
}

// The byte strings passed to `hex(...)` below are written by hand from the
// official client's field layout for each message, field by field, not
// produced by this crate's encoder. The expected XML strings are written by
// hand from the official client's element order and escaping; the text
// favorite's shape is the one the official client was seen sending (with
// synthetic values here). The `%.17g` and MD5 vectors come from C's printf
// (through Python) and Python's hashlib.

const BASE: [u8; 2] = [0x10, 0x2a];
const SERVER_ID: u64 = 4_000_000_000_000_000_001;

fn source(from: &str, to: &str, real_sender: &str) -> FavoriteMessageSource {
    FavoriteMessageSource {
        from_user: from.into(),
        to_user: to.into(),
        real_sender: real_sender.into(),
        server_id: SERVER_ID,
        own_username: "wxid_self".into(),
    }
}

fn text(source: FavoriteMessageSource, text: &str) -> FavoriteChatItem {
    FavoriteChatItem {
        source,
        content: FavoriteMessageContent::Text(text.into()),
        created_at: 1_800_000_000,
    }
}

#[test]
fn add_request_carries_client_id_type_source_and_xml() {
    let request = FavoriteAddRequest {
        client_id: "71700000000".into(),
        item_type: 1,
        source_type: 21,
        source_id: "123".into(),
        xml: "<favitem/>".into(),
    };
    assert_eq!(
        add_body(BASE.to_vec(), &request).unwrap(),
        hex("0a02 102a
             120b 3731373030303030303030
             1801
             2015
             2a03 313233
             320a 3c6661766974656d2f3e")
    );
    for broken in [
        FavoriteAddRequest {
            client_id: String::new(),
            ..request.clone()
        },
        FavoriteAddRequest {
            source_id: String::new(),
            ..request.clone()
        },
        FavoriteAddRequest {
            xml: String::new(),
            ..request.clone()
        },
        FavoriteAddRequest {
            item_type: 0,
            ..request.clone()
        },
    ] {
        assert!(add_body(vec![], &broken).is_err());
    }
}

#[test]
fn touch_request_sends_only_the_update_time_index() {
    assert_eq!(
        touch_body(BASE.to_vec(), 300, 1_800_000_000).unwrap(),
        hex("0a02 102a 10ac02 1801 2208 0801 1080a4a7da06 2800")
    );
    assert!(touch_body(vec![], 0, 1).is_err());
}

#[test]
fn add_reply_reads_id_sequence_usage_and_version() {
    let raw = hex("0a04 0800 1200
         1003
         18fb9a0c
         2037
         2801
         320a 3c6661766974656d2f3e
         3880a4a7da06
         4000");
    let reply = decode_add(&raw).unwrap();
    assert_eq!(
        (
            reply.ret,
            reply.id,
            reply.update_seq,
            reply.used_bytes,
            reply.version
        ),
        (0, 3, 200_059, 55, 1)
    );
    assert!(reply.applied() && reply.failed_file_ids.is_empty());
    assert_eq!(reply.raw, raw);
}

/// A refused add with result -399 (a sign-extended int32), an ID the server
/// still returned, and two missing file IDs.
#[test]
fn refused_add_keeps_its_result_id_and_failed_files() {
    let raw = hex("0a0d 08f1fcffffffffffffff01 1200
         1007
         4a05 0a03616263
         4a02 0a00");
    let reply = decode_add(&raw).unwrap();
    assert_eq!((reply.ret, reply.id), (ADD_MISSING_FILES, 7));
    assert_eq!(reply.failed_file_ids, ["abc", ""]);
    assert!(!reply.applied());
}

/// A whole-request refusal (-13 here) is a result like any other.
#[test]
fn every_result_is_returned() {
    let raw = hex("0a0d 08f3ffffffffffffffff01 1200");
    let add = decode_add(&raw).unwrap();
    assert_eq!((add.ret, add.id), (-13, 0));
    assert!(!add.applied());
    assert_eq!(decode_touch(&raw).unwrap().ret, -13);
}

#[test]
fn touch_reply_reads_sequence_and_time() {
    let raw = hex("0a04 0800 1200
         120a 3c6661766974656d2f3e
         18fb9a0c
         2000
         2881a4a7da06
         3000
         4202 0a00");
    let reply = decode_touch(&raw).unwrap();
    assert_eq!(
        (reply.ret, reply.update_seq, reply.update_time),
        (0, 200_059, 1_800_000_001)
    );
}

#[test]
fn sent_one_to_one_text_names_the_peer_in_source_id_and_fromusr() {
    let item = text(source("wxid_self", "wxid_peer", ""), "hello");
    assert_eq!(item.item_type(), 1);
    assert_eq!(item.source.source_type(), FavoriteSourceType::Chat);
    assert_eq!(
        item.xml().unwrap(),
        "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version><desc>hello</desc>\
         <source sourcetype=\"21\" sourceid=\"wxid_peer#4000000000000000001\">\
         <fromusr>wxid_peer</fromusr><tousr>wxid_peer</tousr><realchatname>wxid_self</realchatname>\
         <msgid>4000000000000000001</msgid><createtime>1800000000</createtime></source></favitem>"
    );
}

#[test]
fn source_fields_follow_the_official_truth_table() {
    // (from, to, real sender) -> (sourcetype, sourceid, fromusr, tousr, realchatname)
    let id = "4000000000000000001";
    let cases = [
        // Received one-to-one.
        (
            ("wxid_peer", "wxid_self", ""),
            ("21", id.to_owned(), "wxid_peer", "wxid_self", "wxid_peer"),
        ),
        // Sent to File Transfer.
        (
            ("wxid_self", "filehelper", ""),
            ("21", id.to_owned(), "filehelper", "filehelper", "wxid_self"),
        ),
        // Received in a group.
        (
            ("room@chatroom", "wxid_self", "wxid_member"),
            (
                "22",
                id.to_owned(),
                "room@chatroom",
                "wxid_self",
                "wxid_member",
            ),
        ),
        // Sent in a group.
        (
            ("wxid_self", "room@chatroom", "wxid_self"),
            (
                "22",
                id.to_owned(),
                "wxid_self",
                "room@chatroom",
                "wxid_self",
            ),
        ),
        // Received from an official account.
        (
            ("gh_example", "wxid_self", ""),
            ("23", id.to_owned(), "gh_example", "wxid_self", "gh_example"),
        ),
        // Sent to an official account.
        (
            ("wxid_self", "gh_example", ""),
            (
                "23",
                format!("gh_example#{id}"),
                "gh_example",
                "gh_example",
                "wxid_self",
            ),
        ),
    ];
    for ((from, to, member), (kind, source_id, fromusr, tousr, chat)) in cases {
        let xml = text(source(from, to, member), "x").xml().unwrap();
        let expected = format!(
            "<source sourcetype=\"{kind}\" sourceid=\"{source_id}\"><fromusr>{fromusr}</fromusr>\
             <tousr>{tousr}</tousr><realchatname>{chat}</realchatname><msgid>{id}</msgid>"
        );
        assert!(xml.contains(&expected), "{from} -> {to}: {xml}");
    }
}

#[test]
fn group_member_without_name_leaves_realchatname_out() {
    let xml = text(source("wxid_self", "room@chatroom", ""), "x")
        .xml()
        .unwrap();
    assert!(xml.contains("<tousr>room@chatroom</tousr><msgid>"));
}

#[test]
fn text_and_attributes_are_escaped_like_the_official_writer() {
    let xml = text(
        source("wxid_peer", "wxid_self", ""),
        "a&b<c>d\"e'f\tg\nh\ri\u{1}j\u{1f}",
    )
    .xml()
    .unwrap();
    assert!(xml.contains("<desc>a&amp;b&lt;c&gt;d\"e'f\tg\nh\ri&#01;j&#31;</desc>"));
    let mut attribute = Writer::default();
    attribute
        .empty("x", &[("a", "q\"<>&'\t\n\r\u{2}")])
        .unwrap();
    assert_eq!(
        attribute.0,
        "<x a=\"q&quot;&lt;>&amp;'&#09;&#10;&#13;&#02;\"/>"
    );
    assert!(text(source("wxid_peer", "wxid_self", ""), "a\0b")
        .xml()
        .is_err());
}

#[test]
fn messages_without_a_server_id_or_text_are_refused() {
    let mut no_id = source("wxid_peer", "wxid_self", "");
    no_id.server_id = 0;
    assert!(text(no_id, "x").xml().is_err());
    assert!(text(source("wxid_peer", "wxid_self", ""), "")
        .xml()
        .is_err());
}

#[test]
fn link_has_an_empty_data_item_and_web_page() {
    let item = FavoriteChatItem {
        source: source("wxid_peer", "wxid_self", ""),
        content: FavoriteMessageContent::Link(FavoriteLinkContent {
            app_id: "wx1234".into(),
            url: "https://example.com/a?b=1&c=2".into(),
            title: "T".into(),
            description: "D".into(),
            thumb_url: "https://example.com/t.jpg".into(),
            source_username: "gh_pub".into(),
            source_display_name: "Pub".into(),
            data_id: "0123456789abcdef0123456789abcdef".into(),
        }),
        created_at: 1_800_000_000,
    };
    assert_eq!(item.item_type(), 5);
    assert_eq!(
        item.xml().unwrap(),
        "<favitem type=\"5\"><ctrlflag>0</ctrlflag><version>0</version>\
         <source sourcetype=\"21\" sourceid=\"4000000000000000001\"><fromusr>wxid_peer</fromusr>\
         <tousr>wxid_self</tousr><realchatname>wxid_peer</realchatname><msgid>4000000000000000001</msgid>\
         <appid>wx1234</appid><link>https://example.com/a?b=1&amp;c=2</link><brandid>gh_pub</brandid>\
         <createtime>1800000000</createtime></source><datalist><dataitem datatype=\"5\" \
         dataid=\"0123456789abcdef0123456789abcdef\" datasourceid=\"4000000000000000001\"/></datalist>\
         <weburlitem><pagetitle>T</pagetitle><pagedesc>D</pagedesc>\
         <clean_url>https://example.com/a?b=1&amp;c=2</clean_url>\
         <pagethumb_url>https://example.com/t.jpg</pagethumb_url><appmsgshareitem>\
         <srcusername>gh_pub</srcusername><srcdisplayname>Pub</srcdisplayname></appmsgshareitem>\
         </weburlitem></favitem>"
    );
    let minimal = FavoriteChatItem {
        content: FavoriteMessageContent::Link(FavoriteLinkContent {
            url: "https://example.com/".into(),
            data_id: "d".into(),
            ..FavoriteLinkContent::default()
        }),
        ..item
    };
    assert!(minimal.xml().unwrap().ends_with(
        "<msgid>4000000000000000001</msgid><link>https://example.com/</link>\
         <createtime>1800000000</createtime></source><datalist><dataitem datatype=\"5\" dataid=\"d\" \
         datasourceid=\"4000000000000000001\"/></datalist><weburlitem>\
         <clean_url>https://example.com/</clean_url><appmsgshareitem/></weburlitem></favitem>"
    ));
}

#[test]
fn location_writes_coordinates_as_17_significant_digits() {
    let item = FavoriteChatItem {
        source: source("wxid_peer", "wxid_self", ""),
        content: FavoriteMessageContent::Location(FavoriteLocationContent {
            latitude: 31.230416,
            longitude: 121.473701,
            scale: 15,
            label: "Example & Road".into(),
            poi_name: "Park".into(),
            poi_id: String::new(),
        }),
        created_at: 1_800_000_000,
    };
    assert_eq!(item.item_type(), 6);
    assert!(item.xml().unwrap().ends_with(
        "<createtime>1800000000</createtime></source><locitem><lng>121.47370100000001</lng>\
         <lat>31.230416000000002</lat><scale>15</scale><label>Example &amp; Road</label>\
         <poiname>Park</poiname></locitem></favitem>"
    ));
}

#[test]
fn doubles_match_c_printf_17g() {
    let cases = [
        (39.9, "39.899999999999999"),
        (0.1, "0.10000000000000001"),
        (116.397, "116.39700000000001"),
        (-45.25, "-45.25"),
        (12.5, "12.5"),
        (15.0, "15"),
        (0.0, "0"),
        (-0.0, "-0"),
        (1e21, "1e+21"),
        (1.5e-5, "1.5e-05"),
        (0.0001, "0.0001"),
        (123_456_789_012_345_678.0, "1.2345678901234568e+17"),
    ];
    for (value, expected) in cases {
        assert_eq!(format_double(value), expected, "{value}");
    }
}

#[test]
fn data_id_is_md5_of_time_and_random_number() {
    assert_eq!(
        favorite_data_id(1_700_000_000_000, 12345),
        "94ad263df35c804ddadb4f4715183d47"
    );
    // Only the low 31 bits of the random number are used.
    assert_eq!(
        favorite_data_id(1_700_000_000_000, u32::MAX),
        "b72fc5ac96ffd3e0f69751fceb62b0a5"
    );
}

fn cdn(url: &str, key: &str, size: u32) -> FavoriteCdnFile {
    FavoriteCdnFile {
        url: url.into(),
        key: key.into(),
        digest: FavoriteFileDigest {
            head256md5: format!("{url}-head"),
            full_md5: format!("{url}-full"),
            size,
        },
    }
}

#[test]
fn pictures_and_videos_name_their_cdn_files_in_the_official_order() {
    let media = FavoriteMediaContent {
        data_id: "d".into(),
        format: "jpg".into(),
        duration: 12,
        data: Some(cdn("data", "k1", 3000)),
        thumb: Some(cdn("thumb", "k2", 200)),
    };
    let item = |content| FavoriteChatItem {
        source: source("wxid_peer", "wxid_self", ""),
        content,
        created_at: 1_800_000_000,
    };
    let image = item(FavoriteMessageContent::Image(media.clone()));
    assert_eq!(image.item_type(), 2);
    assert!(image.xml().unwrap().ends_with(
        "<createtime>1800000000</createtime></source><datalist><dataitem datatype=\"2\" dataid=\"d\" \
         datasourceid=\"4000000000000000001\"><datafmt>jpg</datafmt><thumbfullsize>200</thumbfullsize>\
         <cdn_dataurl>data</cdn_dataurl><cdn_datakey>k1</cdn_datakey><cdn_thumburl>thumb</cdn_thumburl>\
         <cdn_thumbkey>k2</cdn_thumbkey><head256md5>data-head</head256md5><fullmd5>data-full</fullmd5>\
         <thumbhead256md5>thumb-head</thumbhead256md5><thumbfullmd5>thumb-full</thumbfullmd5>\
         <fullsize>3000</fullsize></dataitem></datalist></favitem>"
    ));
    // A video never writes a format, adds its duration, and without a
    // thumbnail leaves the thumbnail fields out.
    let video = item(FavoriteMessageContent::Video(FavoriteMediaContent {
        thumb: None,
        ..media.clone()
    }));
    assert_eq!(video.item_type(), 4);
    assert!(video.xml().unwrap().ends_with(
        "<datalist><dataitem datatype=\"4\" dataid=\"d\" datasourceid=\"4000000000000000001\">\
         <cdn_dataurl>data</cdn_dataurl><cdn_datakey>k1</cdn_datakey><head256md5>data-head</head256md5>\
         <fullmd5>data-full</fullmd5><fullsize>3000</fullsize><duration>12</duration></dataitem>\
         </datalist></favitem>"
    ));
    let not_uploaded = item(FavoriteMessageContent::Image(FavoriteMediaContent {
        data: None,
        ..media
    }));
    assert!(not_uploaded.xml().is_err());
}

// Expected XML written by hand from the static description of the official
// client's standalone text add (`favorites::create_notes`): type 1, control
// fields, `<desc>`, then a source of type 6 whose ID is the MD5 of the text,
// with only `<fromusr>` and `<createtime>`.
#[test]
fn standalone_text_names_only_the_account_and_hashes_its_text() {
    let item = FavoriteTextItem {
        text: "a < b & c".into(),
        own_username: "wxid_self".into(),
        created_at: 1_700_000_000,
    };
    // MD5 of the UTF-8 bytes of "a < b & c", computed outside this crate.
    let expected_id = "9fe56c6419fc78dd26313d63834b877f";
    assert_eq!(item.source_id(), expected_id);
    assert_eq!(item.item_type(), 1);
    assert_eq!(item.source_type().code(), 6);
    assert_eq!(
        item.xml().unwrap(),
        format!(
            "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version>\
             <desc>a &lt; b &amp; c</desc><source sourcetype=\"6\" sourceid=\"{expected_id}\">\
             <fromusr>wxid_self</fromusr><createtime>1700000000</createtime></source></favitem>"
        )
    );
}

#[test]
fn standalone_text_must_not_be_empty() {
    let item = FavoriteTextItem {
        text: String::new(),
        own_username: "wxid_self".into(),
        created_at: 1,
    };
    assert!(item.xml().is_err());
}
