use super::*;
use crate::protobuf as p;
use crate::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use crate::{AccountState, AuthSnapshot, DeviceProfile};
use std::sync::Mutex;

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "synthetic_self".into(),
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

const ID: u64 = 9_305_357_566_071_262_703; // Above 2^63.

// One `SnsObject` written out field by field from the Linux 4.1.13.26
// `micromsg.SnsObject` and `micromsg.SnsCommentInfo` tables, with synthetic
// values. It was produced by hand from those tables, not by this crate.
const OBJECT: &str = concat!(
    "08ef9bafcdf8acd1918101",     // 1 Id = ID (varint, top bit set)
    "120b777869645f617574686f72", // 2 Username "wxid_author"
    "1a06417574686f72",           // 3 Nickname "Author"
    "2080e2cfaa06",               // 4 CreateTime 1700000000
    // 5 ObjectDesc: SKBuiltinBuffer_t {1 iLen 61, 2 "<TimelineObject><id>…</id></TimelineObject>"}
    "2a41083d123d3c54696d656c696e654f626a6563743e3c69643e3933303533353735363630373132363237",
    "30333c2f69643e3c2f54696d656c696e654f626a6563743e",
    "3001", // 6 LikeFlag 1
    "3801", // 7 LikeCount 1
    // 9 LikeUserList: {1 "wxid_liker", 2 "Liker", 4 Type 1, 6 CreateTime 1700000100}
    "4a1b0a0a777869645f6c696b657212054c696b6572200130e4e2cfaa06",
    "5001", // 10 CommentCount 1
    // 12 CommentUserList, one comment:
    "62b301",
    "0a0b777869645f667269656e64", //   1 Username "wxid_friend"
    "1206467269656e64",           //   2 Nickname "Friend"
    "2002",                       //   4 Type 2
    "2a026869",                   //   5 Content "hi"
    "30c8e3cfaa06",               //   6 CreateTime 1700000200
    "3809",                       //   7 CommentId 9
    "4003",                       //   8 ReplyCommentId 3
    "4a0a777869645f6c696b6572",   //   9 ReplyUsername "wxid_liker"
    "5001",                       //   10 IsNotRichText 1
    "584d",                       //   11 ReplyCommentId2 77
    "60858080808080808080",
    "01",   // 12 CommentId2 2^63 + 5
    "7004", //   14 CommentFlag 4
    // 15 SnsEmojiInfo {1 Md5, 3 Width 120, 4 Height -2 (sign-extended int32)}
    "7a2f0a2030313233343536373839616263646566303132333435363738396162636465661878",
    "20feffffffffffffffff01",
    "800101",                   //   16 SnsEmojiInfoCount 1
    "9801ffffffffffffffffff01", //   19 CommentContentType -1
    "a00101",                   //   20 SnsCommentImageInfoCount 1
    // 21 SnsCommentImageInfo {1 Url, 9 Width 640, 14 MediaId "media-1"}
    "aa012b0a1d687474703a2f2f73686d6d736e732e717069632e636e2f73616d706c654880057207",
    "6d656469612d31",
    "800105",                           // 16 ExtFlag 5
    "9a0102082a",                       // 19 GroupList: SnsGroup {1 GroupId 42}
    "a00101",                           // 20 IsNotRichText 1
    "c2010d0a0b777869645f68696464656e", // 24 BlackList: SKBuiltinString_t "wxid_hidden"
    "c80101",                           // 25 DeleteFlag 1
    "da010c0a0a777869645f73686f776e",   // 27 GroupUser: SKBuiltinString_t "wxid_shown"
    "f2010b081e10011a05302d313030",     // 30 PreDownloadInfo {1 30, 2 1, 3 "0-100"}
    "da02020708",                       // 43 BlackContactTagIdList, packed [7, 8]
    "e80209",                           // 45 GroupContactTagIdList, unpacked 9
    "980302",                           // 51 guideTop 2
    "a00301",                           // 52 isTop 1
);

fn hex(value: &str) -> Vec<u8> {
    hex::decode(value).unwrap()
}

#[test]
fn an_object_written_from_the_linux_tables_decodes_every_field() {
    let object = SnsObject::decode(&hex(OBJECT)).unwrap();
    assert_eq!(object.id, ID);
    assert_eq!(
        (object.username.as_str(), object.nickname.as_str()),
        ("wxid_author", "Author")
    );
    assert_eq!(object.create_time, 1_700_000_000);
    assert_eq!(
        object.object_desc,
        format!("<TimelineObject><id>{ID}</id></TimelineObject>").into_bytes()
    );
    assert_eq!((object.like_flag, object.like_count), (1, 1));
    assert_eq!(object.likes.len(), 1);
    assert_eq!(object.likes[0].username, "wxid_liker");
    assert_eq!(
        (object.likes[0].kind, object.likes[0].create_time),
        (1, 1_700_000_100)
    );
    assert_eq!(object.comment_count, 1);
    let comment = &object.comments[0];
    assert_eq!(
        (comment.username.as_str(), comment.content.as_str()),
        ("wxid_friend", "hi")
    );
    assert_eq!(
        (comment.kind, comment.comment_id, comment.reply_comment_id),
        (2, 9, 3)
    );
    assert_eq!(comment.reply_username, "wxid_liker");
    assert_eq!(
        (comment.reply_comment_id2, comment.comment_id2),
        (77, (1 << 63) + 5)
    );
    assert_eq!((comment.is_not_rich_text, comment.comment_flag), (1, 4));
    assert_eq!(comment.content_type, -1);
    assert_eq!(comment.emojis.len(), 1);
    assert_eq!(comment.emojis[0].md5, "0123456789abcdef0123456789abcdef");
    assert_eq!(
        (comment.emojis[0].width, comment.emojis[0].height),
        (120, -2)
    );
    assert_eq!((comment.emoji_count, comment.image_count), (1, 1));
    assert_eq!(comment.images[0].url, "http://shmmsns.qpic.cn/sample");
    assert_eq!(comment.images[0].width, 640);
    assert_eq!(comment.images[0].media_id, "media-1");
    assert_eq!(object.ext_flag, 5);
    assert_eq!(object.group_ids, vec![42]);
    assert_eq!(object.is_not_rich_text, 1);
    assert_eq!(object.black_list, vec!["wxid_hidden".to_owned()]);
    assert_eq!(object.delete_flag, 1);
    assert_eq!(object.group_users, vec!["wxid_shown".to_owned()]);
    let predownload = object.predownload.as_ref().unwrap();
    assert_eq!((predownload.percent, predownload.net_type), (30, 1));
    assert_eq!(predownload.no_pre_download_range, "0-100");
    assert_eq!(object.black_contact_tags, vec![7, 8]);
    assert_eq!(object.group_contact_tags, vec![9]);
    assert_eq!((object.guide_top, object.is_top), (2, 1));
    assert_eq!(object.no_change, 0);
}

#[test]
fn a_feed_reply_carries_its_hash_posts_and_session() {
    // SnsTimeLineResponse {1 BaseResponse {1 Ret 0}, 2 FirstPageMd5 "page-md5",
    // 3 ObjectCount 1, 4 the object above, 6 ObjectCountForSameMd5 0,
    // 11 Session SKBuiltinBuffer_t {1 3, 2 "ses"}}.
    let raw = [
        hex("0a0208001208706167652d6d6435180122"),
        p::varint(OBJECT.len() as u64 / 2),
        hex(OBJECT),
        hex("30005a0708031203736573"),
    ]
    .concat();
    let page = decode_timeline(&raw).unwrap();
    assert_eq!(page.first_page_md5, "page-md5");
    assert_eq!(page.objects.len(), 1);
    assert_eq!(page.objects[0].id, ID);
    assert_eq!(page.session.as_deref(), Some(b"ses".as_slice()));
    assert_eq!(page.object_count_for_same_md5, 0);
}

#[test]
fn a_nonzero_base_response_is_a_service_rejection() {
    // BaseResponse {1 Ret -13}, sign-extended.
    let raw = hex("0a0b08f3ffffffffffffffff01");
    for error in [
        decode_timeline(&raw).err().unwrap(),
        decode_user_page(&raw).err().unwrap(),
        decode_object_detail(&raw, ID).err().unwrap(),
    ] {
        let rejected = error.downcast_ref::<crate::ServiceRejected>().unwrap();
        assert_eq!(rejected.code, -13);
        assert!(matches!(rejected.service, crate::Service::Moments));
    }
}

#[test]
fn a_detail_reply_without_a_post_is_none_and_another_post_is_refused() {
    assert!(decode_object_detail(&hex("0a020800"), ID)
        .unwrap()
        .is_none());
    // Field 2 present but empty, and an object without an ID.
    assert!(decode_object_detail(&hex("0a0208001200"), ID)
        .unwrap()
        .is_none());
    assert!(decode_object_detail(&hex("0a02080012022001"), ID)
        .unwrap()
        .is_none());
    let reply = [
        hex("0a02080012"),
        p::varint(OBJECT.len() as u64 / 2),
        hex(OBJECT),
    ]
    .concat();
    assert_eq!(decode_object_detail(&reply, ID).unwrap().unwrap().id, ID);
    assert!(decode_object_detail(&reply, ID + 1).is_err());
}

fn numbers(raw: &[u8]) -> Vec<u32> {
    p::decode(raw).unwrap().iter().map(|f| f.number).collect()
}

#[test]
fn feed_requests_set_the_linux_fields_and_never_send_advertising_data() {
    let first = timeline_request(
        &state(),
        &TimelineRequest {
            first_page_md5: "cached".into(),
            session: b"session".to_vec(),
            network_type: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        numbers(&first),
        [1, 2, 3, 4, 5, 6, 7, 8, 11, 13, 14, 15, 16, 29]
    );
    let fields = p::decode(&first).unwrap();
    assert_eq!(p::data(&fields, 2).unwrap(), b"cached");
    assert_eq!(
        p::unbuffer(p::data(&fields, 7).unwrap()).unwrap(),
        b"session"
    );
    assert_eq!(p::scalar(&fields, 8).unwrap(), 1);
    let next = timeline_request(
        &state(),
        &TimelineRequest {
            max_id: ID,
            first_page_md5: "cached".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        numbers(&next),
        [1, 3, 4, 5, 6, 7, 8, 11, 13, 14, 15, 16, 29]
    );
    assert_eq!(p::scalar(&p::decode(&next).unwrap(), 3).unwrap(), ID);
}

#[test]
fn album_and_detail_requests_set_the_linux_fields() {
    let album = user_page_request(
        &state(),
        &UserPageRequest {
            username: "wxid_friend".into(),
            max_id: ID,
            first_page_md5: "resent in a continuation".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(numbers(&album), [1, 2, 3, 4, 5, 6, 7, 9]);
    let fields = p::decode(&album).unwrap();
    // The hash is sent as given, with a later MaxId too: the official client's
    // continuation loop changes only MaxId on the first request.
    assert_eq!(p::data(&fields, 2).unwrap(), b"resent in a continuation");
    assert_eq!(p::data(&fields, 3).unwrap(), b"wxid_friend");
    assert_eq!(p::scalar(&fields, 4).unwrap(), ID);
    let detail = object_detail_request(&state(), ID).unwrap();
    assert_eq!(numbers(&detail), [1, 2, 3]);
    let fields = p::decode(&detail).unwrap();
    assert_eq!(
        (
            p::scalar(&fields, 2).unwrap(),
            p::scalar(&fields, 3).unwrap()
        ),
        (ID, 0)
    );
    assert!(object_detail_request(&state(), 0).is_err());
}

fn source(kind: SnsMediaKind, url: &str, key: u64, enc_idx: i32, token: &str) -> SnsMediaSource {
    SnsMediaSource {
        kind,
        url: url.into(),
        key,
        enc_idx,
        token: token.into(),
        enc_key: None,
        md5: None,
    }
}

#[test]
fn media_addresses_get_idx_and_token_only_with_a_key_and_index() {
    let base = "http://mmsns.c2c.wechat.com/mmsns/sample/0";
    let (url, key) = source(SnsMediaKind::Image, base, 77, 1, "tok")
        .request()
        .unwrap();
    assert_eq!(
        url.as_str(),
        "https://mmsns.c2c.wechat.com/mmsns/sample/0?idx=1&token=tok"
    );
    assert_eq!(key, 77);
    // A key and index without a token: idx only, and no decryption key.
    let (url, key) = source(SnsMediaKind::Image, base, 77, 1, "")
        .request()
        .unwrap();
    assert_eq!(url.query(), Some("idx=1"));
    assert_eq!(key, 0);
    // No key or no index: the address is left as it is.
    for (key, index) in [(0, 1), (77, 0)] {
        let (url, decrypt) = source(SnsMediaKind::Image, base, key, index, "tok")
            .request()
            .unwrap();
        assert_eq!(url.query(), None);
        assert_eq!(decrypt, 0);
    }
    // An existing parameter is replaced, not repeated.
    let (url, _) = source(SnsMediaKind::Image, &format!("{base}?idx=9&a=b"), 7, 2, "t")
        .request()
        .unwrap();
    assert_eq!(url.query(), Some("a=b&idx=2&token=t"));
}

#[test]
fn the_enc_key_wins_and_videos_keep_their_scheme() {
    let mut video = source(
        SnsMediaKind::Video,
        "http://snsvideo.c2c.wechat.com/102/20202/snsvideodownload?encfilekey=x&token=y&idx=1",
        0,
        0,
        "",
    );
    video.enc_key = Some(3_558_820_292);
    let (url, key) = video.request().unwrap();
    assert_eq!(url.scheme(), "http");
    assert_eq!(url.query(), Some("encfilekey=x&token=y&idx=1"));
    assert_eq!(key, 3_558_820_292);
    // Without <enc> 1, a video uses its address's key whenever the index is not negative.
    video.enc_key = None;
    video.key = 5;
    assert_eq!(video.request().unwrap().1, 5);
    video.enc_idx = -1;
    assert_eq!(video.request().unwrap().1, 0);
}

#[test]
fn only_wechat_media_hosts_on_default_ports_are_requested() {
    for url in [
        "https://mmsns.qpic.cn.invalid/x",
        "https://127.0.0.1/x",
        "file:///etc/passwd",
        "https://user@mmsns.qpic.cn/x",
        "https://mmsns.qpic.cn:8443/x",
        "https://mmsns.qpic.cn/x#fragment",
        "https://qq.com/x",
    ] {
        assert!(media_url(url, SnsMediaKind::Image).is_err(), "{url}");
    }
    assert!(media_url("http://szzjwxsns.video.qq.com/x", SnsMediaKind::Video).is_ok());
}

const PNG: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082";

struct Recorded {
    response: HttpResponse,
    seen: Mutex<Vec<HttpRequest>>,
}
impl HttpTransport for Recorded {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
    ) -> TransportFuture<'a, anyhow::Result<HttpResponse>> {
        self.seen.lock().unwrap().push(request);
        let response = self.response.clone();
        Box::pin(async move { Ok(response) })
    }
}
fn served(body: Vec<u8>, headers: &[(&str, &str)]) -> Recorded {
    Recorded {
        response: HttpResponse {
            status: 200,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            body,
        },
        seen: Mutex::new(vec![]),
    }
}

/// Download and decrypt, as a caller does in two steps.
async fn plain_media(source: &SnsMediaSource, http: &dyn HttpTransport) -> anyhow::Result<Vec<u8>> {
    download_sns_media_async(source, http).await?.into_plain()
}

#[tokio::test]
async fn whole_file_encryption_is_removed_with_the_selected_key() {
    let plain = hex(PNG);
    let mut encrypted = plain.clone();
    wechat_media::isaac64::Isaac64Keystream::new(77).apply(&mut encrypted);
    let http = served(encrypted, &[("x-Enc", "1")]);
    let image = source(
        SnsMediaKind::Image,
        "http://mmsns.c2c.wechat.com/mmsns/sample/0",
        77,
        1,
        "tok",
    );
    assert_eq!(plain_media(&image, &http).await.unwrap(), plain);
    let sent = http.seen.lock().unwrap().remove(0);
    assert_eq!(
        sent.url.as_str(),
        "https://mmsns.c2c.wechat.com/mmsns/sample/0?idx=1&token=tok"
    );
    assert!(sent
        .headers
        .iter()
        .any(|(k, v)| k == "User-Agent" && v == "MicroMessenger Client"));
    // A plain reply is returned as it is; an encrypted one without a key is refused.
    let http = served(plain.clone(), &[]);
    assert_eq!(plain_media(&image, &http).await.unwrap(), plain);
    let keyless = source(SnsMediaKind::Image, "http://mmsns.qpic.cn/x/0", 0, 0, "");
    let http = served(plain.clone(), &[("x-Enc", "1")]);
    // The download itself succeeds; decrypting it is refused.
    let reply = download_sns_media_async(&keyless, &http).await.unwrap();
    assert!(reply.into_plain().is_err());
}

#[tokio::test]
async fn video_prefix_encryption_and_md5_are_checked() {
    let mut plain = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".to_vec();
    plain.extend((0..4000u32).map(|i| (i % 251) as u8));
    let mut encrypted = plain.clone();
    wechat_media::isaac64::Isaac64Keystream::new(9).apply(&mut encrypted[..1024]);
    let mut video = source(
        SnsMediaKind::Video,
        "http://snsvideo.c2c.wechat.com/v",
        0,
        0,
        "",
    );
    video.enc_key = Some(9);
    video.md5 = Some(hex::encode(crate::crypto::md5(&plain)));
    let http = served(
        encrypted.clone(),
        &[("X-encflag", "1"), ("X-enclen", "1024")],
    );
    assert_eq!(plain_media(&video, &http).await.unwrap(), plain);
    video.md5 = Some("00000000000000000000000000000000".into());
    let http = served(encrypted, &[("X-encflag", "1"), ("X-enclen", "1024")]);
    assert!(plain_media(&video, &http).await.is_err());
}

/// One `SnsObject` as album field 4, for the replies below.
fn album_object() -> Vec<u8> {
    [hex("22"), p::varint(OBJECT.len() as u64 / 2), hex(OBJECT)].concat()
}

#[test]
fn an_empty_album_reply_with_code_zero_ends_the_album() {
    // SnsUserPageResponse {1 BaseResponse {1 Ret 0}, 2 FirstPageMd5 "album-md5",
    // 3 ObjectCount 0}.
    let page = decode_user_page(&hex("0a0208001209616c62756d2d6d64351800")).unwrap();
    assert_eq!((page.code, page.status), (0, UserPageStatus::End));
    assert!(page.objects.is_empty() && page.notice().is_none() && !page.prunes_older());
    assert_eq!(page.first_page_md5, "album-md5");
}

#[test]
fn codes_202_and_2003_keep_their_posts_and_end_the_album() {
    // {1 BaseResponse {1 Ret 202}, 4 the object above, 12 RetTips "end"}.
    let raw = [hex("0a0308ca01"), album_object(), hex("6203656e64")].concat();
    let page = decode_user_page(&raw).unwrap();
    assert_eq!((page.code, page.status), (202, UserPageStatus::End));
    assert_eq!(page.objects[0].id, ID);
    assert_eq!(page.notice(), Some("end"));
    assert!(page.prunes_older());
    // {1 BaseResponse {1 Ret 2003}, 4 the object, 12 RetTips "Only friends can view"}.
    let raw = [
        hex("0a0308d30f"),
        album_object(),
        hex("62154f6e6c7920667269656e64732063616e2076696577"),
    ]
    .concat();
    let page = decode_user_page(&raw).unwrap();
    assert_eq!((page.code, page.status), (2003, UserPageStatus::Limited));
    assert_eq!(page.objects.len(), 1);
    assert_eq!(page.notice(), Some("Only friends can view"));
    assert!(!page.prunes_older());
    // 2002 continues; a code the client does not accept is a rejection.
    let page = decode_user_page(&hex("0a0308d20f")).unwrap();
    assert_eq!(page.status, UserPageStatus::More);
    let error = decode_user_page(&hex("0a020801")).err().unwrap();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        1
    );
}

#[test]
fn a_continuation_reply_names_the_next_max_id() {
    // {1 BaseResponse {1 Ret 0}, 3 ObjectCount 0, 11 ContinueId 1234567}.
    let page = decode_user_page(&hex("0a02080018005887ad4b")).unwrap();
    assert_eq!(page.continue_id, 1_234_567);
    assert!(page.objects.is_empty());
    // On its own an empty code-0 reply ends; merged with later posts it does not.
    assert_eq!(page.status, UserPageStatus::End);
    assert_eq!(UserPageStatus::from_code(0, 3), Some(UserPageStatus::More));
}

#[test]
fn a_post_that_cannot_be_decoded_is_skipped_and_the_rest_are_kept() {
    // SnsTimeLineResponse {1 BaseResponse {1 Ret 0}, 4 the object above,
    // 4 {1 Id 5, 12 CommentUserList {5 Content: a 5-byte length, 1 byte left}},
    // 4 {1 Id 7, 2 "wxid"}}.
    let raw = [
        hex("0a020800"),
        album_object(),
        hex("2207080562032a0541"),
        hex("22080807120477786964"),
    ]
    .concat();
    let page = decode_timeline(&raw).unwrap();
    let ids: Vec<_> = page.objects.iter().map(|o| o.id).collect();
    assert_eq!(ids, [ID, 7]);
    assert_eq!(page.skipped.len(), 1);
    assert_eq!((page.skipped[0].index, page.skipped[0].id), (1, Some(5)));
    // The error names the message path, the field and what was found.
    assert_eq!(
        page.skipped[0].error,
        "SnsTimeLineResponse.ObjectList[1].CommentUserList[0] field 5: length-delimited value \
         of 5 bytes at byte 0 runs past the end (1 left)"
    );
    // The same in an album reply.
    let album = decode_user_page(&raw).unwrap();
    assert_eq!(album.objects.len(), 2);
    assert_eq!(album.skipped[0].id, Some(5));
}

#[test]
fn a_skipped_post_keeps_its_leading_id_when_its_fields_do_not_parse() {
    // SnsTimeLineResponse {1 BaseResponse {1 Ret 0},
    // 4 {1 Id 9, 2 Username: a 5-byte length, 2 bytes left},
    // 4 {2 Username: a 5-byte length, 2 bytes left},
    // 4 {1 Id 7, 2 "wxid"}}.
    let raw = [
        hex("0a020800"),
        hex("2206080912057778"),
        hex("220412057778"),
        hex("22080807120477786964"),
    ]
    .concat();
    let page = decode_timeline(&raw).unwrap();
    let ids: Vec<_> = page.objects.iter().map(|o| o.id).collect();
    assert_eq!(ids, [7]);
    let skipped: Vec<_> = page.skipped.iter().map(|s| (s.index, s.id)).collect();
    // The first post's ID is read from its leading field 1; the second has
    // none to read.
    assert_eq!(skipped, [(0, Some(9)), (1, None)]);
}

#[test]
fn a_packed_list_is_limited_while_it_is_read() {
    // SnsObject {1 Id 5, 43 BlackContactTagIdList packed: 10,001 ones}.
    let raw = [hex("0805da02914e"), vec![1u8; 10_001]].concat();
    assert_eq!(
        SnsObject::decode(&raw).err().unwrap().to_string(),
        "SnsObject.BlackContactTagIdList (field 43): more than 10000 entries"
    );
    let raw = [hex("0805da02904e"), vec![1u8; 10_000]].concat();
    assert_eq!(
        SnsObject::decode(&raw).unwrap().black_contact_tags.len(),
        10_000
    );
}

#[test]
fn a_reply_that_cannot_be_decoded_has_its_own_code() {
    for raw in [hex("ff"), hex("0a0208"), hex("2a03")] {
        assert_eq!(
            decode_timeline(&raw).err().unwrap().to_string(),
            "moments_reply_invalid"
        );
        assert_eq!(
            decode_user_page(&raw).err().unwrap().to_string(),
            "moments_reply_invalid"
        );
        assert_eq!(
            decode_object_detail(&raw, ID).err().unwrap().to_string(),
            "moments_reply_invalid"
        );
    }
    // A post that cannot be decoded makes a single-post reply invalid:
    // {1 BaseResponse {1 Ret 0}, 2 {1 Id 5, then a field-3 tag with no length}}.
    let error = decode_object_detail(&hex("0a020800120308051a"), 5)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "moments_reply_invalid");
    assert_eq!(
        format!("{error:#}"),
        "moments_reply_invalid: SnsObjectDetailResponse.Object field 3: truncated length at byte 2"
    );
}

#[test]
fn string_fields_need_not_be_utf8() {
    // {1 Id 9, 3 Nickname "A" then the invalid byte 0xff}.
    let object = SnsObject::decode(&hex("08091a0241ff")).unwrap();
    assert_eq!(object.nickname, "A\u{FFFD}");
}

#[test]
fn fields_are_read_as_the_official_generated_parsers_read_them() {
    // SnsObject {1 Id 11, 3 Nickname sent as a varint (skipped: wrong wire
    // type), 12 CommentUserList {1 "wxid_c", 3 Source sent as bytes (skipped),
    // 4 Type 2, 15 SnsEmojiInfo {1 "m", 3 Width -5 as a 10-byte varint}},
    // 99 a group holding {1 1} (skipped), 4 CreateTime as a fixed32 (skipped),
    // 4 CreateTime 1700000000}.
    let object = SnsObject::decode(&hex(concat!(
        "080b1807621d0a06777869645f631a017820027a0e0a016d18fbffffffffffffffff01",
        "9b0608019c0625010203042080e2cfaa06"
    )))
    .unwrap();
    assert_eq!((object.id, object.nickname.as_str()), (11, ""));
    assert_eq!(object.create_time, 1_700_000_000);
    let comment = &object.comments[0];
    assert_eq!(
        (comment.username.as_str(), comment.source, comment.kind),
        ("wxid_c", 0, 2)
    );
    assert_eq!(
        (comment.emojis[0].md5.as_str(), comment.emojis[0].width),
        ("m", -5)
    );
    // Structural errors still fail, naming where.
    for (raw, message) in [
        ("0805a8", "SnsObject: truncated field tag at byte 2"),
        ("0805a301", "SnsObject field 20: group without an end"),
        ("08059c06", "SnsObject field 99: end of a group never started at byte 2"),
        ("08050f", "SnsObject field 1: invalid wire type 7 at byte 2"),
        ("1201", "SnsObject field 2: length-delimited value of 1 bytes at byte 0 runs past the end (0 left)"),
        ("1201aa", "SnsObject field 1: missing Id"),
    ] {
        let error = SnsObject::decode(&hex(raw)).err().unwrap();
        assert_eq!(format!("{error:#}"), message, "{raw}");
    }
}

fn test_post_request(content: crate::moments::SnsPostContent) -> crate::moments::SnsPostRequest {
    crate::moments::SnsPostRequest {
        username: "wxid_tester".into(),
        caption: "Look <this> & \"that\"".into(),
        content,
        location: Some(crate::moments::SnsPostLocation {
            city: "Shanghai".into(),
            poi_name: "Park & Garden".into(),
            latitude: 31.23,
            longitude: 121.47,
            ..Default::default()
        }),
        visibility: crate::moments::SnsPostVisibility::Public,
        with_users: vec![],
        client_id: "cid_1".into(),
        create_time: 1_790_000_000,
        content_sub_style: 0,
        content_desc_scene: 0,
        client_check_data: vec![],
    }
}

#[test]
fn build_timeline_xml_links_and_articles() {
    use crate::moments::{
        build_timeline_xml, SnsPostAppInfo, SnsPostContent, SnsPostMediaItem, SnsReaderShare,
    };
    // 1. Link + XML escaping + mmreadershare
    let link_xml = build_timeline_xml(&test_post_request(SnsPostContent::Link {
        title: "Article <1>".into(),
        description: "Summary".into(),
        url: "https://mp.weixin.qq.com/s?__biz=MzA=&mid=1&idx=1&sn=abc".into(),
        media: vec![SnsPostMediaItem {
            media_type: 2,
            thumb_url: "https://example.com/thumb.jpg".into(),
            thumb_type: 1,
            ..Default::default()
        }],
        reader_share: Some(SnsReaderShare {
            digest: "Summary".into(),
            cover: "https://example.com/cover.jpg".into(),
            cover_pic_image_url: "https://example.com/cover.jpg".into(),
            is_pay_subscribe: true,
            ..Default::default()
        }),
        source_username: "gh_example".into(),
        source_nickname: "Example Pub".into(),
        public_brand_contact_type: 1,
        app_info: Some(SnsPostAppInfo {
            id: "wx123".into(),
            app_name: "Reader".into(),
            ..Default::default()
        }),
    }))
    .unwrap();
    assert!(link_xml.contains("<contentStyle>3</contentStyle>"));
    assert!(
        link_xml.contains("<contentDesc>Look &lt;this&gt; &amp; &quot;that&quot;</contentDesc>")
    );
    assert!(link_xml.contains("poiName=\"Park &amp; Garden\""));
    assert!(link_xml.contains("<mmreadershare>"));
    assert!(link_xml.contains("<ispaysubscribe>true</ispaysubscribe>"));
    assert!(roxmltree::Document::parse(&link_xml).is_ok());
}

#[test]
fn build_timeline_xml_channels_and_music() {
    use crate::moments::{
        build_timeline_xml, SnsFinderFeed, SnsFinderLive, SnsFinderLiveMedia, SnsFinderMedia,
        SnsFinderMegaVideo, SnsFinderObjectRef, SnsMusicInfo, SnsMusicShareItem, SnsPostContent,
        SnsTingCategoryItem, SnsTingListenItem,
    };
    // 2. ChannelsVideo (<finderFeed>), ChannelsMegaVideo, ChannelsLive (<finderLive> & <finderLiveInvite>)
    let feed_xml = build_timeline_xml(&test_post_request(SnsPostContent::ChannelsVideo {
        title: "Clip".into(),
        description: String::new(),
        url: String::new(),
        feed: SnsFinderFeed {
            object_id: "obj_1".into(),
            object_nonce_id: "nonce_1".into(),
            nickname: "Creator".into(),
            desc: "Clip desc".into(),
            media: vec![SnsFinderMedia {
                media_type: "4".into(),
                cover_url: "https://example.com/c.jpg".into(),
                ..Default::default()
            }],
            mega_video: Some(SnsFinderObjectRef {
                object_id: "mv_1".into(),
                object_nonce_id: "mvn_1".into(),
            }),
            ..Default::default()
        },
    }))
    .unwrap();
    assert!(feed_xml.contains("<contentStyle>28</contentStyle>"));
    assert!(feed_xml.contains("<finderFeed>"));
    assert!(roxmltree::Document::parse(&feed_xml).is_ok());

    let mega_xml = build_timeline_xml(&test_post_request(SnsPostContent::ChannelsMegaVideo {
        title: "Long".into(),
        description: String::new(),
        url: String::new(),
        mega_video: SnsFinderMegaVideo {
            object_id: "mega_1".into(),
            object_nonce_id: "megan_1".into(),
            ..Default::default()
        },
    }))
    .unwrap();
    assert!(mega_xml.contains("<contentStyle>36</contentStyle>"));
    assert!(mega_xml.contains("<finderMegaVideo>"));

    let live_xml = build_timeline_xml(&test_post_request(SnsPostContent::ChannelsLive {
        title: "Live".into(),
        description: String::new(),
        url: String::new(),
        live: SnsFinderLive {
            as_invite: true,
            finder_live_id: "live_1".into(),
            finder_object_id: "obj_l".into(),
            finder_nonce_id: "nonce_l".into(),
            finder_username: "finder_u".into(),
            media: Some(SnsFinderLiveMedia {
                cover_url: "https://example.com/live.jpg".into(),
                width: 720,
                height: 1280,
            }),
            ..Default::default()
        },
    }))
    .unwrap();
    assert!(live_xml.contains("<contentStyle>34</contentStyle>"));
    assert!(live_xml.contains("<finderLiveInvite>"));
    assert!(roxmltree::Document::parse(&live_xml).is_ok());

    // 3. Music (<musicInfo>), MusicShare (<musicShareItem>), TingListen, TingCategory
    let music_xml = build_timeline_xml(&test_post_request(SnsPostContent::Music {
        title: "Song".into(),
        description: "Singer".into(),
        url: "https://example.com/song".into(),
        music_info: SnsMusicInfo {
            title: "Song".into(),
            singer: "Singer".into(),
            web_url: "https://example.com/song".into(),
            data_url: "https://example.com/song.mp3".into(),
            ..Default::default()
        },
        media: vec![],
        app_info: None,
    }))
    .unwrap();
    assert!(music_xml.contains("<contentStyle>4</contentStyle>"));
    assert!(music_xml.contains("<musicInfo>"));

    let mshare_xml = build_timeline_xml(&test_post_request(SnsPostContent::MusicShare {
        title: "Song 2".into(),
        description: "Artist".into(),
        url: "https://example.com/song2".into(),
        share: SnsMusicShareItem {
            mid: "mid_1".into(),
            mv_singer_name: "Artist".into(),
            music_duration: 210,
            ..Default::default()
        },
        media: vec![],
        app_info: None,
    }))
    .unwrap();
    assert!(mshare_xml.contains("<contentStyle>42</contentStyle>"));
    assert!(mshare_xml.contains("<musicShareItem>"));

    let ting_l = build_timeline_xml(&test_post_request(SnsPostContent::TingListen {
        title: "Podcast".into(),
        description: String::new(),
        url: String::new(),
        listen: SnsTingListenItem {
            item_type: 1,
            listen_id: "listen_1".into(),
            listen_item: "b64".into(),
        },
        media: vec![],
        app_info: None,
    }))
    .unwrap();
    assert!(ting_l.contains("<contentStyle>47</contentStyle>"));
    assert!(ting_l.contains("<tingListenItem>"));

    let ting_c = build_timeline_xml(&test_post_request(SnsPostContent::TingCategory {
        title: "Playlist".into(),
        description: String::new(),
        url: String::new(),
        category: SnsTingCategoryItem {
            item_type: 2,
            category_id: "cat_1".into(),
            category_item: "b64".into(),
        },
        media: vec![],
        app_info: None,
    }))
    .unwrap();
    assert!(ting_c.contains("<contentStyle>48</contentStyle>"));
    assert!(ting_c.contains("<tingCategoryItem>"));
}

#[test]
fn build_timeline_xml_other_styles_and_validation() {
    use crate::moments::{
        build_timeline_xml, SnsChatbotHistory, SnsLiteAppInfo, SnsNoteInfo, SnsPostContent,
        SnsPostVisibility, SnsWeappInfo,
    };
    // 4. Note, MiniProgram, LiteApp, ChatbotHistory, VideoLink
    for (content, style, needle) in [
        (
            SnsPostContent::VideoLink {
                title: "Vid".into(),
                description: String::new(),
                url: "https://example.com/v".into(),
                media: vec![],
                app_info: None,
            },
            5,
            "<contentStyle>5</contentStyle>",
        ),
        (
            SnsPostContent::Note {
                title: "Note".into(),
                description: String::new(),
                url: String::new(),
                note: SnsNoteInfo {
                    note_author: "wxid_tester".into(),
                    data_list_count: 1,
                    raw_data_items_xml: "<dataitem><datatitle>Hi</datatitle></dataitem>".into(),
                    ..Default::default()
                },
            },
            26,
            "<noteinfo>",
        ),
        (
            SnsPostContent::MiniProgram {
                title: "App".into(),
                description: String::new(),
                url: String::new(),
                weapp: SnsWeappInfo {
                    app_username: "gh_app@app".into(),
                    page_path: "pages/index".into(),
                    ..Default::default()
                },
                media: vec![],
                app_info: None,
            },
            30,
            "<weappInfo>",
        ),
        (
            SnsPostContent::LiteApp {
                title: "Lite".into(),
                description: String::new(),
                url: String::new(),
                lite_app: SnsLiteAppInfo {
                    app_id: "wx_lite".into(),
                    path: "index".into(),
                    query: "a=1".into(),
                    ..Default::default()
                },
                media: vec![],
                app_info: None,
            },
            41,
            "<liteApp>",
        ),
        (
            SnsPostContent::ChatbotHistory {
                title: "Chat".into(),
                description: String::new(),
                history: SnsChatbotHistory {
                    file_id: "file_1".into(),
                    summary: "Summary".into(),
                    ..Default::default()
                },
            },
            60,
            "<chatbothistory>",
        ),
    ] {
        assert_eq!(content.content_style(), style);
        let xml = build_timeline_xml(&test_post_request(content)).unwrap();
        assert!(xml.contains(needle), "{xml}");
        assert!(roxmltree::Document::parse(&xml).is_ok(), "{xml}");
    }

    // Validation rejections
    let mut bad_priv = test_post_request(SnsPostContent::Link {
        title: "T".into(),
        description: String::new(),
        url: "https://example.com".into(),
        media: vec![],
        reader_share: None,
        source_username: String::new(),
        source_nickname: String::new(),
        public_brand_contact_type: 0,
        app_info: None,
    });
    bad_priv.visibility = SnsPostVisibility::Private;
    bad_priv.with_users = vec!["wxid_friend".into()];
    assert!(build_timeline_xml(&bad_priv).is_err());

    let bad_url = test_post_request(SnsPostContent::Link {
        title: "T".into(),
        description: String::new(),
        url: "javascript:alert(1)".into(),
        media: vec![],
        reader_share: None,
        source_username: String::new(),
        source_nickname: String::new(),
        public_brand_contact_type: 0,
        app_info: None,
    });
    assert!(build_timeline_xml(&bad_url).is_err());
}

#[test]
fn post_request_and_response_wire_fields() {
    use crate::moments::{
        decode_post_response, post_request, SnsPostContent, SnsPostRequest, SnsPostVisibility,
    };
    use crate::protobuf as p;

    let state = state();
    let req = SnsPostRequest {
        username: "wxid_me".into(),
        caption: "Hello".into(),
        content: SnsPostContent::Link {
            title: "Example".into(),
            description: String::new(),
            url: "https://example.com".into(),
            media: vec![],
            reader_share: None,
            source_username: String::new(),
            source_nickname: String::new(),
            public_brand_contact_type: 0,
            app_info: None,
        },
        location: None,
        visibility: SnsPostVisibility::Include {
            users: vec!["wxid_a".into()],
            tag_ids: vec![7],
        },
        with_users: vec!["wxid_b".into()],
        client_id: "cid_wire".into(),
        create_time: 1_790_000_000,
        content_sub_style: 0,
        content_desc_scene: 0,
        client_check_data: vec![1, 2, 3],
    };
    let wire = post_request(&state, &req).unwrap();
    let fields = p::decode(&wire).unwrap();
    let nums: Vec<u32> = fields.iter().map(|f| f.number).collect();
    for expected in [1, 2, 3, 4, 5, 6, 7, 11, 16, 17, 28, 38, 39] {
        assert!(
            nums.contains(&expected),
            "missing field {expected}: {nums:?}"
        );
    }
    let cid = p::data(&fields, 7).unwrap();
    assert_eq!(cid, b"cid_wire");

    // SnsPostResponse: BaseResponse{Ret: 0} + SnsObject{Id: 99, Username: "wxid_me"}
    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let obj = p::message(&[p::uint(1, 99), p::bytes(2, b"wxid_me")]).unwrap();
    let resp = p::message(&[p::bytes(1, &base_ok), p::bytes(2, &obj)]).unwrap();
    let decoded = decode_post_response(&resp).unwrap();
    assert_eq!(decoded.id, 99);
    assert_eq!(decoded.username, "wxid_me");

    // Non-zero BaseResponse rejected
    let base_err = p::message(&[p::int32(1, -13)]).unwrap();
    let err_resp = p::message(&[p::bytes(1, &base_err)]).unwrap();
    assert!(decode_post_response(&err_resp).is_err());
}
