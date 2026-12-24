use super::super::*;
use std::sync::Mutex as StdMutex;
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::{unix_time, TextSendResult};

/// Accepts every text, and records the message time it had and the time then.
#[derive(Default)]
struct Texts(StdMutex<Vec<(u32, u32)>>);

impl crate::upstream::Upstream for Texts {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn send_text(
        &self,
        _: &mut AccountState,
        _: &str,
        _: &str,
        created_at: u32,
        _: u32,
    ) -> Result<TextSendResult> {
        let mut sent = self.0.lock().unwrap();
        sent.push((created_at, unix_time()?));
        Ok(TextSendResult {
            accepted: true,
            outer_code: 0,
            item_code: Some(0),
            server_message_id: Some((95_000 + sent.len()).to_string()),
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
}

fn account(upstream: Arc<Texts>) -> (tempfile::TempDir, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    core.create_account("one").unwrap();
    let mut state = crate::runtime::tests::state();
    state.database_password = vec![7; 32];
    state.key_info = vec![8; 32];
    state.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(&[1; 16])),
        p::bytes(2, &p::buffer(&[2; 16])),
    ])
    .unwrap();
    core.test_managed_profile("one", &state).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temp, core)
}

fn create_time(core: &Core, id: &str) -> i64 {
    let id = crate::source_message_id(id).unwrap();
    let reader = core.profile_reader("one").unwrap();
    reader.message(&id, None).unwrap().create_time
}

/// Twelve quick steps: planned times would run ahead of the clock.
#[tokio::test]
async fn each_forwarded_text_has_the_time_its_step_was_sent() {
    let texts = Arc::new(Texts::default());
    let (_temp, core) = account(texts.clone());
    let ids = (0..12)
        .map(|n| {
            let (text, server) = (format!("text {n}"), (80_000 + n).to_string());
            let time = 1_700_000_000 + n;
            let row = core
                .project_accepted_text("one", "source", &text, time, &server, &server)
                .unwrap();
            crate::message_id(&row).unwrap()
        })
        .collect();
    let request = MessageForwardRequest {
        destination: "peer".into(),
        message_ids: ids,
        source_thread_id: Some("source".into()),
        mode: MessageForwardMode::Separate,
        title: None,
        note: None,
    };
    let started = unix_time().unwrap();
    let forward = core.forward_messages("one", "times", request).await;
    let id = forward.unwrap().id;
    let done = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let operation = core.store.operation("one", &id).unwrap();
            if !matches!(operation.state.as_str(), "queued" | "running") {
                break operation;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(done.state, "succeeded", "{done:?}");
    let sent = texts.0.lock().unwrap().clone();
    let items = done.result["items"].as_array().unwrap();
    assert_eq!((sent.len(), items.len()), (12, 12));
    for ((created_at, clock), item) in sent.into_iter().zip(items) {
        assert!((started..=clock).contains(&created_at), "{created_at}");
        let row = item["localMessageId"].as_str().unwrap();
        assert_eq!(create_time(&core, row), i64::from(created_at));
    }
}

/// A step sent long after it was planned, whose row is written later.
#[test]
fn a_saved_receipt_gives_the_row_its_time() {
    let (_temp, core) = account(Arc::default());
    let step = ForwardStepPlan {
        index: 0,
        kind: "message".into(),
        source_message_ids: vec!["m0".into()],
        client_id: "1".into(),
        payload: ForwardStepPayload::Text {
            text: "after a slow video".into(),
            created_at: 1_700_000_000,
            client_id_num: 1,
        },
    };
    // A receipt of an older version has no time of its own.
    let old = r#"{"state":"accepted","server_id":"1","projected_externally":false}"#;
    let new = r#"{"state":"accepted","server_id":"2","projected_externally":false,
                  "sent_at":1700000600}"#;
    for (receipt, time) in [(old, 1_700_000_000), (new, 1_700_000_600)] {
        let receipt: ForwardStepReceipt = serde_json::from_str(receipt).unwrap();
        let server = receipt.server_id.unwrap();
        let row =
            core.project_forward_step("one", &server, "peer", &step, &server, receipt.sent_at);
        assert_eq!(create_time(&core, &row.unwrap()), time);
    }
}

/// A text queued while the account was disconnected, and sent after it
/// reconnected.
#[tokio::test]
async fn a_queued_text_gets_the_time_it_is_sent() {
    const QUEUED: u32 = 1_700_000_000;
    let texts = Arc::new(Texts::default());
    let (_temp, core) = account(texts.clone());
    let payload = json!({
        "thread_id": "peer", "text": "waited", "created_at": QUEUED, "client_id": 7,
    });
    let sealed = core
        .vault
        .seal("one", "send-payload", payload.to_string().as_bytes())
        .unwrap();
    let (queued, _) = core
        .store
        .create_send("one", "waited", "peer", "hash", &sealed, "7")
        .unwrap();

    core.perform_send("one", &queued.id).await.unwrap();

    let sent = core.store.send("one", &queued.id).unwrap();
    assert_eq!(sent.state, "accepted");
    let (created_at, clock) = texts.0.lock().unwrap()[0];
    assert!(created_at > QUEUED && created_at <= clock, "{created_at}");
    let kept = core.store.send_payload("one", &queued.id).unwrap();
    let kept = core
        .vault
        .open_record("one", "send-payload", &kept)
        .unwrap();
    let kept: Value = serde_json::from_slice(&kept).unwrap();
    assert_eq!(kept["created_at"], created_at);
    let server = sent.server_id.unwrap();
    let reader = core.profile_reader("one").unwrap();
    let row = reader
        .messages_by_server_id("peer", &server, None)
        .unwrap()
        .remove(0);
    assert_eq!(row.create_time, i64::from(created_at));
    core.check_recall_window("one", &row, i64::from(clock))
        .unwrap();
}
