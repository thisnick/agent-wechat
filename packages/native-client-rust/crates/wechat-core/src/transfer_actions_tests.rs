//! Synthetic transfers, acted on with a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::sync::atomic::AtomicUsize;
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
    let command = add(
        49,
        from,
        to,
        format!("<msg><appmsg><type>2000</type><title>Transfer</title><wcpayinfo><paysubtype>1</paysubtype><feedesc>￥0.01</feedesc><transcationid>tx1</transcationid><transferid>tr1</transferid><begintransfertime>100</begintransfertime><invalidtime>{LATER}</invalidtime>{extra}</wcpayinfo></appmsg></msg>").as_bytes(),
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
fn admit(core: &Core, id: &str, action: TransferAction, key: &str) -> Result<(Operation, bool)> {
    core.admit_transfer_action("one", id, "501", action, key)
}
fn result(retcode: &str) -> TenpayResult {
    TenpayResult {
        service_code: 0,
        retcode: retcode.into(),
        retmsg: String::new(),
        error_message: String::new(),
    }
}
fn reply(retcode: &str) -> Result<Remote> {
    Ok(Remote::Action(TransferActionReply {
        result: result(retcode),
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
fn saved_status(core: &Core) -> i64 {
    core.profile_reader("one")
        .unwrap()
        .transfer_record("tr1")
        .unwrap()
        .unwrap()
        .status
}

#[test]
fn an_accepted_transfer_is_queried_and_saved_and_a_replay_sends_nothing() {
    let (_dir, store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let (op, created) = admit(&core, &id, TransferAction::Accept, "k1").unwrap();
    assert!(created && op.state == "queued");
    let calls = AtomicUsize::new(0);
    let done = core
        .execute_transfer_action("one", &op.id, |_, attempt, query_only| {
            calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(attempt.transfer.transfer_id, "tr1");
            assert_eq!(attempt.transfer.group, None);
            if query_only {
                query(TransferState::Accepted, 2001)
            } else {
                assert_eq!(
                    store.payment_action("one", &op.id).unwrap().phase,
                    PaymentPhase::Submitting
                );
                reply("0")
            }
        })
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["status"], "accepted");
    assert_eq!(done.result["transferStatus"], "accepted");
    assert_eq!(saved_status(&core), 3);
    let (again, created) = admit(&core, &id, TransferAction::Accept, "k1").unwrap();
    assert!(!created && again.id == op.id && again.state == "succeeded");
    // A settled transfer admits no new action.
    let (late, created) = admit(&core, &id, TransferAction::Refuse, "k2").unwrap();
    assert!(!created && late.state == "failed" && late.result["status"] == "settled");
}

#[test]
fn a_refusal_by_the_service_frees_the_transfer() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let (op, _) = admit(&core, &id, TransferAction::Accept, "k1").unwrap();
    let done = core
        .execute_transfer_action("one", &op.id, |_, _, query_only| {
            assert!(!query_only, "a refused action is not queried");
            reply("268447844")
        })
        .unwrap();
    assert_eq!(
        (done.state.as_str(), done.result["status"].as_str()),
        ("failed", Some("refused_by_service"))
    );
    assert_eq!(done.result["retcode"], "268447844");
    assert!(admit(&core, &id, TransferAction::Refuse, "k2").unwrap().1);
}

#[test]
fn a_lost_reply_is_settled_by_a_clear_query() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let (op, _) = admit(&core, &id, TransferAction::Refuse, "k1").unwrap();
    let done = core
        .execute_transfer_action("one", &op.id, |_, _, query_only| {
            if query_only {
                query(TransferState::Refused, 2002)
            } else {
                bail!("synthetic connection loss")
            }
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["remoteOutcome"], "confirmed_by_query");
    assert_eq!(saved_status(&core), 4);
}

#[test]
fn a_lost_reply_without_a_clear_answer_holds_the_transfer_for_review() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let (op, _) = admit(&core, &id, TransferAction::Accept, "k1").unwrap();
    let done = core
        .execute_transfer_action("one", &op.id, |_, _, query_only| {
            if query_only {
                query(TransferState::Pending, 2000)
            } else {
                bail!("synthetic connection loss")
            }
        })
        .unwrap();
    assert_eq!(done.state, "needs_review");
    assert_eq!(done.result["code"], "transfer_outcome_unknown");
    core.execute_transfer_action("one", &op.id, |_, _, _| panic!("never sent again"))
        .unwrap();
    let again = admit(&core, &id, TransferAction::Accept, "k2");
    assert!(codes::TRANSFER_ACTION_CONFLICT.is(&again.err().unwrap()));
}

#[test]
fn only_a_pending_transfer_this_account_received_is_admitted() {
    let (_dir, _store, core) = fixture();
    let own = transfer(&core, ME, "peer", 501);
    let sent = admit(&core, &own, TransferAction::Accept, "k1");
    assert!(codes::TRANSFER_TARGET_UNAVAILABLE.is(&sent.err().unwrap()));
    let id = transfer(&core, "other", ME, 502);
    let changed = core.admit_transfer_action("one", &id, "999", TransferAction::Accept, "k2");
    assert!(codes::TRANSFER_TARGET_CHANGED.is(&changed.err().unwrap()));
}

#[test]
fn a_transfer_that_cannot_be_sent_is_refused_before_it_is_claimed() {
    let (_dir, _store, core) = fixture();
    let id = transfer_with(&core, "peer", ME, 501, "<attach>a\tb</attach>");
    let refused = admit(&core, &id, TransferAction::Accept, "k1");
    assert!(codes::TRANSFER_TARGET_UNAVAILABLE.is(&refused.err().unwrap()));
}

#[test]
fn a_transfer_action_cannot_be_cancelled() {
    let (_dir, _store, core) = fixture();
    let id = transfer(&core, "peer", ME, 501);
    let (op, _) = admit(&core, &id, TransferAction::Accept, "k1").unwrap();
    let cancel = core.cancel_operation("one", &op.id);
    assert!(codes::OPERATION_CANNOT_CANCEL.is(&cancel.err().unwrap()));
}
