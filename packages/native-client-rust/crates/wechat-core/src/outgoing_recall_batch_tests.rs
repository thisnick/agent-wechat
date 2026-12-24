use super::super::tests::{fixture, NOW};
use super::*;

fn own_message(core: &Core, chat: &str, server: u64) -> RecallTarget {
    own_message_sent_at(core, chat, server, 100)
}

fn own_message_sent_at(core: &Core, chat: &str, server: u64, sent: u32) -> RecallTarget {
    let source = core
        .project_accepted_text(
            "one",
            chat,
            "Synthetic own text",
            sent.into(),
            &server.to_string(),
            &format!("send-{server}"),
        )
        .unwrap();
    RecallTarget {
        message_id: crate::message_id(&source).unwrap(),
        server_id: server.to_string(),
    }
}

fn reply(service_code: i32) -> Option<MessageRecallReply> {
    Some(MessageRecallReply {
        service_code,
        accepted: service_code == 0,
    })
}

#[test]
fn every_message_keeps_its_own_result_and_one_request_is_sent() {
    let (_temporary, store, core, _) = fixture();
    let targets: Vec<_> = (11..15).map(|id| own_message(&core, "peer", id)).collect();
    let (admitted, created) = core
        .admit_message_recalls("one", &targets, "batch", NOW)
        .unwrap();
    assert_eq!(created.len(), 4);
    for (operation, target) in admitted.iter().zip(&targets) {
        assert_eq!(operation.result["messageId"], target.message_id);
        assert_eq!(operation.result["serverId"], target.server_id);
    }
    let mut calls = 0;
    let done = core
        .execute_recalls(
            "one",
            &created,
            || NOW,
            |_, requests| {
                calls += 1;
                let batch = batch_request(requests).unwrap();
                assert_eq!(batch.peer_username, "peer");
                assert_eq!(batch.server_ids, ["11", "12", "13", "14"]);
                batch.validate().unwrap();
                for id in &created {
                    assert_eq!(store.message_recall("one", id).unwrap().phase, "submitting");
                }
                Ok(vec![reply(0), reply(-13), None, reply(0)])
            },
        )
        .unwrap();
    assert_eq!(calls, 1);
    let outcomes: Vec<_> = done
        .iter()
        .map(|op| (op.state.as_str(), op.result["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("succeeded", "recalled"),
            ("failed", "not_eligible"),
            ("needs_review", "needs_review"),
            ("succeeded", "recalled"),
        ]
    );
    assert_eq!(done[1].result["serviceCode"], -13);
    // Only the accepted messages changed in the saved chat.
    let recalled: Vec<_> = targets
        .iter()
        .map(|target| {
            core.message("one", &target.message_id).unwrap()["body"]
                == crate::recalls::RECALLED_BODY
        })
        .collect();
    assert_eq!(recalled, [true, false, false, true]);
    // The same request again returns the same operations and sends nothing,
    // and so does a single recall of one of them.
    let (again, created) = core
        .admit_message_recalls("one", &targets, "batch", NOW)
        .unwrap();
    assert!(created.is_empty());
    let ids = |operations: &[Operation]| {
        operations
            .iter()
            .map(|op| op.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&again), ids(&done));
    let (single, created) = core
        .admit_message_recall("one", &targets[2].message_id, "13", "single", NOW)
        .unwrap();
    assert!(!created);
    assert_eq!(single.id, done[2].id);
    core.execute_recalls(
        "one",
        &ids(&done),
        || NOW,
        |_, _| panic!("must not submit again"),
    )
    .unwrap();
}

#[test]
fn a_lost_or_short_reply_leaves_the_whole_batch_for_review() {
    let (_temporary, store, core, _) = fixture();
    let targets: Vec<_> = (11..15).map(|id| own_message(&core, "peer", id)).collect();
    for (pair, answer) in [(0, None), (2, Some(vec![reply(0)]))] {
        let (_, created) = core
            .admit_message_recalls("one", &targets[pair..pair + 2], &format!("key-{pair}"), NOW)
            .unwrap();
        let done = core
            .execute_recalls(
                "one",
                &created,
                || NOW,
                |_, _| answer.context("synthetic connection loss"),
            )
            .unwrap();
        assert!(done.iter().all(|op| op.state == "needs_review"));
    }
    assert_eq!(store.pending_message_recalls("one").unwrap(), 4);
}

#[test]
fn one_bad_target_recalls_nothing() {
    let (_temporary, store, core, _) = fixture();
    let first = own_message(&core, "peer", 11);
    let second = own_message(&core, "peer", 12);
    let elsewhere = own_message(&core, "other", 13);
    let admit = |targets: &[RecallTarget]| {
        core.admit_message_recalls("one", targets, "key", NOW)
            .map(|_| ())
            .unwrap_err()
    };
    let changed = RecallTarget {
        server_id: "99".into(),
        ..second.clone()
    };
    assert!(codes::RECALL_TARGET_CHANGED.is(&admit(&[first.clone(), changed])));
    assert!(codes::RECALL_BATCH_MIXED_CHATS.is(&admit(&[first.clone(), elsewhere])));
    let zero = RecallTarget {
        server_id: "0".into(),
        ..second.clone()
    };
    for targets in [vec![], vec![first.clone(), first.clone()], vec![zero]] {
        assert!(codes::INVALID_RECALL_REQUEST.is(&admit(&targets)));
    }
    assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
    // A refused batch does not use up its key; an admitted one does.
    let both = [first.clone(), second.clone()];
    let (_, created) = core
        .admit_message_recalls("one", &both, "key", NOW)
        .unwrap();
    assert_eq!(created.len(), 2);
    for reused in [vec![first.clone()], vec![second, first]] {
        assert!(codes::IDEMPOTENCY_CONFLICT.is(&admit(&reused)));
    }
}

#[test]
fn an_old_message_refuses_the_whole_batch() {
    let (_temporary, store, core, _) = fixture();
    let days_later: u32 = 100 + 4 * 86_400;
    let targets = [
        own_message_sent_at(&core, "peer", 11, days_later),
        own_message(&core, "peer", 12),
        own_message(&core, "peer", 13),
    ];
    let error = core
        .admit_message_recalls("one", &targets, "key", i64::from(days_later) + 10)
        .unwrap_err();
    assert!(codes::RECALL_WINDOW_EXPIRED.is(&error));
    let late = error.downcast::<RecallsExpired>().unwrap().messages;
    assert_eq!(late.len(), 2);
    for (late, target) in late.iter().zip(&targets[1..]) {
        assert_eq!(late.message_id, target.message_id);
        assert_eq!(late.limit, RecallLimit::TwoMinutes);
    }
    assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
    let (_, created) = core
        .admit_message_recalls("one", &targets[..1], "key", i64::from(days_later) + 10)
        .unwrap();
    assert_eq!(created.len(), 1);
}

#[test]
fn a_message_that_expires_in_the_queue_is_left_out_of_the_request() {
    let (_temporary, _store, core, _) = fixture();
    let targets = [
        own_message(&core, "peer", 11),
        own_message_sent_at(&core, "peer", 12, 110),
    ];
    let (_, created) = core
        .admit_message_recalls("one", &targets, "key", NOW)
        .unwrap();
    let done = core
        .execute_recalls(
            "one",
            &created,
            || 100 + 121,
            |_, requests| {
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].server_id, "12");
                Ok(vec![reply(0)])
            },
        )
        .unwrap();
    assert_eq!(done[0].state, "failed");
    assert_eq!(done[0].result["status"], "not_eligible");
    assert_eq!(done[0].result["code"], "recall_window_expired");
    assert_eq!(done[0].result["reason"], "within_2_minutes");
    assert_eq!(done[1].result["status"], "recalled");
}

// The clock moves past the first message's limit after it was checked, while the
// second one is read.
#[test]
fn a_message_that_expires_while_the_others_are_checked_is_left_out() {
    let (_temporary, _store, core, _) = fixture();
    let targets = [
        own_message(&core, "peer", 11),
        own_message_sent_at(&core, "peer", 12, 110),
    ];
    let (_, created) = core
        .admit_message_recalls("one", &targets, "key", NOW)
        .unwrap();
    let clock = std::cell::Cell::new(100 + 120);
    let now = || clock.replace(100 + 121);
    let done = core
        .execute_recalls("one", &created, now, |_, requests| {
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].server_id, "12");
            Ok(vec![reply(0)])
        })
        .unwrap();
    assert_eq!(done[0].state, "failed");
    assert_eq!(done[0].result["code"], "recall_window_expired");
    assert_eq!(done[0].result["reason"], "within_2_minutes");
    assert_eq!(done[0].result["remoteOutcome"], "not_attempted");
    assert_eq!(done[1].result["status"], "recalled");
}

// Opening every database of the profile for each message would keep the account
// locked for a large batch.
#[test]
fn a_batch_opens_no_profile_reader_per_message() {
    let (_temporary, _store, core, _) = fixture();
    let targets: Vec<_> = (11..16).map(|id| own_message(&core, "peer", id)).collect();
    let opens = || {
        core.profile_snapshot_opens
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let before = opens();
    let (_, created) = core
        .admit_message_recalls("one", &targets, "key", NOW)
        .unwrap();
    assert_eq!(opens(), before);
    core.execute_recalls(
        "one",
        &created,
        || NOW,
        |_, _| {
            assert_eq!(opens(), before);
            // Accepted and refused ones finish without a copy.
            Ok(vec![reply(0), reply(0), reply(0), reply(1), reply(0)])
        },
    )
    .unwrap();
    assert_eq!(opens(), before);
    // The same request again reads what became of each.
    let (again, created) = core
        .admit_message_recalls("one", &targets, "key", NOW)
        .unwrap();
    assert!(created.is_empty());
    let recalled = again.iter().filter(|op| op.state == "succeeded").count();
    assert_eq!(recalled, 4);
    assert_eq!(opens(), before);
}

#[test]
fn a_refused_batch_leaves_its_key_free_when_a_message_has_a_recall_already() {
    let (_temporary, _store, core, _) = fixture();
    let first = own_message(&core, "peer", 11);
    let second = own_message(&core, "peer", 12);
    let elsewhere = own_message(&core, "other", 13);
    let (prior, _) = core
        .admit_message_recall("one", &first.message_id, "11", "single", NOW)
        .unwrap();
    let refused = core.admit_message_recalls("one", &[first.clone(), elsewhere], "key", NOW);
    assert!(codes::RECALL_BATCH_MIXED_CHATS.is(&refused.unwrap_err()));
    let both = [first, second];
    let (admitted, created) = core
        .admit_message_recalls("one", &both, "key", NOW)
        .unwrap();
    assert_eq!(admitted[0].id, prior.id);
    assert_eq!(created, [admitted[1].id.clone()]);
    let (again, created) = core
        .admit_message_recalls("one", &both, "key", NOW)
        .unwrap();
    assert_eq!(again[0].id, prior.id);
    assert!(created.is_empty());
}

#[test]
fn a_logout_before_submission_sends_no_part_of_the_batch() {
    let (_temporary, store, core, _) = fixture();
    let targets: Vec<_> = (11..13).map(|id| own_message(&core, "peer", id)).collect();
    let (_, created) = core
        .admit_message_recalls("one", &targets, "batch", NOW)
        .unwrap();
    let mut ready = Vec::new();
    let mut expected = Vec::new();
    for id in &created {
        let Ok((recall, _, cipher)) = core.preflight_recall("one", id, NOW).unwrap() else {
            panic!("the recall is not ready");
        };
        ready.push(recall);
        expected = cipher;
    }
    store.put_runtime("one", "logged-out", b"1").unwrap();
    let (submitted, unsent) = core.claim_ready_recalls("one", ready, &expected).unwrap();
    assert!(submitted.is_empty());
    assert_eq!(unsent.len(), 2);
    assert!(unsent
        .iter()
        .all(|op| op.state == "failed" && op.result["code"] == "authorization_generation_changed"));
}

#[test]
fn a_message_recalled_meanwhile_is_left_out_of_the_request() {
    let (_temporary, _store, core, _) = fixture();
    let targets: Vec<_> = (11..13).map(|id| own_message(&core, "peer", id)).collect();
    let (_, created) = core
        .admit_message_recalls("one", &targets, "batch", NOW)
        .unwrap();
    core.apply_confirmed_recall("one", "peer", "11", None, "sync", "synthetic")
        .unwrap();
    let done = core
        .execute_recalls(
            "one",
            &created,
            || NOW,
            |_, requests| {
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].server_id, "12");
                Ok(vec![reply(0)])
            },
        )
        .unwrap();
    assert_eq!(done[0].result["status"], "already_recalled");
    assert_eq!(done[1].result["status"], "recalled");
}
