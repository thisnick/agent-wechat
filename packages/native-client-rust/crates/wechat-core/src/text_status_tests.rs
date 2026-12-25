//! Unit tests for own 24-hour text status: live reads, active-icon checks,
//! idempotent publishing, conflict/uncertain handling, and clearing.
use super::super::sync_projection::encrypted_roundtrip::state;
use super::*;
use crate::text_status_types::{SetOwnTextStatusInput, TextStatusVisibility};
use std::sync::Mutex;
use wechat_protocol::text_status as proto;

type StepFn = Box<dyn FnOnce() -> Result<()> + Send>;

struct FakeStatusUpstream {
    catalog: proto::TextStatusIconCatalog,
    histories: Mutex<Vec<proto::TextStatusEntry>>,
    published: Mutex<Vec<proto::PublishTextStatusInput>>,
    cleared: Mutex<Vec<String>>,
    publish_hook: Mutex<Option<StepFn>>,
}

impl FakeStatusUpstream {
    fn new() -> Self {
        Self {
            catalog: proto::TextStatusIconCatalog {
                groups: vec![
                    proto::TextStatusIconGroup {
                        id: "3".into(),
                        name: "Activities".into(),
                        icons: vec![proto::TextStatusIcon {
                            id: "1011".into(),
                            label: "Coffee".into(),
                            group_id: "3".into(),
                            group_name: "Activities".into(),
                        }],
                    },
                    proto::TextStatusIconGroup {
                        id: "8".into(),
                        name: "More".into(),
                        icons: vec![proto::TextStatusIcon {
                            id: "userdefine".into(),
                            label: "Other".into(),
                            group_id: "8".into(),
                            group_name: "More".into(),
                        }],
                    },
                ],
            },
            histories: Mutex::new(Vec::new()),
            published: Mutex::new(Vec::new()),
            cleared: Mutex::new(Vec::new()),
            publish_hook: Mutex::new(None),
        }
    }

    fn on_publish(&self, hook: impl FnOnce() -> Result<()> + Send + 'static) {
        *self.publish_hook.lock().unwrap() = Some(Box::new(hook));
    }
}

impl crate::upstream::Upstream for Arc<FakeStatusUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn fetch_text_status_icons(
        &self,
        _: &mut AccountState,
        _: Option<u32>,
    ) -> Result<proto::TextStatusIconCatalog> {
        Ok(self.catalog.clone())
    }

    fn fetch_text_status_histories(
        &self,
        _: &mut AccountState,
        limit: u32,
    ) -> Result<Vec<proto::TextStatusEntry>> {
        Ok(self
            .histories
            .lock()
            .unwrap()
            .iter()
            .take(limit as usize)
            .cloned()
            .collect())
    }

    fn publish_text_status(
        &self,
        _: &mut AccountState,
        input: &proto::PublishTextStatusInput,
    ) -> Result<proto::TextStatusEntry> {
        if let Some(hook) = self.publish_hook.lock().unwrap().take() {
            hook()?;
        }
        let mut published = self.published.lock().unwrap();
        published.push(input.clone());
        let id = format!("v2_status_{}", published.len());
        let entry = proto::TextStatusEntry {
            status_id: id,
            icon_id: input.icon_id.clone(),
            icon_label: input.icon_label.clone(),
            text: input.text.clone(),
            visibility: input.visibility.clone(),
            create_time: input.now_unix,
            expire_time: input
                .now_unix
                .saturating_add(proto::TEXT_STATUS_DURATION_SECS),
            background_id: proto::DEFAULT_BACKGROUND_ID.into(),
        };
        self.histories.lock().unwrap().insert(0, entry.clone());
        Ok(entry)
    }

    fn clear_text_status(&self, _: &mut AccountState, status_id: &str) -> Result<()> {
        self.cleared.lock().unwrap().push(status_id.to_owned());
        let mut histories = self.histories.lock().unwrap();
        if let Some(item) = histories.iter_mut().find(|e| e.status_id == status_id) {
            item.expire_time = item.create_time;
        }
        Ok(())
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<FakeStatusUpstream>) {
    let upstream = Arc::new(FakeStatusUpstream::new());
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temp, core, upstream)
}

#[tokio::test]
async fn icons_publish_read_idempotency_and_clear_roundtrip() {
    let (_tmp, core, upstream) = fixture();

    let catalog = core.text_status_icons("one").await.unwrap();
    assert_eq!(catalog.groups.len(), 2);
    assert_eq!(catalog.groups[0].icons[0].label, "Coffee");
    assert!(!catalog.groups[0].icons[0].custom_label_allowed);
    assert!(catalog.groups[1].icons[0].custom_label_allowed);

    // No active status initially.
    assert!(core.own_text_status("one").await.unwrap().status.is_none());

    // Clearing when nothing is active is a no-op.
    let noop_clear = core.clear_own_text_status("one").await.unwrap();
    assert!(!noop_clear.cleared);
    assert_eq!(noop_clear.cleared_status_id, None);
    assert!(upstream.cleared.lock().unwrap().is_empty());

    // Publish with icon catalog label lookup and visible_to audience.
    let input = SetOwnTextStatusInput {
        icon_id: "1011".into(),
        icon_label: None,
        text: "  hello\n\n\nworld  \n".into(),
        visibility: TextStatusVisibility::VisibleTo {
            users: vec!["wxid_friend1".into()],
            label_ids: vec![7],
        },
    };
    let created = core
        .set_own_text_status("one", "key-1", &input)
        .await
        .unwrap();
    assert_eq!(created.status_id, "v2_status_1");
    assert_eq!(created.icon_id, "1011");
    assert_eq!(created.icon_label, "Coffee");
    assert_eq!(created.text, "  hello\n\nworld  ");
    assert_eq!(created.visibility, input.visibility);
    assert_eq!(upstream.published.lock().unwrap().len(), 1);

    // Same key + same payload replays without hitting upstream again.
    let replay = core
        .set_own_text_status("one", "key-1", &input)
        .await
        .unwrap();
    assert_eq!(replay, created);
    assert_eq!(upstream.published.lock().unwrap().len(), 1);

    // Same key + different payload fails with idempotency_conflict.
    let changed = SetOwnTextStatusInput {
        text: "different".into(),
        ..input.clone()
    };
    let conflict = core
        .set_own_text_status("one", "key-1", &changed)
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&conflict), "{conflict:#}");

    // Live read returns active status.
    let live = core.own_text_status("one").await.unwrap();
    assert_eq!(live.status, Some(created.clone()));

    // Clear ends active status and subsequent read returns None.
    let cleared = core.clear_own_text_status("one").await.unwrap();
    assert!(cleared.cleared);
    assert_eq!(cleared.cleared_status_id.as_deref(), Some("v2_status_1"));
    assert!(core.own_text_status("one").await.unwrap().status.is_none());

    // Active status published from another device without an inline icon label
    // resolves its display label from the live icon catalog.
    let now = now_unix_secs();
    upstream.histories.lock().unwrap().insert(
        0,
        proto::TextStatusEntry {
            status_id: "v2_phone_1".into(),
            icon_id: "1011".into(),
            icon_label: String::new(),
            text: "from phone".into(),
            visibility: proto::TextStatusVisibility::OnlyMe,
            create_time: now,
            expire_time: now.saturating_add(proto::TEXT_STATUS_DURATION_SECS),
            background_id: proto::DEFAULT_BACKGROUND_ID.into(),
        },
    );
    let from_phone = core.own_text_status("one").await.unwrap().status.unwrap();
    assert_eq!(from_phone.icon_id, "1011");
    assert_eq!(from_phone.icon_label, "Coffee");
    assert_eq!(from_phone.text, "from phone");
}

#[tokio::test]
async fn validates_android_rules_and_uncertain_vs_rejected_failures() {
    let (_tmp, core, upstream) = fixture();

    // Unknown icon rejected before publish.
    let bad_icon = SetOwnTextStatusInput {
        icon_id: "9999".into(),
        icon_label: None,
        text: "hi".into(),
        visibility: TextStatusVisibility::OnlyMe,
    };
    let err = core
        .set_own_text_status("one", "k-bad-icon", &bad_icon)
        .await
        .unwrap_err();
    assert!(codes::INVALID_TEXT_STATUS.is(&err), "{err:#}");

    // `userdefine` requires a non-empty custom label.
    let missing_custom = SetOwnTextStatusInput {
        icon_id: "userdefine".into(),
        icon_label: None,
        text: "".into(),
        visibility: TextStatusVisibility::OnlyMe,
    };
    let err = core
        .set_own_text_status("one", "k-custom", &missing_custom)
        .await
        .unwrap_err();
    assert!(codes::INVALID_TEXT_STATUS.is(&err), "{err:#}");

    // Own username in visibility list is rejected.
    let self_vis = SetOwnTextStatusInput {
        icon_id: "1011".into(),
        icon_label: None,
        text: "".into(),
        visibility: TextStatusVisibility::VisibleTo {
            users: vec![state().own_username.clone()],
            label_ids: vec![],
        },
    };
    let err = core
        .set_own_text_status("one", "k-self", &self_vis)
        .await
        .unwrap_err();
    assert!(codes::INVALID_TEXT_STATUS.is(&err), "{err:#}");

    // Transport failure mid-flight leaves submitting receipt so retry reports uncertain.
    upstream.on_publish(|| bail!("connection reset mid-reply"));
    let ok_input = SetOwnTextStatusInput {
        icon_id: "1011".into(),
        icon_label: None,
        text: "working".into(),
        visibility: TextStatusVisibility::OnlyMe,
    };
    let err = core
        .set_own_text_status("one", "k-uncertain", &ok_input)
        .await
        .unwrap_err();
    assert!(codes::TEXT_STATUS_UNCERTAIN.is(&err), "{err:#}");
    let retry_err = core
        .set_own_text_status("one", "k-uncertain", &ok_input)
        .await
        .unwrap_err();
    assert!(codes::TEXT_STATUS_UNCERTAIN.is(&retry_err), "{retry_err:#}");
    assert_eq!(upstream.published.lock().unwrap().len(), 0);

    // Definite WeChat service rejection clears submitting receipt so key is not stuck.
    upstream.on_publish(|| {
        proto::decode_clear_text_status_response(
            b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
        )
    });
    let err = core
        .set_own_text_status("one", "k-refused", &ok_input)
        .await
        .unwrap_err();
    assert!(codes::TEXT_STATUS_REJECTED.is(&err), "{err:#}");
    // Subsequent call with the same key succeeds now that upstream accepts.
    let accepted = core
        .set_own_text_status("one", "k-refused", &ok_input)
        .await
        .unwrap();
    assert_eq!(accepted.status_id, "v2_status_1");

    // Pre-submission interruption (NativeRequestNotSubmitted while stopping)
    // must report SERVICE_STOPPING rather than TEXT_STATUS_UNCERTAIN and clear
    // the submitting receipt.
    let stopping_core = core.clone();
    upstream.on_publish(move || {
        stopping_core.stopping.store(true, Ordering::Release);
        Err(anyhow::anyhow!("not sent").context(wechat_protocol::NativeRequestNotSubmitted))
    });
    let err = core
        .set_own_text_status("one", "k-not-sent", &ok_input)
        .await
        .unwrap_err();
    assert!(codes::SERVICE_STOPPING.is(&err), "{err:#}");
    assert!(!codes::TEXT_STATUS_UNCERTAIN.is_in(&err), "{err:#}");
    core.stopping.store(false, Ordering::Release);
    let recovered = core
        .set_own_text_status("one", "k-not-sent", &ok_input)
        .await
        .unwrap();
    assert_eq!(recovered.status_id, "v2_status_2");
}
