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

const NATIVE_URL: &str = "wxpay://c2cbizmessagehandler/hongbao/receivehongbao?msgtype=1&channelid=1&sendid=10000395012026120700000001&sendusername=wxid_peer&ver=6&sign=abc";

fn direct() -> RedPacketRef {
    RedPacketRef {
        send_id: "10000395012026120700000001".into(),
        channel_id: "1".into(),
        native_url: NATIVE_URL.into(),
        chat: "wxid_peer".into(),
    }
}

fn group() -> RedPacketRef {
    RedPacketRef {
        chat: "123456@chatroom".into(),
        ..direct()
    }
}

fn form(request: &[u8], command: u64) -> String {
    let fields = p::decode(request).unwrap();
    assert_eq!(p::scalar(&fields, 2).unwrap(), command);
    assert_eq!(p::scalar(&fields, 3).unwrap(), 1);
    String::from_utf8(p::unbuffer(p::data(&fields, 4).unwrap()).unwrap()).unwrap()
}

/// A `HongBaoResp` written out byte by byte from the Linux 4.1.13.26 outer
/// protobuf layout (field 1 `BaseResponse` with `Ret`, field 2 `SKBuiltinBuffer_t RetText`).
fn reply(ret: &[u8], text: &[u8]) -> Vec<u8> {
    fn varint(mut n: usize) -> Vec<u8> {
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
        buffer.extend(varint(text.len()));
        buffer.push(0x12);
        buffer.extend(varint(text.len()));
        buffer.extend_from_slice(text);
        out.push(0x12);
        out.extend(varint(buffer.len()));
        out.extend_from_slice(&buffer);
    }
    out
}

#[test]
fn receive_request_matches_linux_keys_for_direct_and_group() {
    let direct_form = form(&receive_request(&state(), &direct()).unwrap(), 3);
    assert!(direct_form.starts_with("agreeDuty=0&channelId=1&inWay=1&msgType=1&nativeUrl="));
    assert!(direct_form.ends_with("&sendId=10000395012026120700000001&sessionUserName=wxid%5Fpeer"));
    assert!(!direct_form.contains("group_name="));
    assert!(!direct_form.contains("WCPaySign"));
    assert!(!direct_form.contains("union_source"));

    let group_form = form(&receive_request(&state(), &group()).unwrap(), 3);
    assert!(group_form
        .starts_with("agreeDuty=0&channelId=1&group_name=123456%40chatroom&inWay=0&msgType=1&"));
    assert!(group_form.ends_with("&sessionUserName=123456%40chatroom"));
    assert!(!group_form.contains("WCPaySign"));
    assert!(!group_form.contains("union_source"));
}

#[test]
fn open_request_omits_head_img_union_source_and_empty_nickname() {
    let without_nick = RedPacketOpenRequest {
        red_packet: group(),
        timing_identifier: "TIMING_TOKEN_1".into(),
        nickname: Some(String::new()),
    };
    let form_no_nick = form(&open_request(&state(), &without_nick).unwrap(), 4);
    assert!(form_no_nick.starts_with("channelId=1&msgType=1&nativeUrl="));
    assert!(form_no_nick
        .ends_with("&sessionUserName=123456%40chatroom&timingIdentifier=TIMING%5FTOKEN%5F1"));
    assert!(!form_no_nick.contains("nickName="));
    assert!(!form_no_nick.contains("headImg"));
    assert!(!form_no_nick.contains("union_source"));
    assert!(!form_no_nick.contains("WCPaySign"));

    let with_nick = RedPacketOpenRequest {
        nickname: Some("Nick 中".into()),
        ..without_nick
    };
    let form_with_nick = form(&open_request(&state(), &with_nick).unwrap(), 4);
    assert!(form_with_nick.contains("&nickName=Nick%20%E4%B8%AD&sendId="));
}

#[test]
fn detail_request_distinguishes_initial_query_and_offset_pagination() {
    let initial = RedPacketDetailRequest {
        red_packet: direct(),
        limit: DEFAULT_DETAIL_LIMIT,
        page: None,
    };
    let initial_form = form(&detail_request(&state(), &initial).unwrap(), 5);
    assert!(initial_form.starts_with("channelId=1&limit=11&msgType=1&nativeUrl="));
    assert!(initial_form.ends_with("&sendId=10000395012026120700000001"));
    assert!(!initial_form.contains("offset="));
    assert!(!initial_form.contains("befortTimestamp="));
    assert!(!initial_form.contains("union_source"));

    let paginated = RedPacketDetailRequest {
        red_packet: group(),
        limit: 11,
        page: Some(RedPacketDetailPage {
            offset: 11,
            before_timestamp: "1733550000".into(),
        }),
    };
    let page_form = form(&detail_request(&state(), &paginated).unwrap(), 5);
    assert!(page_form.starts_with("befortTimestamp=1733550000&limit=11&msgType=1&nativeUrl="));
    assert!(page_form.ends_with("&offset=11&sendId=10000395012026120700000001"));
    assert!(!page_form.contains("channelId="));
}

#[test]
fn invalid_red_packet_requests_are_refused() {
    for bad in [
        RedPacketRef {
            send_id: String::new(),
            ..direct()
        },
        RedPacketRef {
            channel_id: String::new(),
            ..direct()
        },
        RedPacketRef {
            native_url: "wxpay://bad url".into(),
            ..direct()
        },
        RedPacketRef {
            chat: "123@im.chatroom".into(),
            ..direct()
        },
        RedPacketRef {
            chat: "gh_official".into(),
            ..direct()
        },
        RedPacketRef {
            chat: "user@openim".into(),
            ..direct()
        },
    ] {
        assert!(receive_request(&state(), &bad).is_err());
    }
    assert!(open_request(
        &state(),
        &RedPacketOpenRequest {
            red_packet: direct(),
            timing_identifier: String::new(),
            nickname: None,
        }
    )
    .is_err());
    assert!(detail_request(
        &state(),
        &RedPacketDetailRequest {
            red_packet: direct(),
            limit: 0,
            page: None,
        }
    )
    .is_err());
    assert!(detail_request(
        &state(),
        &RedPacketDetailRequest {
            red_packet: direct(),
            limit: 11,
            page: Some(RedPacketDetailPage {
                offset: 11,
                before_timestamp: String::new(),
            }),
        }
    )
    .is_err());
}

#[test]
fn receive_reply_parses_fields_and_follows_linux_cover_branching() {
    let openable = decode_receive_response(&reply(
        &[0],
        concat!(
            r#"{"retcode":0,"retmsg":"ok","sendId":"s1","wishing":"Happy New Year","#,
            r#""isSender":0,"sendUserName":"wxid_peer","receiveStatus":0,"hbStatus":2,"#,
            r#""statusMess":"Sent a red packet","hbType":0,"sendNick":"Mei","#,
            r#""externMess":"","timingIdentifier":"TIMING_1"}"#
        )
        .as_bytes(),
    ))
    .unwrap();
    assert!(openable.base.result.succeeded());
    assert!(openable.can_open());
    assert!(!openable.skips_cover());
    assert_eq!(openable.sender_nickname, "Mei");
    assert_eq!(openable.timing_identifier, "TIMING_1");

    // Own 1:1 packet skips cover and cannot be opened.
    let own_direct = decode_receive_response(&reply(
        &[0],
        br#"{"retcode":"0","isSender":1,"receiveStatus":0,"hbStatus":2,"hbType":0,"timingIdentifier":"T"}"#,
    ))
    .unwrap();
    assert!(own_direct.skips_cover());
    assert!(!own_direct.can_open());

    // Own group lucky-draw packet CAN be opened.
    let own_group = decode_receive_response(&reply(
        &[0],
        br#"{"retcode":0,"isSender":1,"receiveStatus":0,"hbStatus":2,"hbType":1,"timingIdentifier":"T"}"#,
    ))
    .unwrap();
    assert!(!own_group.skips_cover());
    assert!(own_group.can_open());

    // Omitted receiveStatus defaults to 1 (as Linux 0x725faa0 does), so it never enables open.
    let omitted = decode_receive_response(&reply(
        &[0],
        br#"{"retcode":0,"hbStatus":2,"hbType":0,"timingIdentifier":"T"}"#,
    ))
    .unwrap();
    assert_eq!(omitted.base.receive_status, 1);
    assert!(!omitted.can_open());
}

#[test]
fn open_and_detail_replies_parse_records_and_refusal_structures() {
    let opened = decode_open_response(&reply(
        &[0],
        concat!(
            r#"{"retcode":0,"sendId":"s1","wishing":"Best wishes","isSender":0,"sendUserName":"wxid_peer","#,
            r#""receiveStatus":2,"hbStatus":4,"hbType":1,"amount":188,"recNum":2,"recAmount":200,"#,
            r#""totalNum":2,"totalAmount":200,"headTitle":"2/2 opened, ¥2.00 total","#,
            r#""changeWording":"Deposited to Balance","SystemMsgContext":"You opened Mei's Red Packet","#,
            r#""record":[{"receiveName":"Self","receiveAmount":"188","receiveTime":"12:00","userName":"wxid_synthetic","gameTips":"Luckiest"}]}"#
        )
        .as_bytes(),
    ))
    .unwrap();
    assert!(opened.base.result.succeeded());
    assert_eq!(opened.detail.amount, 188);
    assert_eq!(opened.detail.received_count, 2);
    assert_eq!(opened.detail.total_count, 2);
    assert_eq!(opened.detail.records.len(), 1);
    assert_eq!(opened.detail.records[0].amount, 188);
    assert_eq!(opened.detail.records[0].game_tips, "Luckiest");
    assert_eq!(opened.system_message, "You opened Mei's Red Packet");

    let real_name = decode_open_response(&reply(
        &[0],
        br#"{"retcode":0,"real_name_info":{"guide_flag":1,"guide_wording":"Complete real-name verification"}}"#,
    ))
    .unwrap();
    assert_eq!(real_name.real_name_info.unwrap().guide_flag, 1);

    let intercepted = decode_open_response(&reply(
        &[0],
        br#"{"retcode":0,"intercept_win":{"win_type":2,"wording":"Please verify on phone"}}"#,
    ))
    .unwrap();
    assert_eq!(intercepted.intercept.unwrap().win_type, 2);

    let jump = decode_open_response(&reply(
        &[0],
        br#"{"retcode":0,"jumpRemind":{"jump_type":1,"is_pop_up_windows":true,"wording":"Open on mobile WeChat"}}"#,
    ))
    .unwrap();
    assert_eq!(jump.jump_remind.unwrap().wording, "Open on mobile WeChat");

    let detail = decode_detail_response(&reply(
        &[0],
        br#"{"retcode":0,"sendNick":"Mei","amount":100,"recNum":1,"totalNum":1,"totalAmount":100,"record":[{"receiveName":"Self","receiveAmount":100,"receiveTime":1733550000}]}"#,
    ))
    .unwrap();
    assert_eq!(detail.detail.sender_nickname, "Mei");
    assert_eq!(detail.detail.records[0].receive_time, "1733550000");

    // WeChat may emit `"record": null` on empty lists or refusal replies.
    let null_records = decode_open_response(&reply(
        &[0],
        br#"{"retcode":1001,"retmsg":"Expired","record":null}"#,
    ))
    .unwrap();
    assert_eq!(null_records.base.result.retcode, 1001);
    assert!(null_records.detail.records.is_empty());
}

#[test]
fn unreadable_red_packet_replies_fail() {
    assert!(decode_receive_response(&reply(&[0], b"")).is_err());
    assert!(decode_open_response(&reply(&[0], b"{bad")).is_err());
    assert!(decode_detail_response(&[0x0a]).is_err());
    let rejected = decode_receive_response(&reply(
        &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
        b"",
    ))
    .unwrap();
    assert_eq!(rejected.base.result.service_code, -1);
    assert!(!rejected.base.result.succeeded());
}
