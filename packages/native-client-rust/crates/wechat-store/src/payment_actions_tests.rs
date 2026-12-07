use super::*;

fn fixture() -> (tempfile::TempDir, Store) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Store::open(&temporary.path().join("data")).unwrap();
    store.create_account("a").unwrap();
    store.put_runtime("a", "desired", b"connected").unwrap();
    store
        .put_runtime("a", "validated-generation", b"owner")
        .unwrap();
    store.save_accepted_authorization("a", b"cipher").unwrap();
    (temporary, store)
}
fn op(id: &str, action: &str, state: &str) -> Operation {
    Operation {
        id: id.into(),
        account_id: "a".into(),
        kind: TRANSFER_ACTION.into(),
        state: state.into(),
        result: serde_json::json!({"messageId":"msg-synthetic","transferId":"t1","action":action,"status":"pending","remoteOutcome":"not_attempted"}),
        created_at: "2026-12-07T00:00:00Z".into(),
        updated_at: "2026-12-07T00:00:00Z".into(),
    }
}
fn create(store: &Store, op: &Operation, key: &str) -> Result<(StoredPaymentAction, bool)> {
    let phase = if op.state == "failed" {
        PaymentPhase::Failed
    } else {
        PaymentPhase::Queued
    };
    store.create_payment_action(
        op,
        phase,
        key,
        &digest(&format!("request:{key}:{}", op.result["action"])),
        &digest("target:t1"),
        b"sealed-synthetic-request",
    )
}
fn claim(store: &Store, id: &str) -> bool {
    store
        .claim_payment_action("a", id, b"cipher", None, "owner")
        .unwrap()
}

#[test]
fn a_transfer_has_one_claim_until_a_refusal_releases_it() {
    let (_dir, store) = fixture();
    let (first, created) = create(&store, &op("op1", "accept", "queued"), "k1").unwrap();
    assert!(created && first.phase == PaymentPhase::Queued);
    // The same key returns the same operation.
    let (again, created) = create(&store, &op("op1b", "accept", "queued"), "k1").unwrap();
    assert!(!created && again.operation.id == "op1");
    // Another action on the held transfer conflicts.
    let refuse = create(&store, &op("op2", "refuse", "queued"), "k2");
    assert!(codes::TRANSFER_ACTION_CONFLICT.is(&refuse.err().unwrap()));
    assert!(claim(&store, "op1"));
    assert!(!claim(&store, "op1"));
    let mut done = store.payment_action("a", "op1").unwrap().operation;
    done.state = "failed".into();
    done.result["remoteOutcome"] = serde_json::json!("rejected");
    store
        .save_payment_action_progress(&done, PaymentPhase::Failed, true)
        .unwrap();
    // A refused action frees the transfer.
    assert!(
        create(&store, &op("op3", "refuse", "queued"), "k3")
            .unwrap()
            .1
    );
}

#[test]
fn a_lost_reply_holds_the_transfer() {
    let (_dir, store) = fixture();
    create(&store, &op("op1", "accept", "queued"), "k1").unwrap();
    assert!(claim(&store, "op1"));
    let mut lost = store.payment_action("a", "op1").unwrap().operation;
    lost.state = "needs_review".into();
    store
        .save_payment_action_progress(&lost, PaymentPhase::NeedsReview, false)
        .unwrap();
    assert!(store
        .save_payment_action_progress(&lost, PaymentPhase::NeedsReview, true)
        .is_err());
    let again = create(&store, &op("op2", "accept", "queued"), "k2");
    assert!(codes::TRANSFER_ACTION_CONFLICT.is(&again.err().unwrap()));
    // A later status query can settle it.
    lost.state = "succeeded".into();
    store
        .save_payment_action_progress(&lost, PaymentPhase::Succeeded, false)
        .unwrap();
    assert!(store
        .save_payment_action_progress(&lost, PaymentPhase::Failed, true)
        .is_err());
}

#[test]
fn a_restart_fails_unsent_actions_and_holds_sent_ones() {
    let (_dir, store) = fixture();
    create(&store, &op("sent", "accept", "queued"), "k1").unwrap();
    assert!(claim(&store, "sent"));
    let mut other = op("unsent", "refuse", "queued");
    other.result["transferId"] = serde_json::json!("t2");
    store
        .create_payment_action(
            &other,
            PaymentPhase::Queued,
            "k2",
            &digest("request:k2"),
            &digest("target:t2"),
            b"sealed-synthetic-request",
        )
        .unwrap();
    assert_eq!(store.recover_payment_actions("a").unwrap(), 2);
    let sent = store.payment_action("a", "sent").unwrap();
    assert_eq!(
        (sent.phase, sent.operation.state.as_str()),
        (PaymentPhase::NeedsReview, "needs_review")
    );
    let unsent = store.payment_action("a", "unsent").unwrap();
    assert_eq!(unsent.phase, PaymentPhase::Failed);
    // The unsent action's transfer is free again; the sent one's is not.
    let mut retry = op("retry", "refuse", "queued");
    retry.result["transferId"] = serde_json::json!("t2");
    assert!(
        store
            .create_payment_action(
                &retry,
                PaymentPhase::Queued,
                "k3",
                &digest("request:k3"),
                &digest("target:t2"),
                b"sealed-synthetic-request",
            )
            .unwrap()
            .1
    );
    assert!(create(&store, &op("again", "accept", "queued"), "k4").is_err());
}

#[test]
fn a_claim_needs_the_same_sign_in() {
    let (_dir, store) = fixture();
    create(&store, &op("op1", "accept", "queued"), "k1").unwrap();
    let changed = store.claim_payment_action("a", "op1", b"other", None, "owner");
    assert!(codes::AUTHORIZATION_GENERATION_CHANGED.is(&changed.err().unwrap()));
    assert_eq!(
        store.payment_action("a", "op1").unwrap().phase,
        PaymentPhase::Queued
    );
}

#[test]
fn an_action_admitted_as_failed_holds_no_claim() {
    let (_dir, store) = fixture();
    let (failed, created) = create(&store, &op("op1", "accept", "failed"), "k1").unwrap();
    assert!(created && failed.phase == PaymentPhase::Failed);
    assert!(
        create(&store, &op("op2", "accept", "queued"), "k2")
            .unwrap()
            .1
    );
    let reused = store.payment_action_by_key("a", "k1", &digest("other"));
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&reused.err().unwrap()));
}
