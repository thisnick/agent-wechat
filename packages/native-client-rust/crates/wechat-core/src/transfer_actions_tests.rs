//! Synthetic transfers, acted on with a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::collections::VecDeque;
use wechat_protocol::payments::TenpayResult;

const ME: &str = "synthetic_self";
const LATER: i64 = 4_102_444_800;

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.configure_profile_format_key(&[9; 16]).unwrap();
    let state = state();
    core.install_login_state("one", &state, None).unwrap();
    core.ensure_managed_profile("one", &state).unwrap();
    (temporary, store, core)
}
/// A pending transfer from `from` to `to`, and its message ID.
fn transfer(core: &Core, from: &str, to: &str, server: u64) -> String {
    transfer_with(core, from, to, server, "")
}
fn transfer_with(core: &Core, from: &str, to: &str, server: u64, extra: &str) -> String {
    transfer_as(core, "tr1", from, to, server, extra)
}
fn transfer_as(core: &Core, id: &str, from: &str, to: &str, server: u64, extra: &str) -> String {
    let command = add(
        49,
        from,
        to,
        format!("<msg><appmsg><type>2000</type><title>Transfer</title><wcpayinfo><paysubtype>1</paysubtype><feedesc>￥0.01</feedesc><transcationid>tx-{id}</transcationid><transferid>{id}</transferid><begintransfertime>{server}</begintransfertime><invalidtime>{LATER}</invalidtime>{extra}</wcpayinfo></appmsg></msg>").as_bytes(),
        server,
        100,
    );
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
fn result(retcode: &str) -> TenpayResult {
    TenpayResult {
        service_code: 0,
        retcode: retcode.into(),
        retmsg: String::new(),
        error_message: String::new(),
    }
}
fn reply(retcode: &str, message: &str) -> Result<Remote> {
    let mut result = result(retcode);
    result.error_message = message.into();
    Ok(Remote::Action(TransferActionReply {
        result,
        not_in_group_notice: String::new(),
    }))
}
fn query(state: TransferState, code: u32) -> Result<Remote> {
    Ok(Remote::Query(TransferQuery {
        result: result("0"),
        state,
        status_code: code,
        modified_at: 1_800_000_000,
        delay_confirm_flag: 0,
        fee: 1,
        fee_type: "CNY".into(),
    }))
}
fn pending() -> Result<Remote> {
    query(TransferState::Pending, 2000)
}
fn lost() -> Result<Remote> {
    Err(anyhow::anyhow!("synthetic connection loss"))
}
fn saved_status(core: &Core) -> i64 {
    core.profile_reader("one")
        .unwrap()
        .transfer_record("tr1")
        .unwrap()
        .unwrap()
        .status
}
/// Run an action against scripted answers, returning its result and the
/// calls it made.
fn run(
    core: &Core,
    id: &str,
    action: TransferAction,
    answers: Vec<Result<Remote>>,
) -> (Result<TransferActionResult>, Vec<Call>) {
    let target = core.resolve_transfer("one", id).unwrap();
    assert_eq!(target.transfer.transfer_id, "tr1");
    let mut answers: VecDeque<_> = answers.into();
    let mut calls = Vec::new();
    let outcome = core.run_transfer_action("one", &target, action, |_, call| {
        calls.push(call);
        answers.pop_front().expect("an unexpected call")
    });
    (outcome, calls)
}

#[test]
fn a_pending_transfer_is_checked_accepted_once_and_its_status_saved() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let answers = vec![
        pending(),
        reply("0", ""),
        query(TransferState::Accepted, 2001),
    ];
    let (result, calls) = run(&core, &id, TransferAction::Accept, answers);
    let result = result.unwrap();
    assert_eq!(calls, [Call::Query, Call::Act, Call::Query]);
    assert_eq!(result.outcome, TransferActionOutcome::Done);
    assert!(result.sent);
    assert_eq!(result.transfer_status, Some(TransferStatus::Accepted));
    assert_eq!(saved_status(&core), 3);
}

#[test]
fn a_settled_transfer_sends_nothing() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let answers = vec![query(TransferState::Expired, 2003)];
    let (result, calls) = run(&core, &id, TransferAction::Accept, answers);
    let result = result.unwrap();
    assert_eq!(calls, [Call::Query]);
    assert_eq!(
        (result.outcome, result.sent),
        (TransferActionOutcome::Settled, false)
    );
    assert_eq!(result.transfer_status, Some(TransferStatus::Expired));
    assert_eq!(saved_status(&core), 2);
}

#[test]
fn a_refusal_by_wechat_reports_its_reason_and_checks_nothing_more() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    // The retcode and message WeChat sent in the live run to an account
    // without real-name verification.
    let answers = vec![
        pending(),
        reply(
            "268475603",
            "you need to complete your identity information",
        ),
    ];
    let (result, calls) = run(&core, &id, TransferAction::Accept, answers);
    let result = result.unwrap();
    assert_eq!(calls, [Call::Query, Call::Act]);
    assert_eq!(result.outcome, TransferActionOutcome::Refused);
    assert_eq!(result.refusal, Some(TransferRefusal::RealNameRequired));
    assert_eq!(result.retcode.as_deref(), Some("268475603"));
    assert!(result
        .error_message
        .unwrap()
        .contains("identity information"));
    assert_eq!(result.service_code, None);
    // Any other refusal keeps WeChat's text and says only that.
    let answers = vec![pending(), reply("268447844", "请在手机上操作")];
    let (result, _) = run(&core, &id, TransferAction::Accept, answers);
    assert_eq!(result.unwrap().refusal, Some(TransferRefusal::Other));
    // A failure in the base response carries its code.
    let mut base = result_failure();
    base.result.service_code = -13;
    let answers = vec![pending(), Ok(Remote::Action(base))];
    let (result, _) = run(&core, &id, TransferAction::Accept, answers);
    assert_eq!(result.unwrap().service_code, Some(-13));
}
fn result_failure() -> TransferActionReply {
    TransferActionReply {
        result: result("0"),
        not_in_group_notice: String::new(),
    }
}

#[test]
fn a_lost_reply_is_settled_by_the_second_check() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let answers = vec![pending(), lost(), query(TransferState::Refused, 2002)];
    let (result, _) = run(&core, &id, TransferAction::Refuse, answers);
    assert_eq!(result.unwrap().outcome, TransferActionOutcome::Done);
    assert_eq!(saved_status(&core), 4);
    // Settled another way while the reply was lost: the refuse didn't happen.
    let other = transfer(&core, "other", ME, 502);
    let answers = vec![pending(), lost(), query(TransferState::Accepted, 2001)];
    let (result, _) = run(&core, &other, TransferAction::Refuse, answers);
    assert_eq!(result.unwrap().outcome, TransferActionOutcome::Settled);
}

#[test]
fn a_lost_reply_that_still_shows_pending_is_unknown_and_a_rerun_checks_first() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let answers = vec![pending(), lost(), pending()];
    let (result, _) = run(&core, &id, TransferAction::Accept, answers);
    let result = result.unwrap();
    assert_eq!(
        (result.outcome, result.sent),
        (TransferActionOutcome::Unknown, true)
    );
    // The earlier accept took effect after all: the rerun sends nothing.
    let answers = vec![query(TransferState::Accepted, 2001)];
    let (result, calls) = run(&core, &id, TransferAction::Accept, answers);
    assert_eq!(calls, [Call::Query]);
    assert_eq!(result.unwrap().outcome, TransferActionOutcome::Settled);
}

#[test]
fn nothing_is_sent_when_the_first_check_fails() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    // A local error keeps its own code.
    let answers = vec![Err(anyhow::Error::msg(codes::AUTH_REQUIRED.as_str()))];
    let (local, calls) = run(&core, &id, TransferAction::Accept, answers);
    assert_eq!(calls, [Call::Query]);
    assert!(codes::AUTH_REQUIRED.is(&local.err().unwrap()));
    // WeChat refusing the check, or naming no status, is unavailable.
    let mut refused = result("268447844");
    refused.error_message.clear();
    let refused = Ok(Remote::Query(TransferQuery {
        result: refused,
        state: TransferState::Unknown,
        status_code: 0,
        modified_at: 0,
        delay_confirm_flag: 0,
        fee: 0,
        fee_type: String::new(),
    }));
    for answer in [refused, query(TransferState::Unknown, 0)] {
        let (outcome, calls) = run(&core, &id, TransferAction::Accept, vec![answer]);
        assert_eq!(calls, [Call::Query]);
        assert!(codes::TRANSFER_STATUS_UNAVAILABLE.is(&outcome.err().unwrap()));
    }
}

#[test]
fn only_a_pending_transfer_this_account_received_can_be_acted_on() {
    let (_dir, _store, core) = fixture();
    let own = transfer(&core, ME, "peer", 501);
    let sent = core.resolve_transfer("one", &own);
    assert!(codes::TRANSFER_TARGET_UNAVAILABLE.is(&sent.err().unwrap()));
    let tab = transfer_with(&core, "third", ME, 503, "<attach>a\tb</attach>");
    let refused = core.resolve_transfer("one", &tab);
    assert!(codes::TRANSFER_TARGET_UNAVAILABLE.is(&refused.err().unwrap()));
}

#[test]
fn pending_transfers_list_both_directions_with_their_request_messages() {
    let (_dir, _store, core) = fixture();
    let received = transfer_as(&core, "in1", "peer", ME, 501, "");
    let sent = transfer_as(&core, "out1", ME, "peer", 502, "");
    let all = core.pending_transfers("one", None).unwrap();
    let items = all["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Newest first.
    assert_eq!(items[0]["direction"], "sent");
    assert_eq!(items[0]["message"]["id"], sent.as_str());
    assert_eq!(items[1]["direction"], "received");
    assert_eq!(items[1]["message"]["id"], received.as_str());
    assert_eq!(items[1]["message"]["summary"]["status"], "pending");
    assert!(items[1]["expiresAt"].as_str().is_some());
    let only = core
        .pending_transfers("one", Some(crate::TransferDirection::Received))
        .unwrap();
    assert_eq!(only["items"].as_array().unwrap().len(), 1);
}

#[test]
fn a_settled_transfer_leaves_the_pending_list_and_its_message_shows_the_status() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let answers = vec![
        pending(),
        reply("0", ""),
        query(TransferState::Accepted, 2001),
    ];
    let (result, _) = run(&core, &id, TransferAction::Accept, answers);
    assert_eq!(result.unwrap().outcome, TransferActionOutcome::Done);
    assert!(core.pending_transfers("one", None).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    // The page reads the saved status in one batch.
    let page = core.messages("one", "peer", Some(50), None).unwrap();
    let message = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(message["summary"]["status"], "accepted");
}

#[test]
fn a_pending_row_without_its_request_message_is_left_out() {
    let (_dir, _store, core) = fixture();
    let received = transfer_as(&core, "in1", "peer", ME, 501, "");
    // A row whose request message isn't saved, as after a partial import.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_transfer_record(
        &location,
        &keys,
        &wechat_profile::TransferRecord {
            transfer_id: "orphan".into(),
            transaction_id: "tx-orphan".into(),
            message_server_id: 999,
            second_message_server_id: 0,
            session: "peer".into(),
            status: 1,
            receiver: ME.into(),
            payer: "peer".into(),
            begin_time: 900,
            modified_time: 900,
            invalid_time: LATER,
        },
        &core.write_options("one", "synthetic-orphan").unwrap(),
    )
    .unwrap();
    let listed = core.pending_transfers("one", None).unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["message"]["id"], received.as_str());
}
