use super::*;
use wechat_protocol::{protobuf as p, wire::SyncCommand};

/// A pushed or looked-up `ModContact` for "peer" carrying only names, with
/// field 89 controlling the remark fields (scope 1, the given version).
pub(crate) fn record(remark: &str, version: u64, controls: &[u64]) -> Vec<u8> {
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, b"peer")),
        p::bytes(2, &p::bytes(1, b"Peer nickname")),
    ];
    for n in [10, 11, 12] {
        fields.push(p::bytes(n, &p::bytes(1, remark.as_bytes())));
    }
    let mut control = vec![
        p::uint(1, 1),
        p::uint(2, version),
        p::uint(3, controls.len() as u64),
    ];
    for id in controls {
        control.push(p::bytes(4, &p::uint(1, *id)));
    }
    let control = p::message(&control).unwrap();
    fields.push(p::bytes(
        89,
        &p::message(&[p::uint(1, 1), p::bytes(2, &control)]).unwrap(),
    ));
    p::message(&fields).unwrap()
}
/// How the fake upstream answers a lookup of "peer" (CGI 182).
enum Reply {
    /// This record, with result 0.
    Record(Vec<u8>),
    /// Refused: an empty slot with result 1.
    Refused,
    /// Failed before it reached WeChat.
    Unreachable,
}
/// Answers every lookup of "peer" with `reply` and counts the lookups.
struct Answer {
    reply: Reply,
    lookups: Arc<std::sync::atomic::AtomicUsize>,
}
impl crate::upstream::Upstream for Answer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        assert_eq!(ids, ["peer"]);
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let (slot, result) = match &self.reply {
            Reply::Record(record) => (record.clone(), 0),
            Reply::Refused => (p::message(&[p::bytes(1, b"")])?, 1),
            Reply::Unreachable => bail!("lookup unavailable"),
        };
        p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &slot),
            p::uint(4, result),
        ])
    }
}
fn use_answer(core: &mut Arc<Core>, reply: Reply) -> Arc<std::sync::atomic::AtomicUsize> {
    let lookups = Arc::default();
    Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(Answer {
        reply,
        lookups: Arc::clone(&lookups),
    });
    lookups
}
/// Answer lookups of "peer" with `record` from now on. Returns the lookup
/// count.
pub(crate) fn answer(core: &mut Arc<Core>, record: Vec<u8>) -> Arc<std::sync::atomic::AtomicUsize> {
    use_answer(core, Reply::Record(record))
}
fn lookups(count: &std::sync::atomic::AtomicUsize) -> usize {
    count.load(Ordering::SeqCst)
}
fn saved_remark(core: &Core) -> Option<String> {
    core.profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap()
        .remark
}
fn queued(core: &Core) -> usize {
    remark_lookups(&core.store)
}
/// The queued lookup of "peer".
fn job(core: &Core) -> RemarkRefresh {
    core.queued_remark_refresh("one", &key("peer"))
        .unwrap()
        .unwrap()
}
/// Make the queued lookup of "peer" due now, as if its retry delay had
/// passed. Returns its failed attempts so far.
fn make_due(core: &Core) -> u8 {
    let key = key("peer");
    let mut job = job(core);
    assert!(job.not_before > chrono::Utc::now().timestamp());
    job.not_before = 0;
    let sealed = core
        .vault
        .seal("one", &key, &serde_json::to_vec(&job).unwrap())
        .unwrap();
    core.store.put_runtime("one", &key, &sealed).unwrap();
    job.attempts
}
/// Run the queued lookup of "peer" until it gives up.
pub(crate) fn give_up(core: &Core) {
    for attempt in 1..MAX_ATTEMPTS {
        core.refresh_contact_remarks("one", true, None).unwrap();
        assert_eq!(make_due(core), attempt);
    }
    core.refresh_contact_remarks("one", true, None).unwrap();
    assert_eq!(queued(core), 0);
}
/// The receipts that left the notifications, pin and privacy of "peer"
/// uncertain, `None` where settled.
fn marks(core: &Core) -> Vec<Option<String>> {
    ["notifications", "pinning", "privacy"]
        .map(|kind| {
            core.store
                .runtime("one", &format!("contact-{kind}-unresolved:peer"))
                .unwrap()
                .map(|receipt| String::from_utf8(receipt).unwrap())
        })
        .to_vec()
}
/// The mute state a thread listing shows for "peer", `null` while unknown.
fn muted(core: &Core) -> Value {
    let mut rows = [json!({"id":"peer"})];
    let reader = core.profile_reader("one").unwrap();
    core.thread_summaries("one", &mut rows, &reader, Some("synthetic_self"))
        .unwrap();
    rows[0]["muted"].clone()
}
/// Check that `receipt` left "peer" uncertain: mute reads as unknown and
/// privacy reads fail.
fn assert_uncertain(core: &Core, receipt: &str) {
    assert_eq!(marks(core), vec![Some(receipt.to_owned()); 3]);
    assert!(muted(core).is_null());
    let error = core.contact_privacy("one", "peer").unwrap_err();
    assert!(wechat_error::codes::CONTACT_PRIVACY_UNRESOLVED.is(&error));
}
/// The data of the events of `kind` so far.
fn events_of(core: &Core, kind: &str) -> Vec<Value> {
    core.store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == kind)
        .map(|event| event.data)
        .collect()
}
fn lookup_events(core: &Core) -> Vec<Value> {
    events_of(core, "contacts.lookup")
}
/// The `contacts.updated` events a lookup that gave up emitted.
fn released_events(core: &Core) -> usize {
    events_of(core, "contacts.updated")
        .iter()
        .filter(|data| data["origin"] == "lookup")
        .count()
}

/// A pushed record for "peer" whose field controls this build can't read
/// (the list count is text), so it is acknowledged and looked up instead.
pub(crate) fn unreadable(remark: &str) -> SyncCommand {
    SyncCommand {
        id: 2,
        payload: p::message(&[
            p::bytes(1, &p::bytes(1, b"peer")),
            p::bytes(10, &p::bytes(1, remark.as_bytes())),
            p::bytes(89, &p::bytes(1, b"x")),
        ])
        .unwrap(),
    }
}

#[test]
fn unreadable_controls_queue_one_lookup_that_saves_the_current_record() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let waker = core.account_waker("one");
    for receipt in ["edit-1", "edit-2"] {
        core.apply_sync_command("one", &unreadable("Name B"), receipt, "live")
            .unwrap();
        assert!(core.store.runtime("one", receipt).unwrap().is_some());
    }
    assert_eq!(saved_remark(&core), None);
    assert_eq!(queued(&core), 1);
    // Queueing woke the account loop, so the lookup doesn't wait for the next tick.
    let woken = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_millis(100), waker.notified()).await
        });
    assert!(woken.is_ok());

    assert_uncertain(&core, "edit-2");
    answer(&mut core, record("Name A", 13, &[10, 11, 12]));
    assert_eq!(core.refresh_contact_remarks("one", false, None).unwrap(), 0);
    assert_eq!(queued(&core), 1);
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 1);
    assert_eq!(saved_remark(&core).as_deref(), Some("Name A"));
    assert_eq!(queued(&core), 0);
    // The readable reply settles what the update left uncertain.
    assert_eq!(marks(&core), vec![None::<String>; 3]);
    assert!(lookup_events(&core).is_empty());
}

#[test]
fn an_unreadable_lookup_reply_is_retried_then_the_queuing_updates_marks_clear() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    assert_uncertain(&core, "edit");
    // WeChat's reply carries the same record, which can't be read either.
    let count = answer(&mut core, unreadable("Name B").payload);
    for attempt in 1..MAX_ATTEMPTS {
        assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 0);
        assert_eq!(lookups(&count), usize::from(attempt));
        assert_eq!(queued(&core), 1);
        assert_uncertain(&core, "edit");
        // It waits for its retry delay.
        assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 0);
        assert_eq!(lookups(&count), usize::from(attempt));
        assert_eq!(make_due(&core), attempt);
    }
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 0);
    assert_eq!(lookups(&count), usize::from(MAX_ATTEMPTS));
    assert_eq!(queued(&core), 0);
    // The saved values stand: mute reads again and privacy reads work.
    assert_eq!(marks(&core), vec![None::<String>; 3]);
    assert_eq!(muted(&core), false);
    assert!(core.contact_privacy("one", "peer").is_ok());
    assert_eq!(saved_remark(&core), None);
    let events = lookup_events(&core);
    assert_eq!(events.len(), usize::from(MAX_ATTEMPTS));
    for (index, event) in events.iter().enumerate() {
        let state = if index + 1 < events.len() {
            "retrying"
        } else {
            "dropped"
        };
        let released = state == "dropped";
        assert_eq!(
            event,
            &json!({"contactId":"peer","state":state,"reason":"contact_record_unreadable","attempts":index+1,"error":null,"released":released})
        );
    }
    // Clients are told to refetch the contact once its marks clear.
    assert_eq!(
        events_of(&core, "contacts.updated"),
        [json!({"contactId":"peer","origin":"lookup"})]
    );
}

#[test]
fn a_lookup_that_gives_up_keeps_the_marks_a_newer_receipt_set() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    // A newer receipt marks the contact uncertain without queuing a
    // lookup of its own, as a lookup reply does until it is saved.
    let newer =
        wechat_protocol::wire::decode_contact_record(&unreadable("Name C").payload).unwrap();
    core.invalidate_contact_pinning("one", &newer, "newer")
        .unwrap();
    core.invalidate_contact_privacy("one", &newer, "newer")
        .unwrap();
    core.invalidate_contact_notifications("one", &newer, "newer")
        .unwrap();
    assert_uncertain(&core, "newer");
    let count = answer(&mut core, unreadable("Name B").payload);
    for attempt in 1..MAX_ATTEMPTS {
        core.refresh_contact_remarks("one", true, None).unwrap();
        assert_eq!(make_due(&core), attempt);
    }
    core.refresh_contact_remarks("one", true, None).unwrap();
    assert_eq!(lookups(&count), usize::from(MAX_ATTEMPTS));
    assert_eq!(queued(&core), 0);
    assert_eq!(lookup_events(&core).last().unwrap()["state"], "dropped");
    assert_uncertain(&core, "newer");
    // Nothing was cleared, so clients aren't told to refetch.
    assert_eq!(released_events(&core), 0);
}

#[test]
fn a_remark_edit_that_requeues_the_lookup_still_releases_the_updates_marks() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    // A remark edit re-queues the lookup under its operation, as finishing
    // the edit does.
    core.queue_remark_refresh("one", "peer", "remark-operation")
        .unwrap();
    assert_eq!(job(&core).source, "remark-operation");
    assert_eq!(job(&core).earlier, ["edit"]);
    assert_uncertain(&core, "edit");
    answer(&mut core, unreadable("Name B").payload);
    give_up(&core);
    assert_eq!(marks(&core), vec![None::<String>; 3]);
    assert_eq!(muted(&core), false);
    assert_eq!(released_events(&core), 1);
}

#[test]
fn a_requeued_lookup_keeps_each_earlier_receipt_once_within_its_session() {
    let (_temp, core) = super::super::groups::tests::fixture();
    for receipt in ["a", "b", "a", "c"] {
        core.queue_remark_refresh("one", "peer", receipt).unwrap();
    }
    assert_eq!(job(&core).source, "c");
    assert_eq!(job(&core).earlier, ["b", "a"]);
    for index in 0..20 {
        core.queue_remark_refresh("one", "peer", &format!("r{index}"))
            .unwrap();
    }
    let earlier = job(&core).earlier;
    assert_eq!(earlier.len(), MAX_EARLIER);
    assert_eq!(earlier.last().map(String::as_str), Some("r18"));
    assert_eq!(earlier.first().map(String::as_str), Some("r3"));
    // The oldest receipt is kept while it owns a mark a give-up must release.
    core.store
        .put_runtime("one", "contact-notifications-unresolved:peer", b"r3")
        .unwrap();
    core.queue_remark_refresh("one", "peer", "r20").unwrap();
    let earlier = job(&core).earlier;
    assert_eq!(earlier.len(), MAX_EARLIER);
    assert_eq!(&earlier[..2], ["r3", "r5"]);
    assert_eq!(earlier.last().map(String::as_str), Some("r19"));
    // A lookup queued before a logout hands nothing on.
    core.store
        .put_runtime("one", "logout-epoch", b"later-generation")
        .unwrap();
    core.queue_remark_refresh("one", "peer", "after").unwrap();
    assert!(job(&core).earlier.is_empty());
}

#[test]
fn a_lookup_that_never_reaches_wechat_keeps_the_marks() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    let count = use_answer(&mut core, Reply::Unreachable);
    give_up(&core);
    assert_eq!(lookups(&count), usize::from(MAX_ATTEMPTS));
    // Nothing shows WeChat's current values can't be read, so the marks stay.
    assert_uncertain(&core, "edit");
    assert_eq!(released_events(&core), 0);
    let events = lookup_events(&core);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], "dropped");
    assert_eq!(events[0]["reason"], "contact_lookup_failed");
    assert_eq!(events[0]["attempts"], MAX_ATTEMPTS);
    assert_eq!(events[0]["released"], false);
    assert!(events[0]["error"]
        .as_str()
        .unwrap()
        .contains("lookup unavailable"));
}

#[test]
fn a_readable_reply_after_an_unreadable_one_settles_the_contact() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    answer(&mut core, unreadable("Name B").payload);
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 0);
    assert_eq!(make_due(&core), 1);
    assert_uncertain(&core, "edit");
    answer(&mut core, record("Name A", 13, &[10, 11, 12]));
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 1);
    assert_eq!(saved_remark(&core).as_deref(), Some("Name A"));
    assert_eq!(queued(&core), 0);
    assert_eq!(marks(&core), vec![None::<String>; 3]);
    let events = lookup_events(&core);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], "retrying");
}

#[test]
fn a_lookup_queued_before_logout_is_dropped_without_fetching() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    assert_eq!(queued(&core), 1);
    core.store
        .put_runtime("one", "logout-epoch", b"later-generation")
        .unwrap();
    struct NoLookup;
    impl crate::upstream::Upstream for NoLookup {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
    }
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(NoLookup);
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 0);
    assert_eq!(queued(&core), 0);
    assert_eq!(saved_remark(&core), None);
}

#[test]
fn a_refusal_releases_the_queuing_updates_marks() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &unreadable("Name B"), "edit", "live")
        .unwrap();
    let count = use_answer(&mut core, Reply::Refused);
    // WeChat answered for good, so the lookup settles at once and the saved
    // values stand.
    assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 1);
    assert_eq!(lookups(&count), 1);
    assert_eq!(queued(&core), 0);
    assert_eq!(marks(&core), vec![None::<String>; 3]);
    assert_eq!(muted(&core), false);
    assert_eq!(released_events(&core), 1);
    assert!(lookup_events(&core).is_empty());
}
