//! Moments sync, notice, like, comment and post-operation codecs.
//!
//! Every expected byte string below was written out by hand, field by field,
//! from the field tables of the official Linux 4.1.13.26 client
//! (`SnsSyncRequest`/`SnsSyncResponse`, `CmdList`/`CmdItem`, `SyncKey`,
//! `SnsActionGroup`, `SnsAction`, `SnsCommentRequest`/`SnsCommentResponse`,
//! `SnsObjectOpRequest`/`SnsObjectOp`/`SnsObjectOpDeleteComment`), with
//! synthetic values. None was produced by this crate's encoder.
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

fn hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect()
}

/// 2^63 + 5: a post ID above 2^63.
const ID: u64 = 9_223_372_036_854_775_813;

/// `micromsg.SyncKey`: 1 KeyCount 2, then KeyVal {1 Key 1, 2 Val 100} and
/// KeyVal {1 Key 201, 2 Val 5}.
const KEY: &str = "0802120408011064120508c9011005";

/// The request's fields after its base request (field 1).
fn after_base(request: &[u8]) -> Vec<u8> {
    let fields = p::decode(request).unwrap();
    assert_eq!(fields[0].number, 1, "the base request comes first");
    let base = p::bytes(1, p::data(&fields, 1).unwrap());
    request[base.len()..].to_vec()
}

#[test]
fn a_sync_request_sends_the_selector_and_the_shared_key() {
    // 2 Selector 0x100, 3 KeyBuf {1 iLen 15, 2 the key}.
    let request = sync_request(&state(), &hex(KEY)).unwrap();
    assert_eq!(
        after_base(&request),
        hex(concat!(
            "108002",
            "1a13080f120f0802120408011064120508c9011005"
        ))
    );
    // An empty key goes out as one zero byte: 3 KeyBuf {1 iLen 1, 2 "\0"}.
    let request = sync_request(&state(), &[]).unwrap();
    assert_eq!(after_base(&request), hex("1080021a050801120100"));
}

/// A post (`SnsObject`): 1 Id, 2 Username "wxid_friend", 4 CreateTime
/// 1700000000, 5 ObjectDesc {1 iLen 65, 2 a `<TimelineObject>`}.
const OBJECT: &str = concat!(
    "0885808080808080808001",
    "120b777869645f667269656e64",
    "2080e2cfaa06",
    "2a45084112413c54696d656c696e654f626a6563743e3c757365726e616d653e777869645f667269656e64",
    "3c2f757365726e616d653e3c2f54696d656c696e654f626a6563743e",
);

/// A reply notice (`SnsActionGroup`).
const REPLY_GROUP: &str = concat!(
    "0885808080808080808001",                   // 1 Id
    "1a48",                                     // 3 CurrentAction (72 bytes):
    "0a0b777869645f667269656e64",               //   1 FromUsername "wxid_friend"
    "120e73796e7468657469635f73656c66",         //   2 ToUsername "synthetic_self"
    "1a06467269656e64",                         //   3 FromNickname "Friend"
    "220453656c66",                             //   4 ToNickname "Self"
    "2802",                                     //   5 Type 2
    "3000",                                     //   6 Source 0
    "38ace4cfaa06",                             //   7 CreateTime 1700000300
    "42046e696365",                             //   8 Content "nice"
    "4807",                                     //   9 ReplyCommentId 7
    "500c",                                     //   10 CommentId 12
    "5801",                                     //   11 IsNotRichText 1
    "78808008",                                 //   15 CommentFlag 0x20000
    "b80100",                                   //   23 0
    "221a",                                     // 4 ReferAction (26 bytes):
    "0a0e73796e7468657469635f73656c66",         //   1 FromUsername "synthetic_self"
    "1a0453656c66",                             //   3 FromNickname "Self"
    "2802",                                     //   5 Type 2
    "3000",                                     //   6 Source 0
    "2a1273796e7468657469632d636c69656e742d31", // 5 ClientId "synthetic-client-1"
    "3080e2cfaa06",                             // 6 ObjectCreateTime 1700000000
);

#[test]
fn a_sync_reply_keeps_every_command_its_flag_and_key() {
    let reply = concat!(
        "0a020800",           // 1 BaseResponse {1 Ret 0}
        "129702",             // 2 CmdList (279 bytes):
        "0803",               //   1 Count 3
        "126d082d1269086512", //   2 CmdItem {1 CmdId 45, 2 CmdBuf {1 iLen 101, 2 …
    );
    let mut raw = hex(reply);
    raw.extend(hex("65"));
    raw.extend(hex(OBJECT));
    // 2 CmdItem {1 CmdId 46, 2 CmdBuf {1 iLen 139, 2 the group}}
    raw.extend(hex("129601082e129101088b01128b01"));
    raw.extend(hex(REPLY_GROUP));
    // 2 CmdItem {1 CmdId 999, 2 CmdBuf {1 iLen 2, 2 "zz"}}
    raw.extend(hex("120b08e7071206080212027a7a"));
    // 3 ContinueFlag 1, 4 KeyBuf {1 iLen 15, 2 the key}
    raw.extend(hex("1801"));
    raw.extend(hex("2213080f120f"));
    raw.extend(hex(KEY));
    let reply = decode_sync(&raw).unwrap();
    let ids: Vec<_> = reply.commands.iter().map(|c| c.id).collect();
    assert_eq!(ids, [SYNC_CMD_OBJECT, SYNC_CMD_ACTION_GROUP, 999]);
    assert_eq!(reply.commands[0].payload, hex(OBJECT));
    assert_eq!(reply.commands[1].payload, hex(REPLY_GROUP));
    assert_eq!(reply.commands[2].payload, b"zz");
    assert_eq!((reply.continue_flag, reply.key), (1, hex(KEY)));
    let object = SnsObject::decode(&reply.commands[0].payload).unwrap();
    assert_eq!((object.id, object.create_time), (ID, 1_700_000_000));
}

#[test]
fn a_reply_notice_decodes_both_actions_and_keeps_their_bytes() {
    let raw = hex(REPLY_GROUP);
    let group = SnsActionGroup::decode(&raw).unwrap();
    assert_eq!(group.id, ID);
    assert_eq!(group.client_id, "synthetic-client-1");
    assert_eq!(group.object_create_time, 1_700_000_000);
    let action = &group.current;
    assert_eq!(action.action_kind(), Some(SnsActionKind::Comment));
    assert_eq!(
        (
            action.from_username.as_str(),
            action.to_username.as_str(),
            action.from_nickname.as_str(),
            action.to_nickname.as_str()
        ),
        ("wxid_friend", "synthetic_self", "Friend", "Self")
    );
    assert_eq!(
        (action.create_time, action.content.as_str()),
        (1_700_000_300, "nice")
    );
    assert_eq!((action.reply_comment_id, action.comment_id), (7, 12));
    assert_eq!((action.is_not_rich_text, action.comment_flag), (1, 0x20000));
    // The raw action bytes are kept for the official notice table.
    assert_eq!(group.current_raw, raw[13..13 + 72]);
    let refer = group.refer.as_ref().unwrap();
    assert_eq!(
        (refer.from_username.as_str(), refer.kind),
        ("synthetic_self", 2)
    );
    assert_eq!(group.refer_raw, raw[13 + 72 + 2..13 + 72 + 2 + 26]);
}

#[test]
fn notices_of_each_kind_decode() {
    // Each: 1 Id, 3 CurrentAction {1 FromUsername "wxid_friend", 5 Type,
    // 7 CreateTime 1700000400 [, 10 CommentId 12, 13 CommentId2 0]},
    // 5 ClientId "c-<type>", 6 ObjectCreateTime 1700000000.
    for (kind, raw) in [
        (
            SnsActionKind::Like,
            "08858080808080808080011a150a0b777869645f667269656e6428013890e5cfaa062a03632d313080e2cfaa06",
        ),
        (
            SnsActionKind::Mention,
            "08858080808080808080011a150a0b777869645f667269656e6428043890e5cfaa062a03632d343080e2cfaa06",
        ),
        (
            SnsActionKind::DeleteComment,
            "08858080808080808080011a190a0b777869645f667269656e6428093890e5cfaa06500c68002a03632d393080e2cfaa06",
        ),
        (
            SnsActionKind::DeletePost,
            "08858080808080808080011a150a0b777869645f667269656e64280b3890e5cfaa062a04632d31313080e2cfaa06",
        ),
    ] {
        let group = SnsActionGroup::decode(&hex(raw)).unwrap();
        assert_eq!(group.current.action_kind(), Some(kind));
        assert_eq!(group.client_id, format!("c-{}", kind.wire()));
        assert_eq!(group.current.create_time, 1_700_000_400);
        assert!(group.refer.is_none() && group.refer_raw.is_empty());
    }
    for (wire, advertising) in [(7, true), (8, true), (10, true), (2, false)] {
        assert_eq!(
            SnsActionKind::from_wire(wire).map(SnsActionKind::is_advertising),
            Some(advertising)
        );
    }
    assert_eq!(SnsActionKind::from_wire(3), None);
    // A notice without a post ID is refused.
    assert!(SnsActionGroup::decode(&hex("2a0161")).is_err());
}

#[test]
fn a_sync_reply_that_is_refused_or_unreadable_has_a_code() {
    // 1 BaseResponse {1 Ret -1}: a service rejection.
    let error = decode_sync(&hex("0a0b08ffffffffffffffffff01"))
        .err()
        .unwrap();
    let rejected = error.downcast_ref::<crate::ServiceRejected>().unwrap();
    assert_eq!(rejected.code, -1);
    // 4 KeyBuf holding bytes that are not a SyncKey.
    let error = decode_sync(&hex("0a02080022050803120161")).err().unwrap();
    assert_eq!(error.to_string(), "moments_reply_invalid");
    // No BaseResponse.
    let error = decode_sync(&hex("1801")).err().unwrap();
    assert_eq!(error.to_string(), "moments_reply_invalid");
    // An empty accepted reply: no commands, no key.
    let empty = decode_sync(&hex("0a020800")).unwrap();
    assert!(empty.commands.is_empty() && empty.key.is_empty());
}

fn comment(
    kind: CommentKind,
    content: &str,
    reply: Option<ReplyTarget>,
    time: u32,
) -> CommentRequest {
    let reply_id = reply.as_ref().map(|r| r.comment_id);
    let sequence = if reply.is_some() { 3 } else { 0 };
    CommentRequest {
        id: ID,
        author: "wxid_author".into(),
        own_nickname: "Self".into(),
        kind,
        create_time: time,
        content: content.into(),
        reply,
        client_id: comment_client_id(ID, time, sequence, reply_id),
    }
}

#[test]
fn a_like_request_sets_the_linux_fields() {
    let request = comment_request(
        &state(),
        &comment(CommentKind::Like, "", None, 1_700_000_500),
    )
    .unwrap();
    let group = concat!(
        "0885808080808080808001",           // 1 Id
        "1a3f",                             // 3 CurrentAction (63 bytes):
        "0a0e73796e7468657469635f73656c66", //   1 FromUsername "synthetic_self"
        "120b777869645f617574686f72",       //   2 ToUsername "wxid_author" (the post's author)
        "1a0453656c66",                     //   3 FromNickname "Self"
        "220b777869645f617574686f72",       //   4 ToNickname: the author's WeChat ID again
        "2801",                             //   5 Type 1
        "3000",                             //   6 Source 0
        "38f4e5cfaa06",                     //   7 CreateTime 1700000500
        "4200",                             //   8 Content "", present
        "b80100",                           //   23 content type 0
    );
    let client = "sns_comment:9223372036854775813_1700000500_0";
    let mut expected = p::bytes(2, &hex(group));
    expected.extend(p::bytes(3, client.as_bytes()));
    assert_eq!(after_base(&request), expected);
}

#[test]
fn a_reply_request_addresses_the_author_and_carries_the_target() {
    let target = ReplyTarget {
        comment_id: 7,
        comment_id2: 0,
        username: "wxid_friend".into(),
        nickname: "Friend".into(),
        kind: 2,
        source: 0,
        create_time: 1_700_000_200,
    };
    let request = comment(CommentKind::Comment, "thanks", Some(target), 1_700_000_600);
    assert_eq!(
        request.client_id,
        "sns_comment:9223372036854775813_1700000600_37"
    );
    let raw = comment_request(&state(), &request).unwrap();
    let group = concat!(
        "0885808080808080808001",           // 1 Id
        "1a49",                             // 3 CurrentAction (73 bytes):
        "0a0e73796e7468657469635f73656c66", //   1 FromUsername
        "120b777869645f617574686f72",       //   2 ToUsername: the post's author, not the commenter
        "1a0453656c66",                     //   3 FromNickname
        "220b777869645f617574686f72",       //   4 ToNickname: the author's WeChat ID
        "2802",                             //   5 Type 2
        "3000",                             //   6 Source 0
        "38c8e3cfaa06", //   7 CreateTime 1700000200: the target's, as the official builder writes it
        "4206746861 6e6b73", //   8 Content "thanks"
        "4807",         //   9 ReplyCommentId 7
        "6000",         //   12 ReplyCommentId2 0
        "b80100",       //   23 content type 0
        "2219",         // 4 ReferAction (25 bytes):
        "0a0b777869645f667269656e64", //   1 FromUsername "wxid_friend"
        "1a06467269656e64", //   3 FromNickname "Friend"
        "2802",         //   5 Type 2
        "3000",         //   6 Source 0
    )
    .replace(' ', "");
    let mut expected = p::bytes(2, &hex(&group));
    expected.extend(p::bytes(3, request.client_id.as_bytes()));
    assert_eq!(after_base(&raw), expected);
    // A like never replies, and a comment needs text; both are checked
    // without building the request too.
    let mut bad = request.clone();
    bad.kind = CommentKind::Like;
    assert!(comment_request(&state(), &bad).is_err());
    assert!(check_comment_request("synthetic_self", &bad).is_err());
    bad = request.clone();
    bad.content.clear();
    assert!(comment_request(&state(), &bad).is_err());
    assert!(check_comment_request("synthetic_self", &bad).is_err());
    bad = request.clone();
    bad.author = "bad id".into();
    assert!(check_comment_request("synthetic_self", &bad).is_err());
    assert!(check_comment_request("synthetic_self", &request).is_ok());
}

#[test]
fn a_comment_reply_returns_the_post_and_a_refusal_is_a_rejection() {
    // 1 BaseResponse {1 Ret 0}, 2 SnsObject {1 Id, 3 Nickname "Author",
    // 4 CreateTime, 5 ObjectDesc, 12 CommentUserList {1 "synthetic_self",
    // 2 "Self", 4 Type 2, 5 "thanks", 6 CreateTime 1700000600, 7 CommentId 42,
    // 8 ReplyCommentId 7, 9 ReplyUsername "wxid_friend"}}.
    let object = concat!(
        "12990108858080808080808080011a06417574686f722080e2cfaa06",
        "2a45084112413c54696d656c696e654f626a6563743e3c757365726e616d653e777869645f617574686f72",
        "3c2f757365726e616d653e3c2f54696d656c696e654f626a6563743e",
        "62370a0e73796e7468657469635f73656c66120453656c6620022a067468616e6b7330d8e6cfaa06382a40074a0b",
        "777869645f667269656e64",
    );
    let accepted = hex(&format!("0a020800{object}"));
    let post = decode_comment(&accepted, ID).unwrap().unwrap();
    assert_eq!(post.comments.len(), 1);
    assert_eq!(
        (
            post.comments[0].comment_id,
            post.comments[0].reply_comment_id
        ),
        (42, 7)
    );
    // Accepted, so a post with another ID or one that does not decode is
    // read again by the caller rather than failing the request.
    assert!(decode_comment(&accepted, ID + 1).unwrap().is_none());
    assert!(decode_comment(&hex("0a02080012020801"), ID)
        .unwrap()
        .is_none());
    // No readable BaseResponse: the outcome is unknown.
    assert_eq!(
        decode_comment(&hex("1801"), ID).err().unwrap().to_string(),
        "moments_reply_invalid"
    );
    assert!(decode_comment(&hex("0a020800"), ID).unwrap().is_none());
    // 1 BaseResponse {1 Ret -1}
    let refused = hex(&format!("0a0b08ffffffffffffffffff01{object}"));
    let error = decode_comment(&refused, ID).err().unwrap();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        -1
    );
}

#[test]
fn object_operations_set_the_linux_fields() {
    // 2 OpCount 1, 3 SnsObjectOp {1 Id, 2 OpType 5}: no Ext.
    let unlike = object_op_request(&state(), ID, ObjectOp::Unlike).unwrap();
    assert_eq!(
        after_base(&unlike),
        hex("10011a0d08858080808080808080011005")
    );
    // 3 SnsObjectOp {1 Id, 2 OpType 4, 3 Ext {1 iLen 2, 2 SnsObjectOpDeleteComment {1 CommentId 41}}}
    let delete =
        object_op_request(&state(), ID, ObjectOp::DeleteComment { comment_id: 41 }).unwrap();
    assert_eq!(
        after_base(&delete),
        hex("10011a15088580808080808080800110041a06080212020829")
    );
    // A negative 32-bit comment ID is sign-extended as an int32.
    let negative =
        object_op_request(&state(), ID, ObjectOp::DeleteComment { comment_id: -2 }).unwrap();
    assert_eq!(
        after_base(&negative),
        hex("10011a1e088580808080808080800110041a0f080b120b08feffffffffffffffff01")
    );
    assert!(decode_object_op(&hex("0a020800")).is_ok());
    // 1 BaseResponse {1 Ret -4}
    let error = decode_object_op(&hex("0a0b08fcffffffffffffffff01")).unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        -4
    );
    assert_eq!(
        decode_object_op(&hex("1801")).unwrap_err().to_string(),
        "moments_reply_invalid"
    );
}

#[test]
fn heartbeats_and_newsync_replies_say_which_sync_they_ask_for() {
    let beat = |selector| crate::wire::Heartbeat {
        next_interval: 30,
        selector,
    };
    assert!(beat(0x100).requests_moments_sync() && !beat(0x100).requests_message_sync());
    assert!(beat(0x102).requests_moments_sync() && beat(0x102).requests_message_sync());
    assert!(!beat(6).requests_moments_sync() && beat(6).requests_message_sync());
    let batch = |flags| crate::wire::SyncBatch {
        code: 0,
        flags,
        cursor: vec![],
        commands: vec![],
        continuation: false,
    };
    assert!(batch(0x101).requests_moments_sync() && !batch(1).requests_moments_sync());
}
