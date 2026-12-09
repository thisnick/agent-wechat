use super::*;
use std::sync::Mutex;
use wechat_protocol::protobuf as p;

/// A label server: keeps the account's labels, answers CGIs 635 to 639 in the
/// shapes `wechat_protocol::contact_labels` decodes, and records every CGI it
/// is asked. `lost` makes every request fail as a lost response would;
/// `create_reply_lost` applies a create and then loses its reply.
#[derive(Default)]
struct LabelServer {
    labels: Mutex<Vec<(u32, String)>>,
    calls: Mutex<Vec<u16>>,
    lost: bool,
    refuse: bool,
    list_fails: bool,
    create_reply_lost: bool,
}

fn base(code: i32) -> Vec<u8> {
    p::bytes(1, &p::int32(1, code))
}

fn list_reply(labels: &[(u32, String)]) -> Vec<u8> {
    let mut reply = vec![base(0), p::uint(2, labels.len() as u64)];
    for (id, name) in labels {
        reply.push(p::bytes(
            3,
            &p::message(&[p::bytes(1, name.as_bytes()), p::uint(2, u64::from(*id))]).unwrap(),
        ));
    }
    p::message(&reply).unwrap()
}

impl crate::upstream::Upstream for LabelServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(&self, _: &mut AccountState, request: &ContactRpc) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push(request.cgi);
        if self.lost {
            bail!("response lost");
        }
        if self.list_fails && request.cgi == 639 {
            bail!("list request failed");
        }
        if self.refuse && request.cgi != 639 {
            return Ok(p::message(&[base(-1)]).unwrap());
        }
        let fields = p::decode(&request.body)?;
        let mut labels = self.labels.lock().unwrap();
        let reply = match request.cgi {
            639 => list_reply(&labels),
            635 => {
                let pair = p::decode(p::data(&fields, 3)?)?;
                let name = String::from_utf8(p::data(&pair, 1)?.to_vec())?;
                let id = labels.iter().map(|(id, _)| *id).max().unwrap_or(0) + 1;
                labels.push((id, name.clone()));
                list_reply(&[(id, name)])
            }
            637 => {
                let pair = p::decode(p::data(&fields, 2)?)?;
                let id = u32::try_from(p::scalar(&pair, 2)?)?;
                let name = String::from_utf8(p::data(&pair, 1)?.to_vec())?;
                for label in labels.iter_mut().filter(|label| label.0 == id) {
                    label.1.clone_from(&name);
                }
                p::message(&[base(0)]).unwrap()
            }
            636 => {
                let gone = labels::parse_label_ids(std::str::from_utf8(p::data(&fields, 2)?)?)?;
                labels.retain(|(id, _)| !gone.contains(id));
                p::message(&[base(0)]).unwrap()
            }
            638 => p::message(&[base(0)]).unwrap(),
            other => panic!("unexpected CGI {other}"),
        };
        if self.create_reply_lost && request.cgi == 635 {
            bail!("response lost");
        }
        Ok(reply)
    }
}

fn serve(core: &mut Arc<Core>, server: LabelServer, saved: &[(u32, &str)]) -> Arc<LabelServer> {
    *server.labels.lock().unwrap() = saved
        .iter()
        .map(|(id, name)| (*id, (*name).to_owned()))
        .collect();
    let server = Arc::new(server);
    Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    save_labels(core, saved);
    server
}

fn save_labels(core: &Core, labels: &[(u32, &str)]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let rows: Vec<(u32, String)> = labels
        .iter()
        .map(|(id, name)| (*id, (*name).to_owned()))
        .collect();
    wechat_profile::replace_contact_labels(
        &location,
        &keys,
        &rows,
        &core.write_options("one", "label-test").unwrap(),
    )
    .unwrap();
}

fn saved(core: &Core) -> Vec<(u32, String)> {
    core.profile_reader_owned("one")
        .unwrap()
        .contact_labels()
        .unwrap()
        .into_iter()
        .map(|label| (label.id, label.name))
        .collect()
}

fn version(core: &Core) -> String {
    core.contact_privacy("one", "peer").unwrap()["version"]
        .as_str()
        .unwrap()
        .into()
}

fn set_labels(core: &Core, label_ids: Vec<u32>) -> ContactMutation {
    ContactMutation::SetLabels {
        username: "peer".into(),
        label_ids,
        expected_version: version(core),
    }
}

fn admission_error(core: &Core, action: ContactMutation) -> String {
    match core.admit_contact("one", action, "refused") {
        Ok(_) => panic!("admission is refused"),
        Err(error) => error.to_string(),
    }
}

/// Run an admitted operation as the account worker does, on a blocking thread
/// holding the account lock, and return its execution result.
async fn execute(core: &Arc<Core>, op: &Operation) -> Result<()> {
    let guard = core.lock_account("one").await.unwrap();
    let worker = core.clone();
    let id = op.id.clone();
    tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        worker.execute_contact("one", &id, &mut permit)
    })
    .await
    .unwrap()
}

/// Save `list` as the peer's labels by applying the contact record WeChat
/// sends back: a friend (mask 0xffffffff, flags 3) with field 61.
fn sync_peer_labels(core: &Core, list: &str) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let payload = p::message(&[
        p::bytes(1, &p::bytes(1, b"peer")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 3),
        p::bytes(61, list.as_bytes()),
    ])
    .unwrap();
    let receipt = format!(
        "label-sync-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    core.apply_sync_command(
        "one",
        &wechat_protocol::wire::SyncCommand { id: 2, payload },
        &receipt,
        "live",
    )
    .unwrap();
}

fn calls(server: &LabelServer) -> Vec<u16> {
    server.calls.lock().unwrap().clone()
}

fn operation(core: &Core, op: &Operation) -> Operation {
    core.store
        .contact_mutation("one", &op.id)
        .unwrap()
        .operation
}

#[test]
fn label_edits_are_checked_against_the_saved_list_before_admission() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    serve(
        &mut core,
        LabelServer::default(),
        &[(1, "Work"), (2, "Family")],
    );
    let create = |name: &str| ContactMutation::CreateLabel { name: name.into() };
    let rename = |label_id, name: &str| ContactMutation::RenameLabel {
        label_id,
        name: name.into(),
    };
    let cases = [
        (create(" "), "contact_label_name_empty"),
        (create(&"x".repeat(37)), "contact_label_name_too_long"),
        (create("a,b"), "contact_label_name_invalid_character"),
        (create("工作；"), "contact_label_name_invalid_character"),
        (rename(9, "Office"), "contact_label_not_found"),
        (rename(1, "Family"), "contact_label_name_taken"),
        (rename(1, ""), "contact_label_name_empty"),
        (
            ContactMutation::DeleteLabel { label_id: 9 },
            "contact_label_not_found",
        ),
        (set_labels(&core, vec![1, 9]), "contact_label_not_found"),
        (set_labels(&core, vec![1, 1]), "contact_label_id_repeated"),
        (set_labels(&core, vec![0]), "contact_label_id_invalid"),
        (
            ContactMutation::SetLabels {
                username: "peer".into(),
                label_ids: vec![1],
                expected_version: "stale".into(),
            },
            "stale_contact_privacy",
        ),
    ];
    for (action, code) in cases {
        assert_eq!(admission_error(&core, action), code);
    }
    // 36 UTF-16 units is the limit, not 36 bytes.
    assert!(core
        .admit_contact("one", create(&"标".repeat(36)), "longest")
        .is_ok());
    // Renaming a label to its own name is admitted and sends nothing.
    let (op, _) = core
        .admit_contact("one", rename(1, "Work"), "same-name")
        .unwrap();
    let record = core.store.contact_mutation("one", &op.id).unwrap();
    assert!(core.load_contact_attempt(&record).unwrap().0.rpc.is_none());
    // Creating a saved label's name is admitted: it returns that label.
    assert!(core.admit_contact("one", create("Work"), "taken").is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_rename_and_delete_fetch_the_list_again_and_a_repeated_create_reuses_the_label() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, LabelServer::default(), &[(1, "Work")]);

    let create = ContactMutation::CreateLabel {
        name: "Book club".into(),
    };
    let (op, created) = core
        .admit_contact("one", create.clone(), "create-key")
        .unwrap();
    assert!(created);
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["action"], "create_label");
    assert_eq!(done.result["remoteOutcome"], "accepted");
    assert_eq!(done.result["label"], json!({"id":2,"name":"Book club"}));
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(done.result["reused"], false);
    assert_eq!(done.result["changed"], true);
    // The list is fetched before the create and again after it.
    assert_eq!(calls(&server), [639, 635, 639]);
    assert_eq!(saved(&core), [(1, "Work".into()), (2, "Book club".into())]);
    assert!(core.contact_label_refresh("one").is_none());
    // The same internal key returns the same operation and sends nothing again.
    let (replay, created) = core
        .admit_contact("one", create.clone(), "create-key")
        .unwrap();
    assert!(!created);
    assert_eq!(replay.id, op.id);
    execute(&core, &replay).await.unwrap();
    assert_eq!(calls(&server).len(), 3);
    // Creating the same name again finishes with the existing label after
    // fetching the list, without a second create.
    let (again, created) = core.admit_contact("one", create, "create-again").unwrap();
    assert!(created);
    execute(&core, &again).await.unwrap();
    let reused = operation(&core, &again);
    assert_eq!(reused.state, "succeeded");
    assert_eq!(reused.result["reused"], true);
    assert_eq!(reused.result["changed"], false);
    assert_eq!(reused.result["remoteOutcome"], "not_applicable");
    assert_eq!(reused.result["label"], json!({"id":2,"name":"Book club"}));
    assert_eq!(reused.result["profileProjection"], "complete");
    assert_eq!(calls(&server), [639, 635, 639, 639]);
    assert_eq!(saved(&core), [(1, "Work".into()), (2, "Book club".into())]);
    assert!(core.contact_label_refresh("one").is_none());

    // Renaming a label to its current name sends nothing.
    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::RenameLabel {
                label_id: 2,
                name: "Book club".into(),
            },
            "same-name-key",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["changed"], false);
    assert_eq!(done.result["remoteOutcome"], "not_applicable");
    assert_eq!(calls(&server).len(), 4);
    assert!(core.contact_label_refresh("one").is_none());

    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::RenameLabel {
                label_id: 2,
                name: "Readers".into(),
            },
            "rename-key",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.result["label"], json!({"id":2,"name":"Readers"}));
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(saved(&core), [(1, "Work".into()), (2, "Readers".into())]);

    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::DeleteLabel { label_id: 1 },
            "delete-key",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.result["labelId"], 1);
    assert_eq!(done.result["profileProjection"], "complete");
    // Unlike the official client, the list is fetched again after a delete.
    assert_eq!(calls(&server), [639, 635, 639, 639, 637, 639, 636, 639]);
    assert_eq!(saved(&core), [(2, "Readers".into())]);
    // Deleting it again is refused: the label is gone.
    assert_eq!(
        admission_error(&core, ContactMutation::DeleteLabel { label_id: 1 }),
        "contact_label_not_found"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setting_a_contacts_labels_waits_for_contact_sync_and_writes_nothing() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer::default(),
        &[(1, "Work"), (2, "Family")],
    );
    let before = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    let (op, _) = core
        .admit_contact("one", set_labels(&core, vec![2, 1]), "set-key")
        .unwrap();
    let record = core.store.contact_mutation("one", &op.id).unwrap();
    let rpc = core.load_contact_attempt(&record).unwrap().0.rpc.unwrap();
    assert_eq!(rpc.cgi, 638);
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["labelIds"], json!([2, 1]));
    assert_eq!(done.result["peerId"], "peer");
    assert_eq!(done.result["profileProjection"], "via_contact_sync");
    assert_eq!(done.result["changed"], true);
    // Only the 638 request: no list fetch, and the contact row is unchanged
    // until WeChat sends the contact back.
    assert_eq!(*server.calls.lock().unwrap(), [638]);
    let after = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    assert_eq!(after.raw_fields, before.raw_fields);
    assert!(core.contact_label_refresh("one").is_none());
    // Once WeChat sends the contact back, the same set is sent again, since
    // the saved copy can lag a change made on the phone, but it is reported
    // as unchanged: compared as a set, without IDs the label list lacks,
    // which a contact read leaves out too.
    sync_peer_labels(&core, "1,2,9");
    let (op, _) = core
        .admit_contact("one", set_labels(&core, vec![2, 1]), "same-set-key")
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["remoteOutcome"], "accepted");
    assert_eq!(done.result["changed"], false);
    assert_eq!(calls(&server), [638, 638]);
    // Clearing sends an empty set.
    let (op, _) = core
        .admit_contact("one", set_labels(&core, vec![]), "clear-key")
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.result["labelIds"], json!([]));
    assert_eq!(done.result["changed"], true);
    assert_eq!(calls(&server), [638, 638, 638]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_needs_review_and_is_never_sent_again() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer {
            lost: true,
            ..Default::default()
        },
        &[(1, "Work")],
    );
    let action = ContactMutation::RenameLabel {
        label_id: 1,
        name: "Office".into(),
    };
    let (op, _) = core
        .admit_contact("one", action.clone(), "lost-key")
        .unwrap();
    assert!(execute(&core, &op).await.is_err());
    // What the worker does with the error.
    core.hold_contact("one", &op.id, None).unwrap();
    let held = operation(&core, &op);
    assert_eq!(held.state, "needs_review");
    assert_eq!(held.result["code"], "contact_operation_interrupted");
    let (replay, created) = core.admit_contact("one", action, "lost-key").unwrap();
    assert!(!created);
    assert_eq!(replay.state, "needs_review");
    execute(&core, &replay).await.unwrap();
    core.repair_contact_mutations("one").unwrap();
    assert_eq!(calls(&server), [637]);
    assert_eq!(operation(&core, &op).state, "needs_review");
    // The saved list may be behind WeChat now: a fetch is queued for the tick.
    assert!(core.contact_label_refresh("one").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_retried_after_a_lost_reply_reuses_the_label_wechat_made() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer {
            create_reply_lost: true,
            ..Default::default()
        },
        &[(1, "Work")],
    );
    let create = ContactMutation::CreateLabel {
        name: "Book club".into(),
    };
    let (op, _) = core.admit_contact("one", create.clone(), "first").unwrap();
    assert!(execute(&core, &op).await.is_err());
    core.hold_contact("one", &op.id, None).unwrap();
    assert_eq!(operation(&core, &op).state, "needs_review");
    // WeChat made the label, but the saved list doesn't show it.
    assert_eq!(saved(&core), [(1, "Work".into())]);
    // The client's retry is a new operation: it finds the label in the list
    // fetched before sending and finishes with it, without creating another.
    let (retry, created) = core.admit_contact("one", create, "retry").unwrap();
    assert!(created);
    execute(&core, &retry).await.unwrap();
    let done = operation(&core, &retry);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["reused"], true);
    assert_eq!(done.result["label"], json!({"id":2,"name":"Book club"}));
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(calls(&server), [639, 635, 639]);
    assert_eq!(server.labels.lock().unwrap().len(), 2);
    assert_eq!(saved(&core), [(1, "Work".into()), (2, "Book club".into())]);
    // The first operation still needs review: it is never sent again.
    assert_eq!(operation(&core, &op).state, "needs_review");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_whose_list_fetch_fails_is_not_sent() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer {
            list_fails: true,
            ..Default::default()
        },
        &[(1, "Work")],
    );
    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::CreateLabel {
                name: "Book club".into(),
            },
            "create-key",
        )
        .unwrap();
    let error = execute(&core, &op).await.unwrap_err();
    // What the worker does with the error: nothing was sent, so it failed.
    core.hold_contact("one", &op.id, privacy_hold_code(&error))
        .unwrap();
    let failed = operation(&core, &op);
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.result["remoteOutcome"], "not_attempted");
    assert_eq!(calls(&server), [639]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_creates_of_one_name_make_one_label() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, LabelServer::default(), &[(1, "Work")]);
    let contacts = core.contact_account("one");
    // Label edits take no key: each call is its own operation.
    let (first, second) = tokio::join!(
        contacts.create_label("Book club".into()),
        contacts.create_label("Book club".into())
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_ne!(first.id, second.id);
    // Contact mutations run one at a time; this waits for both to finish.
    drop(core.lock_operation("one", "group_recall").await.unwrap());
    let results = [operation(&core, &first), operation(&core, &second)];
    for done in &results {
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["label"], json!({"id":2,"name":"Book club"}));
    }
    let mut reused: Vec<bool> = results
        .iter()
        .map(|done| done.result["reused"].as_bool().unwrap())
        .collect();
    reused.sort_unstable();
    assert_eq!(reused, [false, true]);
    assert_eq!(calls(&server), [639, 635, 639, 639]);
    assert_eq!(saved(&core), [(1, "Work".into()), (2, "Book club".into())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_edit_fails_without_fetching_the_list() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer {
            refuse: true,
            ..Default::default()
        },
        &[(1, "Work")],
    );
    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::DeleteLabel { label_id: 1 },
            "refused-key",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "failed");
    assert_eq!(done.result["remoteOutcome"], "rejected");
    assert_eq!(done.result["serviceCode"], -1);
    assert_eq!(*server.calls.lock().unwrap(), [636]);
    assert_eq!(saved(&core), [(1, "Work".into())]);
    // The list is fetched on the account's tick, not right away.
    assert!(core.contact_label_refresh("one").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_label_removed_after_admission_is_not_sent() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, LabelServer::default(), &[(1, "Work")]);
    let (op, _) = core
        .admit_contact("one", set_labels(&core, vec![1]), "recheck-key")
        .unwrap();
    // Deleted on another device and fetched before this edit runs.
    save_labels(&core, &[]);
    let error = execute(&core, &op).await.unwrap_err();
    assert_eq!(error.to_string(), "contact_label_not_found");
    // What the worker does with the error: the operation says why.
    core.hold_contact("one", &op.id, privacy_hold_code(&error))
        .unwrap();
    let failed = operation(&core, &op);
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.result["code"], "contact_label_not_found");
    assert!(server.calls.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_list_fetch_after_an_edit_is_queued() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        LabelServer {
            list_fails: true,
            ..Default::default()
        },
        &[(1, "Work")],
    );
    let (op, _) = core
        .admit_contact(
            "one",
            ContactMutation::RenameLabel {
                label_id: 1,
                name: "Office".into(),
            },
            "rename-key",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    let done = operation(&core, &op);
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["remoteOutcome"], "accepted");
    assert_eq!(done.result["profileProjection"], "awaiting_label_refresh");
    assert_eq!(*server.calls.lock().unwrap(), [637, 639]);
    assert_eq!(saved(&core), [(1, "Work".into())]);
    assert!(core.contact_label_refresh("one").is_some());
}

#[tokio::test]
async fn contact_updates_take_labels_alone() {
    let (_temp, core) = super::super::super::groups::tests::fixture();
    let update = |privacy, remark, label_ids| ContactUpdate {
        privacy,
        remark,
        label_ids,
        starred: None,
        blocked: None,
        expected_version: "v".into(),
    };
    let cases = [
        (
            update(None, Some(Some("x".into())), Some(vec![1])),
            "one_contact_change_per_request",
        ),
        (
            update(Some(ContactPrivacySettings::default()), None, Some(vec![])),
            "one_contact_change_per_request",
        ),
        (
            update(None, None, Some(vec![3, 3])),
            "contact_label_id_repeated",
        ),
    ];
    for (case, code) in cases {
        assert_eq!(
            core.contact_account("one")
                .update("k", "peer", case)
                .await
                .unwrap_err()
                .to_string(),
            code
        );
    }
}
