use super::*;
use wechat_protocol::{protobuf as p, wire::SyncCommand};

/// A pushed ModContact for "peer" (a friend) with a label list in field 61
/// and, with `version`, a field 89 control naming field 61.
fn push(list: &str, version: Option<u64>) -> SyncCommand {
    push_record(Some(list), version)
}

/// The same record with field 61 left out entirely when `list` is `None`.
fn push_record(list: Option<&str>, version: Option<u64>) -> SyncCommand {
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, b"peer")),
        p::bytes(2, &p::bytes(1, b"Peer nickname")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 3),
    ];
    if let Some(list) = list {
        fields.push(p::bytes(61, list.as_bytes()));
    }
    if let Some(version) = version {
        let control = p::message(&[
            p::uint(1, 1),
            p::uint(2, version),
            p::uint(3, 1),
            p::bytes(4, &p::uint(1, 61)),
        ])
        .unwrap();
        fields.push(p::bytes(
            89,
            &p::message(&[p::uint(1, 1), p::bytes(2, &control)]).unwrap(),
        ));
    }
    SyncCommand {
        id: 2,
        payload: p::message(&fields).unwrap(),
    }
}

/// Answers the label list request with a reply written out by hand in the
/// Linux 4.1.13.26 layout: {1: {1: 0}, 2: 2, 3: {1: "b", 2: 2}, 3: {1: "a2", 2: 1}}.
struct LabelList;
impl crate::upstream::Upstream for LabelList {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        assert_eq!(request.cgi, 639);
        Ok(b"\x0a\x02\x08\x00\x10\x02\x1a\x05\x0a\x01b\x10\x02\x1a\x06\x0a\x02a2\x10\x01".to_vec())
    }
}

fn saved_list(core: &Core) -> Option<String> {
    let contact = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    wechat_profile::contact_label_list(&contact).unwrap()
}

#[test]
fn a_pushed_label_list_is_saved_and_an_unknown_label_fetches_the_list() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &push(",1,2", None), "labels-1", "live")
        .unwrap();
    // Saved verbatim, leading empty segment included, as the official client does.
    assert_eq!(saved_list(&core).as_deref(), Some(",1,2"));
    assert!(core.contact_label_refresh("one").is_some());

    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(LabelList);
    assert!(core.refresh_due_contact_labels("one", None).unwrap());
    assert!(core.contact_label_refresh("one").is_none());
    let rows = core
        .profile_reader_owned("one")
        .unwrap()
        .contact_labels()
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|label| (label.id, label.name.as_str(), label.sort_order))
            .collect::<Vec<_>>(),
        vec![(2, "b", 0), (1, "a2", 1)]
    );
    // Known labels now: a later list naming them queues nothing.
    core.apply_sync_command("one", &push("1", None), "labels-2", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("1"));
    assert!(core.contact_label_refresh("one").is_none());
    // Nothing is queued: nothing is fetched.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
}

#[test]
fn a_label_list_under_a_version_that_is_not_newer_keeps_the_saved_list() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // The first version seen for the group is accepted.
    core.apply_sync_command("one", &push("1,2", Some(7)), "labels-v7", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("1,2"));
    // The same version again keeps the saved list.
    core.apply_sync_command("one", &push("3", Some(7)), "labels-v7-again", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("1,2"));
    // A newer one replaces it.
    core.apply_sync_command("one", &push("3", Some(8)), "labels-v8", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("3"));
}

#[test]
fn a_refresh_queued_before_logout_is_dropped_without_fetching() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.queue_contact_label_refresh("one");
    core.store
        .put_runtime("one", "logout-epoch", b"later-generation")
        .unwrap();
    // The fixture's upstream would fail the request; it is never asked.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
    assert!(core.contact_label_refresh("one").is_none());
}

#[test]
fn a_label_list_is_saved_as_received() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // Linux saves field 61 without checking it, a control character included.
    core.apply_sync_command("one", &push("1\n2", None), "labels-raw", "live")
        .unwrap();
    assert!(core.store.runtime("one", "labels-raw").unwrap().is_some());
    assert_eq!(saved_list(&core).as_deref(), Some("1\n2"));
    let contact = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    assert_eq!(contact.nickname.as_deref(), Some("Peer nickname"));
}

#[test]
fn a_new_trigger_keeps_a_retry_delay_already_running() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(crate::test_network_guard::Offline);
    core.queue_contact_label_refresh("one");
    // The upstream refuses the request: the job waits with a delay.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
    let waiting = core.contact_label_refresh("one").unwrap();
    assert_eq!(waiting.attempts, 1);
    assert!(waiting.not_before > 0);
    assert!(waiting.last_error.is_some());
    core.queue_contact_label_refresh("one");
    let kept = core.contact_label_refresh("one").unwrap();
    assert_eq!((kept.id, kept.attempts), (waiting.id, 1));
    assert_eq!(kept.not_before, waiting.not_before);
}

/// Answers the first label request with a rejected session, and renews it.
#[derive(Default)]
struct Renews(std::sync::atomic::AtomicBool);
impl crate::upstream::Upstream for Renews {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn renew_session(&self, state: &AccountState, _: &str) -> Result<AccountState> {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut renewed = state.clone();
        renewed.session_key.fill(100);
        Ok(renewed)
    }
    fn contact_rpc_raw(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        if !self.0.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::Contact,
                wechat_protocol::ServiceRejected::SESSION_REJECTED,
            )
            .into());
        }
        LabelList.contact_rpc_raw(state, request)
    }
}

/// Signs the account out while the label request is open.
struct SignsOut(Arc<wechat_store::Store>);
impl crate::upstream::Upstream for SignsOut {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.0.put_runtime("one", "logout-epoch", b"later")?;
        LabelList.contact_rpc_raw(state, request)
    }
}

/// Refresh the labels as the account tick does, with a refresh due.
async fn tick_labels(
    upstream: impl FnOnce(&Core) -> Arc<dyn crate::upstream::Upstream>,
) -> Result<()> {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let upstream = upstream(&core);
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = upstream;
    let fence = core.session_fence("one").unwrap();
    let guard = core.lock_account("one").await.unwrap();
    tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        core.queue_contact_label_refresh("one");
        let result = core.refresh_labels_in_session("one", &mut permit, &fence);
        // The request was made and its reply saved.
        assert!(result.is_err() || core.contact_label_refresh("one").is_none());
        result
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_during_the_label_request_ends_the_tick() {
    let ended = tick_labels(|core| Arc::new(SignsOut(core.store.clone())))
        .await
        .unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is(&ended), "{ended:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_renewed_for_the_label_request_does_not_end_the_tick() {
    tick_labels(|_| Arc::new(Renews::default())).await.unwrap();
}
