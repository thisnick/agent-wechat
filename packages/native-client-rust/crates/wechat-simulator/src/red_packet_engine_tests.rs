use super::*;
use wechat_protocol::red_packets::{
    RedPacketDetailPage, RedPacketDetailRequest, RedPacketOpenRequest,
};

fn direct_ref(send_id: &str, chat: &str) -> RedPacketRef {
    RedPacketRef {
        send_id: send_id.into(),
        channel_id: "1".into(),
        native_url: format!(
            "wxpay://c2cbizmessagehandler/hongbao/receivehongbao?msgtype=1&channelid=1&sendid={send_id}&ver=6"
        ),
        chat: chat.into(),
    }
}

#[test]
fn simulator_direct_and_group_red_packets_persist_claims_and_paginate() {
    let scratch = wechat_platform::private_tempdir("simulator-red-packet-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = super::super::tests::login(&engine, "personal");

    // 1. Direct red packet: openable -> open -> skipped cover on second receive.
    let direct = direct_ref("sim_rp_direct", "sim_mei");
    let before: RedPacketReceiveReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Receive(direct.clone()),
            })
            .unwrap(),
    )
    .unwrap();
    assert!(before.can_open());
    assert!(!before.skips_cover());

    let opened: RedPacketOpenReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Open(RedPacketOpenRequest {
                    red_packet: direct.clone(),
                    timing_identifier: before.timing_identifier.clone(),
                    nickname: Some("Alex".into()),
                }),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(opened.base.receive_status, 2);
    assert_eq!(opened.detail.amount, 888);
    assert_eq!(opened.detail.records[0].receive_name, "Alex");

    let after: RedPacketReceiveReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Receive(direct),
            })
            .unwrap(),
    )
    .unwrap();
    assert!(!after.can_open());
    assert!(after.skips_cover());

    // 2. Group lucky-draw packet: open claims ¥6.66, detail paginates across 2 records.
    let group = direct_ref(GROUP_SEND_ID, "sim_room@chatroom");
    let grp_open: RedPacketOpenReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Open(RedPacketOpenRequest {
                    red_packet: group.clone(),
                    timing_identifier: "sim_timing_sim_rp_group".into(),
                    nickname: None,
                }),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(grp_open.detail.amount, 666);
    assert_eq!(grp_open.detail.received_count, 2);

    let page1: RedPacketDetailReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Detail(RedPacketDetailRequest {
                    red_packet: group.clone(),
                    limit: 1,
                    page: None,
                }),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page1.detail.records.len(), 1);
    let page2: RedPacketDetailReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Detail(RedPacketDetailRequest {
                    red_packet: group,
                    limit: 1,
                    page: Some(RedPacketDetailPage {
                        offset: 1,
                        before_timestamp: page1.detail.records[0].receive_time.clone(),
                    }),
                }),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page2.detail.records.len(), 1);
    assert_eq!(page2.detail.records[0].receive_name, "Daniel Park");

    // 3. Expired and real-name refusal fixtures behave as expected.
    let expired: RedPacketReceiveReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session: session.clone(),
                request: RedPacketRpc::Receive(direct_ref(EXPIRED_SEND_ID, "sim_mei")),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(expired.base.hb_status, 5);
    assert!(!expired.can_open());

    let real_name: RedPacketOpenReply = serde_json::from_value(
        engine
            .request(Request::RedPacket {
                session,
                request: RedPacketRpc::Open(RedPacketOpenRequest {
                    red_packet: direct_ref(REAL_NAME_SEND_ID, "sim_mei"),
                    timing_identifier: "sim_timing_sim_rp_realname".into(),
                    nickname: None,
                }),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(real_name.real_name_info.unwrap().guide_flag, 1);
}
