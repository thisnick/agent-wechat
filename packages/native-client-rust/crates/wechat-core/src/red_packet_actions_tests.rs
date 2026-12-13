//! Synthetic red packets, inspected and opened with a scripted network.
use super::super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use crate::RedPacketStatus;
use std::collections::VecDeque;
use wechat_protocol::red_packets::{
    HongBaoResult, RedPacketBase, RedPacketClaimRecord as WireClaim, RedPacketDetailData,
    RedPacketIntercept, RedPacketJumpRemind, RedPacketRealNameInfo,
};

const ME: &str = "synthetic_self";

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let state = state();
    core.test_managed_profile("one", &state).unwrap();
    (temporary, store, core)
}

fn red_packet(core: &Core, from: &str, to: &str, send_id: &str, scene: i64, server: u64) -> String {
    let native_url = format!(
        "wxpay://c2cbizmessagehandler/hongbao/receivehongbao?msgtype=1&amp;channelid=1&amp;sendid={send_id}&amp;ver=6"
    );
    let body = format!(
        "<msg><appmsg><type>2001</type><title>WeChat Red Packet</title><wcpayinfo><sceneid>{scene}</sceneid><sendertitle>Best wishes!</sendertitle><receivertitle>Best wishes!</receivertitle><nativeurl>{native_url}</nativeurl></wcpayinfo></appmsg></msg>"
    );
    let payload = if from.ends_with("@chatroom") {
        format!("peer_member:\n{body}")
    } else {
        body
    };
    let command = add(49, from, to, payload.as_bytes(), server, 100);
    core.apply_sync_command("one", &command, &format!("batch-{server}"), "live")
        .unwrap();
    let thread = if from == ME { to } else { from };
    core.messages("one", thread, Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some(&server.to_string()))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn ok_base(hb_type: i32, hb_status: i32, receive_status: i32, is_sender: bool) -> RedPacketBase {
    RedPacketBase {
        result: HongBaoResult {
            service_code: 0,
            retcode: 0,
            retmsg: String::new(),
        },
        send_id: "rp1".into(),
        wishing: "Best wishes!".into(),
        is_sender,
        sender_username: if is_sender { ME.into() } else { "peer".into() },
        receive_status,
        hb_status,
        status_message: String::new(),
        hb_type,
        expression_md5: String::new(),
    }
}

fn receive_reply(
    hb_type: i32,
    hb_status: i32,
    receive_status: i32,
    is_sender: bool,
    timing: &str,
) -> Result<Remote> {
    Ok(Remote::Receive(RedPacketReceiveReply {
        base: ok_base(hb_type, hb_status, receive_status, is_sender),
        sender_nickname: "Mei".into(),
        sender_avatar_url: String::new(),
        extra_message: String::new(),
        timing_identifier: timing.into(),
    }))
}

fn detail_reply(hb_type: i32, hb_status: i32, receive_status: i32, amount: i64) -> Result<Remote> {
    Ok(Remote::Detail(RedPacketDetailReply {
        base: ok_base(hb_type, hb_status, receive_status, false),
        detail: RedPacketDetailData {
            amount,
            received_count: 2,
            received_amount: 200,
            total_count: 2,
            total_amount: 200,
            head_title: "2/2 opened, ¥2.00 total".into(),
            change_wording: "Deposited to Balance".into(),
            sender_nickname: "Mei".into(),
            records: vec![WireClaim {
                receive_name: "Self".into(),
                amount,
                receive_time: "1733550000".into(),
                username: ME.into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    }))
}

fn run_open(
    core: &Core,
    id: &str,
    answers: Vec<Result<Remote>>,
) -> (Result<RedPacketOpenResult>, Vec<Call>) {
    let target = core.resolve_red_packet("one", id).unwrap();
    let fence = core.session_fence("one").unwrap();
    let mut answers: VecDeque<_> = answers.into();
    let mut calls = Vec::new();
    let outcome = core.run_red_packet(
        "one",
        &target,
        &fence,
        |_, call| {
            calls.push(call);
            answers.pop_front().expect("unexpected call")
        },
        |core, remote| core.open_red_packet_steps("one", &target, &fence, Some("Self"), remote),
    );
    (outcome, calls)
}

fn run_inspect(
    core: &Core,
    id: &str,
    query: RedPacketQuery,
    answers: Vec<Result<Remote>>,
) -> (Result<RedPacketView>, Vec<Call>) {
    let target = core.resolve_red_packet("one", id).unwrap();
    let fence = core.session_fence("one").unwrap();
    let (limit, page, want_detail) = validate_query(&query).unwrap();
    let mut answers: VecDeque<_> = answers.into();
    let mut calls = Vec::new();
    let outcome = core.run_red_packet(
        "one",
        &target,
        &fence,
        |_, call| {
            calls.push(call);
            answers.pop_front().expect("unexpected call")
        },
        |core, remote| {
            core.inspect_red_packet_steps("one", &target, &fence, limit, page, want_detail, remote)
        },
    );
    (outcome, calls)
}

#[test]
fn open_claims_once_updates_profile_and_returns_detail() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 601);
    let open = Ok(Remote::Open(Box::new(RedPacketOpenReply {
        base: ok_base(0, 4, 2, false),
        detail: RedPacketDetailData {
            amount: 188,
            received_count: 1,
            received_amount: 188,
            total_count: 1,
            total_amount: 188,
            head_title: "1/1 opened".into(),
            change_wording: "Deposited to Balance".into(),
            sender_nickname: "Mei".into(),
            records: vec![WireClaim {
                receive_name: "Self".into(),
                amount: 188,
                receive_time: "12:00".into(),
                username: ME.into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        system_message: "You opened <_wc_custom_link_>Mei's Red Packet</_wc_custom_link_>".into(),
        ..Default::default()
    })));
    let (result, calls) = run_open(&core, &id, vec![receive_reply(0, 2, 0, false, "T1"), open]);
    let result = result.unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (result.outcome, result.sent, result.red_packet_status),
        (
            RedPacketOpenOutcome::Done,
            true,
            Some(RedPacketStatus::Opened)
        )
    );
    assert_eq!(result.detail.as_ref().unwrap().amount_cents, 188);
    assert_eq!(
        result.system_message.as_deref(),
        Some("You opened Mei's Red Packet")
    );
    let saved = core
        .profile_reader("one")
        .unwrap()
        .red_packet_record(601)
        .unwrap()
        .unwrap();
    assert_eq!((saved.status, saved.receive_status), (4, 2));
}

#[test]
fn settled_red_packet_never_calls_open_and_fetches_detail_when_skipping_cover() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 602);
    let (result, calls) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 4, 2, false, ""),
            detail_reply(0, 4, 2, 188),
        ],
    );
    let result = result.unwrap();
    assert_eq!(calls.len(), 2);
    assert!(matches!(calls[0], Call::Receive));
    assert!(matches!(calls[1], Call::Detail(_)));
    assert_eq!(
        (result.outcome, result.sent),
        (RedPacketOpenOutcome::Settled, false)
    );
    assert_eq!(result.detail.as_ref().unwrap().amount_cents, 188);
}

#[test]
fn open_refusal_follows_official_precedence() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 603);
    // 1. retcode wins over real_name_info
    let mut ret_err = RedPacketOpenReply {
        base: ok_base(0, 2, 0, false),
        real_name_info: Some(RedPacketRealNameInfo {
            guide_flag: 1,
            guide_wording: "real name".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    ret_err.base.result.retcode = 1001;
    ret_err.base.result.retmsg = "Server busy".into();
    let (res, _) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Ok(Remote::Open(Box::new(ret_err))),
        ],
    );
    let res = res.unwrap();
    assert_eq!(res.outcome, RedPacketOpenOutcome::Refused);
    assert_eq!(res.refusal, Some(RedPacketRefusal::Other));
    assert_eq!(res.retcode, Some(1001));
    assert_eq!(res.error_message.as_deref(), Some("Server busy"));

    // 2. real_name_info wins over intercept_win
    let real_name = RedPacketOpenReply {
        base: ok_base(0, 2, 0, false),
        real_name_info: Some(RedPacketRealNameInfo {
            guide_flag: 1,
            guide_wording: "Complete identity verification".into(),
            ..Default::default()
        }),
        intercept: Some(RedPacketIntercept {
            win_type: 1,
            wording: "intercept".into(),
        }),
        ..Default::default()
    };
    let (res, _) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Ok(Remote::Open(Box::new(real_name))),
        ],
    );
    assert_eq!(
        res.unwrap().refusal,
        Some(RedPacketRefusal::RealNameRequired)
    );

    // 3. intercept_win wins over jumpRemind
    let intercept = RedPacketOpenReply {
        base: ok_base(0, 2, 0, false),
        intercept: Some(RedPacketIntercept {
            win_type: 2,
            wording: "Risk check".into(),
        }),
        jump_remind: Some(RedPacketJumpRemind {
            wording: "Use phone".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (res, _) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Ok(Remote::Open(Box::new(intercept))),
        ],
    );
    assert_eq!(res.unwrap().refusal, Some(RedPacketRefusal::Intercepted));

    // 4. jumpRemind with wording -> PhoneRequired
    let phone = RedPacketOpenReply {
        base: ok_base(0, 2, 0, false),
        jump_remind: Some(RedPacketJumpRemind {
            wording: "Continue on mobile WeChat".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (res, _) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Ok(Remote::Open(Box::new(phone))),
        ],
    );
    let res = res.unwrap();
    assert_eq!(res.refusal, Some(RedPacketRefusal::PhoneRequired));
    assert_eq!(
        res.error_message.as_deref(),
        Some("Continue on mobile WeChat")
    );
}

#[test]
fn lost_open_reply_reconciles_via_receive_without_resending_open() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 604);
    let (res, calls) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Err(anyhow::anyhow!("connection dropped")),
            receive_reply(0, 4, 2, false, ""),
            detail_reply(0, 4, 2, 88),
        ],
    );
    let res = res.unwrap();
    assert_eq!(calls.len(), 4);
    assert!(matches!(calls[1], Call::Open(_)));
    assert!(matches!(calls[2], Call::Receive));
    assert_eq!((res.outcome, res.sent), (RedPacketOpenOutcome::Done, true));
    assert_eq!(res.detail.as_ref().unwrap().amount_cents, 88);

    // Still unopened on follow-up check -> Unknown
    let (unknown, _) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Err(anyhow::anyhow!("connection dropped")),
            receive_reply(0, 2, 0, false, "T2"),
        ],
    );
    let unknown = unknown.unwrap();
    assert_eq!(
        (unknown.outcome, unknown.sent),
        (RedPacketOpenOutcome::Unknown, true)
    );
}

#[test]
fn inspect_skips_cover_for_own_direct_and_paginates_details() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, ME, "peer", "rp1", 1002, 605);
    let (view, calls) = run_inspect(
        &core,
        &id,
        RedPacketQuery::default(),
        vec![receive_reply(0, 2, 0, true, "T1"), detail_reply(0, 2, 0, 0)],
    );
    let view = view.unwrap();
    assert_eq!(calls.len(), 2);
    assert!(!view.can_open);
    assert!(view.can_view_details);
    let detail = view.detail.unwrap();
    assert_eq!(detail.next_offset, Some(1));
    assert_eq!(detail.before_timestamp.as_deref(), Some("1733550000"));
}

#[test]
fn ineligible_messages_are_refused() {
    let (_dir, _store, core) = fixture();
    // Split bill (scene 1001) and enterprise red packet (scene 1005) are ineligible.
    let aa = red_packet(&core, "peer", ME, "aa1", 1001, 606);
    assert!(codes::RED_PACKET_TARGET_UNAVAILABLE
        .is(&core.resolve_red_packet("one", &aa).err().unwrap()));
    let openim = red_packet(&core, "peer", ME, "im1", 1005, 607);
    assert!(codes::RED_PACKET_TARGET_UNAVAILABLE
        .is(&core.resolve_red_packet("one", &openim).err().unwrap()));
    // Group red packet in @chatroom IS eligible.
    let group_id = red_packet(&core, "123@chatroom", ME, "grp1", 1002, 608);
    assert!(core.resolve_red_packet("one", &group_id).is_ok());
}

#[test]
fn partial_detail_reply_omitting_status_preserves_claimed_group_row() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "123@chatroom", ME, "rp1", 1002, 609);
    // Simulate a claimed group packet with shares left (hbStatus=3, hbType=1, receiveStatus=2)
    // followed by a qrydetailwxhb reply that omits hbStatus/hbType/receiveStatus (decoded as 0/0/1).
    let (view, calls) = run_inspect(
        &core,
        &id,
        RedPacketQuery::default(),
        vec![
            receive_reply(1, 3, 2, false, ""),
            detail_reply(0, 0, 1, 188),
        ],
    );
    assert!(view.is_ok());
    assert_eq!(calls.len(), 2);
    let saved = core
        .profile_reader("one")
        .unwrap()
        .red_packet_record(609)
        .unwrap()
        .unwrap();
    assert_eq!((saved.status, saved.kind, saved.receive_status), (3, 1, 2));
}

#[test]
fn pre_send_validation_not_submitted_and_empty_settled_detail_are_handled_cleanly() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 610);

    // Malformed timingIdentifier fails before Call::Open without claiming sent=true.
    let (bad_timing, calls) = run_open(&core, &id, vec![receive_reply(0, 2, 0, false, "bad id")]);
    assert!(codes::RED_PACKET_STATUS_UNAVAILABLE.is(&bad_timing.unwrap_err()));
    assert_eq!(calls.len(), 1);

    // NativeRequestNotSubmitted on Call::Open fails instead of reporting outcome=unknown.
    let (not_sent, calls) = run_open(
        &core,
        &id,
        vec![
            receive_reply(0, 2, 0, false, "T1"),
            Err(anyhow::anyhow!("stopped").context(wechat_protocol::NativeRequestNotSubmitted)),
        ],
    );
    assert!(codes::RED_PACKET_STATUS_UNAVAILABLE.is(&not_sent.unwrap_err()));
    assert_eq!(calls.len(), 2);

    // Non-claimed settled open reply with no detail fields leaves result.detail as None.
    let expired_open = Ok(Remote::Open(Box::new(RedPacketOpenReply {
        base: ok_base(0, 5, 0, false),
        ..Default::default()
    })));
    let (settled, _) = run_open(
        &core,
        &id,
        vec![receive_reply(0, 2, 0, false, "T1"), expired_open],
    );
    let settled = settled.unwrap();
    assert_eq!(settled.outcome, RedPacketOpenOutcome::Settled);
    assert!(settled.detail.is_none());

    // Contradictory ?detail=false&offset=0 is rejected.
    let err = validate_query(&RedPacketQuery {
        detail: Some(false),
        offset: Some(0),
        before_timestamp: None,
        limit: None,
    })
    .unwrap_err();
    assert!(codes::INVALID_REQUEST.is(&err));

    // Non-session ServiceRejected maps to RED_PACKET_STATUS_UNAVAILABLE; -13 stays unwrapped.
    let non_session = anyhow::Error::new(wechat_protocol::ServiceRejected {
        service: wechat_protocol::Service::NativeEnvelope,
        code: -1,
    });
    assert!(codes::RED_PACKET_STATUS_UNAVAILABLE.is(&map_status_error(non_session)));
    let session_rejected = anyhow::Error::new(wechat_protocol::ServiceRejected {
        service: wechat_protocol::Service::NativeEnvelope,
        code: -13,
    });
    assert!(wechat_protocol::is_session_rejected(&map_status_error(
        session_rejected
    )));
}

#[test]
fn invalidated_session_fence_stops_before_open_and_skips_profile_write() {
    let (_dir, _store, core) = fixture();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 611);
    let before = core
        .profile_reader("one")
        .unwrap()
        .red_packet_record(611)
        .unwrap();
    let target = core.resolve_red_packet("one", &id).unwrap();
    let fence = core.session_fence("one").unwrap();
    let mut calls = Vec::new();
    let outcome = core.run_red_packet(
        "one",
        &target,
        &fence,
        |_, call| {
            calls.push(call);
            core.logout_local("one").unwrap();
            receive_reply(0, 2, 0, false, "T1")
        },
        |core, remote| core.open_red_packet_steps("one", &target, &fence, Some("Self"), remote),
    );
    assert!(outcome.is_err());
    assert_eq!(calls.len(), 1);
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .red_packet_record(611)
            .unwrap(),
        before
    );
}

struct PausedOpenUpstream {
    entered: (std::sync::Mutex<bool>, std::sync::Condvar),
    release: (std::sync::Mutex<bool>, std::sync::Condvar),
    open_calls: std::sync::atomic::AtomicUsize,
    claimed: std::sync::atomic::AtomicBool,
}

impl crate::upstream::Upstream for Arc<PausedOpenUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn receive_red_packet(
        &self,
        _: &mut AccountState,
        _: &RedPacketRef,
    ) -> Result<RedPacketReceiveReply> {
        let claimed = self.claimed.load(Ordering::Acquire);
        Ok(RedPacketReceiveReply {
            base: ok_base(
                0,
                if claimed { 4 } else { 2 },
                if claimed { 2 } else { 0 },
                false,
            ),
            sender_nickname: "Mei".into(),
            timing_identifier: if claimed { String::new() } else { "T1".into() },
            ..Default::default()
        })
    }

    fn open_red_packet(
        &self,
        _: &mut AccountState,
        _: &RedPacketOpenRequest,
    ) -> Result<RedPacketOpenReply> {
        self.open_calls.fetch_add(1, Ordering::SeqCst);
        {
            let (lock, cv) = &self.entered;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let (lock, cv) = &self.release;
        let _ = cv
            .wait_timeout_while(
                lock.lock().unwrap(),
                std::time::Duration::from_secs(10),
                |released| !*released,
            )
            .unwrap();
        self.claimed.store(true, Ordering::Release);
        Ok(RedPacketOpenReply {
            base: ok_base(0, 4, 2, false),
            detail: RedPacketDetailData {
                amount: 188,
                received_count: 1,
                total_count: 1,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn query_red_packet_detail(
        &self,
        _: &mut AccountState,
        _: &RedPacketDetailRequest,
    ) -> Result<RedPacketDetailReply> {
        Ok(RedPacketDetailReply {
            base: ok_base(0, 4, 2, false),
            detail: RedPacketDetailData {
                amount: 188,
                received_count: 1,
                total_count: 1,
                ..Default::default()
            },
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_open_future_mid_rpc_keeps_turn_until_blocking_task_finishes() {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let upstream = Arc::new(PausedOpenUpstream {
        entered: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
        release: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
        open_calls: std::sync::atomic::AtomicUsize::new(0),
        claimed: std::sync::atomic::AtomicBool::new(false),
    });
    let mut core = Core::new(store, None).unwrap();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(upstream.clone());
    let state = state();
    core.test_managed_profile("one", &state).unwrap();
    let id = red_packet(&core, "peer", ME, "rp1", 1002, 612);

    let first = {
        let core = core.clone();
        let id = id.clone();
        tokio::spawn(async move { core.open_red_packet("one", &id).await })
    };
    {
        let (lock, cv) = &upstream.entered;
        let guard = cv
            .wait_timeout_while(
                lock.lock().unwrap(),
                std::time::Duration::from_secs(10),
                |entered| !*entered,
            )
            .unwrap()
            .0;
        assert!(*guard, "first open did not reach open_red_packet");
    }

    // Cancel the first future while its blocking task is still in open_red_packet.
    first.abort();
    let _ = first.await;

    // A second concurrent open must wait on the turn held by the detached blocking task.
    let second = {
        let core = core.clone();
        let id = id.clone();
        tokio::spawn(async move { core.open_red_packet("one", &id).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(!second.is_finished(), "second open bypassed in-flight turn");
    assert_eq!(upstream.open_calls.load(Ordering::SeqCst), 1);

    // Let the first blocking task finish; the second now sees the settled state and never resends openwxhb.
    {
        let (lock, cv) = &upstream.release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let result = second.await.unwrap().unwrap();
    assert_eq!(result.outcome, RedPacketOpenOutcome::Settled);
    assert!(!result.sent);
    assert_eq!(upstream.open_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn live_empty_names_and_dollar_system_message_resolve_from_contacts() {
    let (_dir, _store, core) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-contacts").unwrap();
    for (username, remark, nick) in [
        ("wxid_sender_live", Some("Mei Remark"), "Mei"),
        (ME, None, "Alex Morgan"),
    ] {
        let mut fields = wechat_profile::RawFields::new();
        fields.insert(
            "nick_name".into(),
            wechat_profile::SqlValue::Text(nick.into()),
        );
        if let Some(remark) = remark {
            fields.insert(
                "remark".into(),
                wechat_profile::SqlValue::Text(remark.into()),
            );
        }
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &wechat_profile::ContactProjection {
                username: username.into(),
                fields,
            },
            &options,
        )
        .unwrap();
    }

    let id = red_packet(&core, "wxid_sender_live", ME, "rp_live", 1002, 613);
    let mut recv_base = ok_base(0, 2, 0, false);
    recv_base.sender_username = "wxid_sender_live".into();
    let recv = Ok(Remote::Receive(RedPacketReceiveReply {
        base: recv_base.clone(),
        sender_nickname: String::new(),
        timing_identifier: "T_LIVE".into(),
        ..Default::default()
    }));
    let mut open_base = ok_base(0, 4, 2, false);
    open_base.sender_username = "wxid_sender_live".into();
    let open = Ok(Remote::Open(Box::new(RedPacketOpenReply {
        base: open_base,
        detail: RedPacketDetailData {
            amount: 1,
            received_count: 1,
            received_amount: 1,
            total_count: 1,
            total_amount: 1,
            change_wording: "Red Packet transferred to Wallet".into(),
            sender_nickname: String::new(),
            records: vec![WireClaim {
                receive_name: String::new(),
                amount: 1,
                receive_time: "1797132880".into(),
                username: ME.into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        system_message: "Opened Red Packet from $wxid_sender_live$ (not $5 and $10).".into(),
        ..Default::default()
    })));

    // Inspect resolves empty sendNick from contact.db remark.
    let (inspected, _) = run_inspect(
        &core,
        &id,
        RedPacketQuery::default(),
        vec![Ok(Remote::Receive(RedPacketReceiveReply {
            base: recv_base,
            sender_nickname: String::new(),
            timing_identifier: "T_LIVE".into(),
            ..Default::default()
        }))],
    );
    assert_eq!(
        inspected.unwrap().sender_name.as_deref(),
        Some("Mei Remark")
    );

    // Open resolves empty sendNick, empty record.receiveName, and $username$ in systemMessage.
    let (opened, _) = run_open(&core, &id, vec![recv, open]);
    let opened = opened.unwrap();
    assert_eq!(opened.sender_name.as_deref(), Some("Mei Remark"));
    assert_eq!(
        opened.detail.as_ref().unwrap().records[0].recipient_name,
        "Alex Morgan"
    );
    assert_eq!(
        opened.system_message.as_deref(),
        Some("Opened Red Packet from Mei Remark (not $5 and $10).")
    );
}
