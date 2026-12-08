use super::*;
use crate::{AuthSnapshot, DeviceProfile};

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "wxid_synthetic".into(),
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

const TRANSFER_ID: &str = "1000050001201812070000000000000001";

fn direct() -> TransferRef {
    TransferRef {
        transfer_id: TRANSFER_ID.into(),
        invalid_time: 1_800_086_400,
        chat: "wxid_peer".into(),
        attach: None,
    }
}

/// The `ReqText` of a request, checking the outer fields on the way.
fn form(request: &[u8], command: u64) -> String {
    let fields = p::decode(request).unwrap();
    assert_eq!(p::scalar(&fields, 2).unwrap(), command);
    assert_eq!(p::scalar(&fields, 3).unwrap(), 1);
    String::from_utf8(p::unbuffer(p::data(&fields, 4).unwrap()).unwrap()).unwrap()
}

// The signatures below were computed outside this crate: the MD5 with Python's
// hashlib and the triple DES with `openssl enc -des-ede -nopad` under the same
// key. The form's shape (the peer in `group_username`, `_` as `%5F`) matches a
// capture of the official Linux client's query; the values are synthetic.
#[test]
fn a_query_is_signed_as_the_official_clients_sign_it() {
    assert_eq!(
        form(&query_request(&state(), &direct()).unwrap(), 84),
        format!(
            "group_username=wxid%5Fpeer&invalid_time=1800086400&trans_id={TRANSFER_ID}\
             &WCPaySign=3AC060C9AFEC3C0BA6B6CF94940E2F7D28185AC080C9D6CA0D7B25CA73E5BAA9"
        )
    );
}

#[test]
fn an_accept_names_this_account_and_is_signed() {
    let request = action_request(&state(), &direct(), TransferAction::Accept).unwrap();
    assert_eq!(
        form(&request, 85),
        format!(
            "group_username=wxid%5Fpeer&invalid_time=1800086400&op=confirm\
             &trans_id={TRANSFER_ID}&username=wxid%5Fsynthetic\
             &WCPaySign=AF21C91EAE043890A7B663211A2F5BFE002914442CBA796FFB283CBAD72FE18E"
        )
    );
}

#[test]
fn a_group_transfer_names_the_group_and_a_refuse_leaves_out_the_attachment() {
    let transfer = TransferRef {
        chat: "123@chatroom".into(),
        attach: Some("a b".into()),
        ..direct()
    };
    let query = form(&query_request(&state(), &transfer).unwrap(), 84);
    assert!(query.starts_with(&format!(
        "group_username=123%40chatroom&invalid_time=1800086400&trans_id={TRANSFER_ID}\
         &transfer_attach=a%20b&WCPaySign="
    )));
    let accept = form(
        &action_request(&state(), &transfer, TransferAction::Accept).unwrap(),
        85,
    );
    assert!(accept.contains("&op=confirm&") && accept.contains("&transfer_attach=a%20b&"));
    assert!(accept.starts_with("group_username=123%40chatroom&"));
    let refuse = form(
        &action_request(&state(), &transfer, TransferAction::Refuse).unwrap(),
        85,
    );
    assert!(refuse.contains("&op=refuse&") && !refuse.contains("transfer_attach"));
    assert!(refuse.starts_with("group_username=123%40chatroom&"));
}

#[test]
fn values_are_encoded_and_empty_ones_left_out() {
    assert_eq!(encode("wxid_a-b.c~d"), "wxid%5Fa%2Db%2Ec%7Ed");
    assert_eq!(encode("a/b&c=d 中"), "a%2Fb%26c%3Dd%20%E4%B8%AD");
    let transfer = TransferRef {
        invalid_time: 0,
        attach: Some(String::new()),
        ..direct()
    };
    let query = form(&query_request(&state(), &transfer).unwrap(), 84);
    assert!(query.starts_with(&format!(
        "group_username=wxid%5Fpeer&trans_id={TRANSFER_ID}&WCPaySign="
    )));
}

#[test]
fn a_bad_transfer_is_refused() {
    for transfer in [
        TransferRef {
            transfer_id: String::new(),
            ..direct()
        },
        TransferRef {
            transfer_id: "1 2".into(),
            ..direct()
        },
        TransferRef {
            chat: String::new(),
            ..direct()
        },
        TransferRef {
            attach: Some("a\nb".into()),
            ..direct()
        },
    ] {
        assert!(query_request(&state(), &transfer).is_err());
        assert!(action_request(&state(), &transfer, TransferAction::Accept).is_err());
    }
}

/// A `TenPayResponse` written out byte by byte from the field layout the
/// static analysis of Linux 4.1.13.26 gives: 1 BaseResponse (ret), 2 RetText
/// as an SKBuiltinBuffer (length, bytes), 7 ErrorMsg.
fn reply(ret: &[u8], text: &[u8], error: &[u8]) -> Vec<u8> {
    // A length as a protobuf varint, written out here rather than with the
    // crate's encoder.
    fn length(n: usize) -> Vec<u8> {
        let mut n = n as u64;
        let mut out = Vec::new();
        while n >= 0x80 {
            out.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out
    }
    let mut out = vec![0x0a, ret.len() as u8 + 1, 0x08];
    out.extend_from_slice(ret);
    if !text.is_empty() {
        let mut buffer = vec![0x08];
        buffer.extend(length(text.len()));
        buffer.push(0x12);
        buffer.extend(length(text.len()));
        buffer.extend_from_slice(text);
        out.push(0x12);
        out.extend(length(buffer.len()));
        out.extend_from_slice(&buffer);
    }
    if !error.is_empty() {
        out.push(0x3a);
        out.extend(length(error.len()));
        out.extend_from_slice(error);
    }
    out
}

#[test]
fn a_query_reply_gives_the_status() {
    let raw = reply(
        &[0],
        // The keys and value types of a captured official reply, with
        // synthetic values: `fee_type` is a string, and keys this module
        // doesn't read are ignored.
        concat!(
            r#"{"trans_status":2001,"retcode":"0","retmsg":"ok","fee":1,"fee_type":"CNY","#,
            r#""pay_time":1800000100,"modify_time":1800000123,"refund_bank_type":"BANK","#,
            r#""payer_name":"wxid_payer","receiver_name":"wxid_peer","delay_confirm_flag":0,"#,
            r#""is_payer":false,"desc_item_list":[],"upright_corner_list":[],"customer_info_list":[]}"#
        )
        .as_bytes(),
        b"",
    );
    let query = decode_query_response(&raw).unwrap();
    assert!(query.succeeded());
    assert_eq!(query.state, TransferState::Accepted);
    assert_eq!(query.state.pay_sub_type(), 3);
    assert_eq!(
        (query.status_code, query.modified_at, query.fee),
        (2001, 1_800_000_123, 1)
    );
    assert_eq!(query.fee_type, "CNY");
    let expired = decode_query_response(&reply(&[0], br#"{"trans_status":2003}"#, b"")).unwrap();
    assert_eq!(
        (expired.state, expired.result.retcode.as_str()),
        (TransferState::Expired, "0")
    );
}

#[test]
fn an_action_reply_says_whether_it_succeeded() {
    let done = decode_action_response(&reply(&[0], br#"{"retcode":0}"#, b"")).unwrap();
    assert!(done.result.succeeded());
    let refused = decode_action_response(&reply(
        &[0],
        br#"{"retcode":"268447844","retmsg":"x"}"#,
        "请在手机上操作".as_bytes(),
    ))
    .unwrap();
    assert!(!refused.result.succeeded());
    assert_eq!(refused.result.retcode, "268447844");
    assert_eq!(refused.result.error_message, "请在手机上操作");
    // ret = -1 as a ten-byte varint.
    let rejected = decode_action_response(&reply(
        &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
        b"",
        b"",
    ))
    .unwrap();
    assert_eq!(rejected.result.service_code, -1);
    assert!(!rejected.result.succeeded());
}

#[test]
fn an_unreadable_reply_is_never_a_success() {
    assert!(decode_action_response(&reply(&[0], b"", b"")).is_err());
    assert!(decode_action_response(&reply(&[0], b"{not json", b"")).is_err());
    let mut wrong_length = reply(&[0], br#"{"retcode":"0"}"#, b"");
    wrong_length[7] += 1;
    assert!(decode_action_response(&wrong_length).is_err());
    assert!(decode_query_response(&[0x0a]).is_err());
}
