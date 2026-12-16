//! Posting and post operations. Every expected XML string and byte string
//! below was written by hand from the official Linux 4.1.13.26 client's tag
//! list and field tables (post serializer, `SnsPostRequest`,
//! `SnsPostResponse`, `SnsObjectOpRequest`), with synthetic values; none was
//! produced by this crate.
use super::*;
use crate::protobuf as p;
use crate::{AccountState, AuthSnapshot, DeviceProfile};

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "wxid_example".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn hex(value: &str) -> Vec<u8> {
    hex::decode(value).unwrap()
}

/// The request without its field 1 (`BaseRequest`), which the account's
/// device fills in.
fn after_base(request: &[u8]) -> &[u8] {
    assert_eq!(request[0], 0x0a, "field 1 first");
    let mut offset = 1;
    let len = p::read_varint(request, &mut offset).unwrap() as usize;
    &request[offset + len..]
}

const ID: u64 = 9_305_357_566_071_262_703; // Above 2^63.

// A text post as the post serializer writes it: every scalar element, empty
// ones as `<tag></tag>`, and the empty media list as `<mediaList/>`. Text
// escapes `&`, `<` and `>` but keeps quotes.
const TEXT_XML: &str = concat!(
    "<TimelineObject><id>0</id><username>wxid_example</username>",
    "<createTime>1700000000</createTime>",
    "<contentDesc>Tea &amp; &lt;cake&gt; \"now\"</contentDesc>",
    "<contentDescShowType>0</contentDescShowType><contentDescScene>0</contentDescScene>",
    "<private>0</private><sourceUserName></sourceUserName><sourceNickName></sourceNickName>",
    "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
    "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
    "<sightFolded>0</sightFolded><showFlag>0</showFlag>",
    "<ContentObject><contentStyle>2</contentStyle><title></title><description></description>",
    "<mediaList/></ContentObject></TimelineObject>",
);

fn text_object() -> PostObject {
    PostObject {
        username: "wxid_example".into(),
        create_time: 1_700_000_000,
        text: "Tea & <cake> \"now\"".into(),
        content: PostContent::Text,
    }
}

#[test]
fn a_text_post_is_written_as_the_post_serializer_writes_it() {
    let xml = post_timeline_object(&text_object(), &PostVisibility::Everyone).unwrap();
    assert_eq!(xml, TEXT_XML);
    // Only me is the one choice that sets `<private>`.
    let private = post_timeline_object(&text_object(), &PostVisibility::OnlyMe).unwrap();
    assert_eq!(
        private,
        TEXT_XML.replace("<private>0</private>", "<private>1</private>")
    );
    let hidden = PostVisibility::HiddenFrom {
        users: vec!["wxid_a".into()],
        tags: vec![],
    };
    assert_eq!(
        post_timeline_object(&text_object(), &hidden).unwrap(),
        TEXT_XML
    );
}

#[test]
fn control_characters_are_written_as_pugixml_references() {
    let object = PostObject {
        text: "a\u{1}b\tc\nd\u{1f}".into(),
        ..text_object()
    };
    let xml = post_timeline_object(&object, &PostVisibility::Everyone).unwrap();
    assert!(xml.contains("<contentDesc>a&#01;b\tc\nd&#31;</contentDesc>"));
}

#[test]
fn photos_carry_the_upload_addresses_and_their_sizes() {
    let object = PostObject {
        username: "wxid_example".into(),
        create_time: 1_700_000_123,
        text: String::new(),
        content: PostContent::Photos(vec![
            PostMedia {
                url: "http://mmsns.example.qpic.cn/mmsns/one/0?a=1&b=2".into(),
                thumb_url: "http://mmsns.example.qpic.cn/mmsns/one/150".into(),
                md5: "00112233445566778899aabbccddeeff".into(),
                width: 1440,
                height: 1080,
                total_size: 120_000,
            },
            PostMedia {
                url: "http://mmsns.example.qpic.cn/mmsns/two/0".into(),
                thumb_url: "http://mmsns.example.qpic.cn/mmsns/two/150".into(),
                md5: String::new(),
                width: 0,
                height: 0,
                total_size: 5,
            },
        ]),
    };
    let expected = concat!(
        "<TimelineObject><id>0</id><username>wxid_example</username>",
        "<createTime>1700000123</createTime><contentDesc></contentDesc>",
        "<contentDescShowType>0</contentDescShowType><contentDescScene>0</contentDescScene>",
        "<private>0</private><sourceUserName></sourceUserName><sourceNickName></sourceNickName>",
        "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
        "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
        "<sightFolded>0</sightFolded><showFlag>0</showFlag>",
        "<ContentObject><contentStyle>1</contentStyle><title></title><description></description>",
        "<mediaList>",
        // A photo's <url> has no md5, and <videoSize> is written for photos too.
        "<media><id>0</id><type>2</type><title></title><description></description>",
        "<private>0</private><userData></userData><subType>0</subType>",
        "<videoSize width=\"1440\" height=\"1080\"/>",
        "<url type=\"1\">http://mmsns.example.qpic.cn/mmsns/one/0?a=1&amp;b=2</url>",
        "<thumb type=\"1\">http://mmsns.example.qpic.cn/mmsns/one/150</thumb>",
        "<size width=\"1440\" height=\"1080\" totalSize=\"120000\"/></media>",
        // No <size> when width and height are both zero.
        "<media><id>0</id><type>2</type><title></title><description></description>",
        "<private>0</private><userData></userData><subType>0</subType>",
        "<videoSize width=\"0\" height=\"0\"/>",
        "<url type=\"1\">http://mmsns.example.qpic.cn/mmsns/two/0</url>",
        "<thumb type=\"1\">http://mmsns.example.qpic.cn/mmsns/two/150</thumb></media>",
        "</mediaList></ContentObject></TimelineObject>",
    );
    let xml = post_timeline_object(&object, &PostVisibility::Everyone).unwrap();
    assert_eq!(xml, expected);
}

#[test]
fn a_video_names_its_md5_and_a_zero_duration() {
    let object = PostObject {
        username: "wxid_example".into(),
        create_time: 1_700_000_456,
        text: "Clip".into(),
        content: PostContent::Video(PostMedia {
            url: "http://snsvideo.example.wechat.com/102/20202/snsvideodownload?filekey=x&dur=5"
                .into(),
            thumb_url: "http://snsvideo.example.qq.com/102/20250/snsvideodownload?filekey=y".into(),
            md5: "00112233445566778899aabbccddeeff".into(),
            width: 1280,
            height: 720,
            total_size: 97_000,
        }),
    };
    let expected = concat!(
        "<TimelineObject><id>0</id><username>wxid_example</username>",
        "<createTime>1700000456</createTime><contentDesc>Clip</contentDesc>",
        "<contentDescShowType>0</contentDescShowType><contentDescScene>0</contentDescScene>",
        "<private>1</private><sourceUserName></sourceUserName><sourceNickName></sourceNickName>",
        "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
        "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
        "<sightFolded>0</sightFolded><showFlag>0</showFlag>",
        "<ContentObject><contentStyle>15</contentStyle><title></title><description></description>",
        "<mediaList><media><id>0</id><type>6</type><title></title><description></description>",
        "<private>0</private><userData></userData><subType>0</subType>",
        "<videoSize width=\"1280\" height=\"720\"/>",
        "<url type=\"1\" md5=\"00112233445566778899aabbccddeeff\">",
        "http://snsvideo.example.wechat.com/102/20202/snsvideodownload?filekey=x&amp;dur=5</url>",
        "<thumb type=\"1\">http://snsvideo.example.qq.com/102/20250/snsvideodownload?filekey=y</thumb>",
        "<size width=\"1280\" height=\"720\" totalSize=\"97000\"/>",
        "<videoDuration>0</videoDuration></media></mediaList></ContentObject></TimelineObject>",
    );
    let xml = post_timeline_object(&object, &PostVisibility::OnlyMe).unwrap();
    assert_eq!(xml, expected);
}

#[test]
fn posts_without_content_or_media_addresses_are_refused() {
    let empty = PostObject {
        text: String::new(),
        ..text_object()
    };
    assert!(post_timeline_object(&empty, &PostVisibility::Everyone).is_err());
    let ten = PostObject {
        content: PostContent::Photos(vec![
            PostMedia {
                url: "u".into(),
                thumb_url: "t".into(),
                ..Default::default()
            };
            10
        ]),
        ..text_object()
    };
    assert!(post_timeline_object(&ten, &PostVisibility::Everyone).is_err());
    let no_thumb = PostObject {
        content: PostContent::Video(PostMedia {
            url: "u".into(),
            ..Default::default()
        }),
        ..text_object()
    };
    assert!(post_timeline_object(&no_thumb, &PostVisibility::Everyone).is_err());
}

#[test]
fn the_client_id_is_the_md5_of_the_publish_time_and_composer_type() {
    // MD5s computed with md5sum from the official format string
    // `publish_<seconds>_<ui type>`.
    assert_eq!(
        post_client_id(1_700_000_000, &PostContent::Text),
        "2d0df0bc285c6b14e50f328b5da80631"
    );
    assert_eq!(
        post_client_id(1_700_000_123, &PostContent::Photos(vec![])),
        "e2fc8b0e2bff46aba71bacdc0279da36"
    );
}

const CLIENT_ID: &[u8] = b"2d0df0bc285c6b14e50f328b5da80631";

fn request(visibility: PostVisibility, mentions: &[&str]) -> PostRequest {
    PostRequest {
        object: text_object(),
        client_id: String::from_utf8(CLIENT_ID.to_vec()).unwrap(),
        visibility,
        mentions: mentions.iter().map(|m| (*m).to_owned()).collect(),
    }
}

/// Field 2: `SKBuiltinBuffer_t {1 iLen 613, 2 TEXT_XML}`, 619 bytes.
fn object_desc() -> Vec<u8> {
    [hex("12eb0408e50412e504"), TEXT_XML.as_bytes().to_vec()].concat()
}

#[test]
fn a_post_to_everyone_sets_only_the_linux_fields() {
    let raw = post_request(&state(), &request(PostVisibility::Everyone, &[])).unwrap();
    let expected = [
        object_desc(),
        hex("2800"), // 5 Privacy 0
        hex("3000"), // 6 SyncFlag 0
        hex("3a20"), // 7 ClientId, 32 bytes
        CLIENT_ID.to_vec(),
        hex("4800"), // 9 0
    ]
    .concat();
    assert_eq!(after_base(&raw), expected.as_slice());
}

#[test]
fn only_me_sets_privacy_and_visible_to_sends_users_and_nonzero_tags() {
    let raw = post_request(&state(), &request(PostVisibility::OnlyMe, &[])).unwrap();
    // The XML says private too; it keeps its length.
    let xml = TEXT_XML.replace("<private>0</private>", "<private>1</private>");
    let expected = [
        hex("12eb0408e50412e504"),
        xml.into_bytes(),
        hex("2801"), // 5 Privacy 1
        hex("3000"),
        hex("3a20"),
        CLIENT_ID.to_vec(),
        hex("4800"),
    ]
    .concat();
    assert_eq!(after_base(&raw), expected.as_slice());

    let visible = PostVisibility::VisibleTo {
        users: vec!["wxid_a".into(), "wxid_b".into()],
        tags: vec![0, 3, 300],
    };
    let raw = post_request(&state(), &request(visible, &["wxid_m"])).unwrap();
    let expected = [
        object_desc(),
        hex("1801"),             // 3 WithUserListCount 1
        hex("2208"),             // 4 WithUserList: SKBuiltinString_t, 8 bytes
        hex("0a06777869645f6d"), //   {1 "wxid_m"}
        hex("2800"),             // 5 Privacy 0
        hex("3000"),             // 6 SyncFlag 0
        hex("3a20"),             // 7 ClientId
        CLIENT_ID.to_vec(),
        hex("4800"),                   // 9 0
        hex("800102"),                 // 16 GroupUserCount 2
        hex("8a01080a06777869645f61"), // 17 GroupUser {1 "wxid_a"}
        hex("8a01080a06777869645f62"), // 17 GroupUser {1 "wxid_b"}
        hex("b00202"),                 // 38 GroupContactTagIdListCount 2 (0 skipped)
        hex("ba020303ac02"),           // 39 packed [3, 300]
    ]
    .concat();
    assert_eq!(after_base(&raw), expected.as_slice());
}

#[test]
fn hidden_from_sends_the_black_lists() {
    let hidden = PostVisibility::HiddenFrom {
        users: vec!["wxid_a".into()],
        tags: vec![7],
    };
    let raw = post_request(&state(), &request(hidden, &[])).unwrap();
    let expected = [
        object_desc(),
        hex("2800"),
        hex("3000"),
        hex("3a20"),
        CLIENT_ID.to_vec(),
        hex("4800"),
        hex("6801"),                 // 13 BlackListCount 1
        hex("72080a06777869645f61"), // 14 BlackList {1 "wxid_a"}
        hex("a00201"),               // 36 BlackContactTagIdListCount 1
        hex("aa020107"),             // 37 packed [7]
    ]
    .concat();
    assert_eq!(after_base(&raw), expected.as_slice());
}

#[test]
fn invalid_requests_are_refused_before_sending() {
    // Mentions are not allowed for only me, nor more than ten.
    assert!(post_request(&state(), &request(PostVisibility::OnlyMe, &["wxid_m"])).is_err());
    let many: Vec<String> = (0..11).map(|n| format!("wxid_{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(post_request(&state(), &request(PostVisibility::Everyone, &many)).is_err());
    // A list visibility needs someone in it; a zero tag does not count.
    let none = PostVisibility::VisibleTo {
        users: vec![],
        tags: vec![0],
    };
    assert!(post_request(&state(), &request(none, &[])).is_err());
    let mut bad = request(PostVisibility::Everyone, &[]);
    bad.client_id = "not hex".into();
    assert!(post_request(&state(), &bad).is_err());
}

// SnsPostResponse {1 BaseResponse {1 Ret 0}, 2 SnsObject {1 Id ID, 2 Username
// "wxid_example", 4 CreateTime 1700000000}, 3 SpamTips "x"}.
const POST_REPLY: &str = concat!(
    "0a020800",
    "121f",
    "08ef9bafcdf8acd1918101",
    "120c777869645f6578616d706c65",
    "2080e2cfaa06",
    "1a0178",
);

#[test]
fn a_post_reply_returns_the_stored_post_and_ignores_spam_tips() {
    let object = decode_post(&hex(POST_REPLY)).unwrap();
    assert_eq!(object.id, ID);
    assert_eq!(object.username, "wxid_example");
    assert_eq!(object.create_time, 1_700_000_000);
}

#[test]
fn a_refused_post_is_a_rejection_and_a_reply_without_a_post_is_invalid() {
    // BaseResponse {1 Ret 201}.
    let error = decode_post(&hex("0a0308c901")).err().unwrap();
    let rejected = error.downcast_ref::<crate::ServiceRejected>().unwrap();
    assert_eq!(rejected.code, 201);
    for raw in [
        "0a020800",         // code 0, no post
        "0a0208001200",     // an empty post
        "0a02080012022001", // a post without an ID
        "0a",               // truncated
    ] {
        let error = decode_post(&hex(raw)).err().unwrap();
        assert!(
            format!("{error:#}").starts_with(REPLY_INVALID_CODE),
            "{raw}: {error:#}"
        );
        assert!(error.downcast_ref::<crate::ServiceRejected>().is_none());
    }
}

const REPLY_INVALID_CODE: &str = "moments_reply_invalid";

#[test]
fn deleting_a_post_sends_op_type_one_without_ext() {
    let raw = object_op_request(&state(), ID, ObjectOp::Delete).unwrap();
    // 2 OpCount 1; 3 SnsObjectOp {1 Id ID, 2 OpType 1}.
    let expected = hex("10011a0d08ef9bafcdf8acd19181011001");
    assert_eq!(after_base(&raw), expected.as_slice());
    assert!(object_op_request(&state(), 0, ObjectOp::Delete).is_err());
    decode_object_op(&hex("0a020800")).unwrap();
    let error = decode_object_op(&hex("0a0b08f3ffffffffffffffff01")).unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        -13
    );
    assert!(decode_object_op(&hex("ff")).is_err());
}

#[test]
fn cover_post_sets_content_style_7_offset_and_post_from_1() {
    let thumb = PostMedia::new(
        "https://example.invalid/thumb".into(),
        "https://example.invalid/thumb-s".into(),
        "0123456789abcdef0123456789abcdef".into(),
        (1080, 810),
        12_345,
    );
    let cover = PostMedia::new(
        "https://example.invalid/cover".into(),
        "https://example.invalid/cover-s".into(),
        "fedcba9876543210fedcba9876543210".into(),
        (1440, 1080),
        54_321,
    );
    let object = PostObject::new(
        "wxid_example".into(),
        1_700_000_000,
        String::new(),
        PostContent::Cover {
            thumb,
            cover,
            offset: 1250,
        },
    );
    let xml = post_timeline_object(&object, &PostVisibility::Everyone).unwrap();
    assert!(xml.contains("<snsCoverOffset>1250</snsCoverOffset>"));
    assert!(xml.contains("<contentStyle>7</contentStyle>"));
    assert_eq!(xml.matches("<media>").count(), 2);

    let req = PostRequest::new(
        object,
        "0123456789abcdef0123456789abcdef".into(),
        PostVisibility::Everyone,
        vec![],
    );
    let raw = post_request(&state(), &req).unwrap();
    let fields = p::decode(&raw).unwrap();
    assert_eq!(p::scalar(&fields, 8).unwrap(), 1);
}

#[path = "moments_post_cards_tests.rs"]
mod cards;
