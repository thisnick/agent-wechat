use super::*;
use std::sync::Mutex;
use wechat_protocol::{protobuf as p, wire::SyncCommand};

/// A friend's whole record: mask 0xffffffff, flags 1, gender 1.
fn record(username: &str) -> Vec<u8> {
    p::message(&[
        p::bytes(1, &p::bytes(1, username.as_bytes())),
        p::uint(5, 1),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 1),
    ])
    .unwrap()
}

/// Answers contact lookups with each requested friend's record and keeps
/// the requests. It fails them all while `fail` is set, fails any request
/// naming `broken`, answers `unsettled` with result code 5 and no record,
/// and gives `unreadable` a record whose field controls can't be read.
#[derive(Default)]
struct Lookups {
    requests: Mutex<Vec<Vec<String>>>,
    fail: bool,
    broken: Option<&'static str>,
    unsettled: Option<&'static str>,
    unreadable: Option<&'static str>,
}
impl crate::upstream::Upstream for Lookups {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        self.requests.lock().unwrap().push(ids.to_vec());
        if self.fail || ids.iter().any(|id| Some(id.as_str()) == self.broken) {
            bail!("lookup unavailable");
        }
        let answered: Vec<&String> = ids
            .iter()
            .filter(|id| Some(id.as_str()) != self.unsettled)
            .collect();
        let mut fields = vec![
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, answered.len() as u64),
        ];
        fields.extend(answered.iter().map(|id| {
            if Some(id.as_str()) == self.unreadable {
                // Field 89 whose list count is text.
                p::bytes(3, &[record(id), p::bytes(89, &p::bytes(1, b"x"))].concat())
            } else {
                p::bytes(3, &record(id))
            }
        }));
        fields.extend(ids.iter().map(|id| {
            p::uint(
                4,
                if Some(id.as_str()) == self.unsettled {
                    5
                } else {
                    0
                },
            )
        }));
        p::message(&fields)
    }
}

fn use_upstream(core: &mut Arc<Core>, upstream: Arc<Lookups>) {
    Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
        .unwrap()
        .upstream = upstream;
}

fn rebuilt(core: &Core, username: &str) -> bool {
    let contact = core
        .profile_reader_owned("one")
        .unwrap()
        .contact(username)
        .unwrap();
    wechat_profile::contact_profile(&contact).unwrap().rebuilt
}

#[test]
fn friends_saved_before_whole_records_are_looked_up_once_after_catch_up() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    // "peer" already has a whole record; "other" was saved by an older build.
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 2,
            payload: record("peer"),
        },
        "peer-record",
        "live",
    )
    .unwrap();
    let lookups = Arc::new(Lookups::default());
    use_upstream(&mut core, lookups.clone());
    // Nothing runs before the account's history has caught up.
    assert_eq!(core.backfill_contact_profiles("one").unwrap(), None);
    assert!(lookups.requests.lock().unwrap().is_empty());

    core.queue_contact_profile_backfill("one").unwrap();
    assert!(!rebuilt(&core, "other"));
    assert_eq!(core.backfill_contact_profiles("one").unwrap(), None);
    assert_eq!(
        *lookups.requests.lock().unwrap(),
        vec![vec!["other".to_string()]]
    );
    assert!(rebuilt(&core, "other"));
    // Done for good: a later start doesn't look anyone up again.
    assert!(core.store.runtime("one", DONE_KEY).unwrap().is_some());
    core.queue_contact_profile_backfill("one").unwrap();
    assert_eq!(core.backfill_contact_profiles("one").unwrap(), None);
    assert!(!core.backfill_accounts().contains("one"));
    assert_eq!(lookups.requests.lock().unwrap().len(), 1);
    // The lookup queue is separate from the remark lookups'.
    assert!(core
        .store
        .contact_remark_refresh_keys("one")
        .unwrap()
        .is_empty());
}

#[test]
fn a_failed_lookup_keeps_the_queue_for_a_later_pass() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let lookups = Arc::new(Lookups {
        fail: true,
        ..Default::default()
    });
    use_upstream(&mut core, lookups.clone());
    core.queue_contact_profile_backfill("one").unwrap();
    let delay = core.backfill_contact_profiles("one").unwrap();
    assert!(delay.is_some_and(|delay| delay >= 1));
    // The batch, then each of the two friends on its own.
    assert_eq!(lookups.requests.lock().unwrap().len(), 3);
    assert!(core.store.runtime("one", DONE_KEY).unwrap().is_none());
    assert!(core.store.runtime("one", QUEUE_KEY).unwrap().is_some());
    // The retry waits: an immediate pass sends nothing.
    core.backfill_contact_profiles("one").unwrap();
    assert_eq!(lookups.requests.lock().unwrap().len(), 3);
}

#[test]
fn friends_a_reply_settles_leave_the_queue_and_the_rest_wait() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let lookups = Arc::new(Lookups {
        unsettled: Some("peer"),
        ..Default::default()
    });
    use_upstream(&mut core, lookups.clone());
    core.queue_contact_profile_backfill("one").unwrap();
    assert!(core.backfill_contact_profiles("one").unwrap().is_some());
    assert!(rebuilt(&core, "other"));
    assert!(!rebuilt(&core, "peer"));
    let sealed = core.store.runtime("one", QUEUE_KEY).unwrap().unwrap();
    let job: Backfill =
        serde_json::from_slice(&core.vault.open_record("one", QUEUE_KEY, &sealed).unwrap())
            .unwrap();
    assert_eq!(job.pending, ["peer"]);
    assert_eq!(job.failures.get("peer"), Some(&1));
    assert_eq!(job.last_error.as_deref(), Some("unsettled:1"));
}

fn saved_job(core: &Core) -> Backfill {
    let sealed = core.store.runtime("one", QUEUE_KEY).unwrap().unwrap();
    serde_json::from_slice(&core.vault.open_record("one", QUEUE_KEY, &sealed).unwrap()).unwrap()
}

#[test]
fn a_failed_batch_is_asked_again_one_friend_at_a_time() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let lookups = Arc::new(Lookups {
        broken: Some("peer"),
        ..Default::default()
    });
    use_upstream(&mut core, lookups.clone());
    core.queue_contact_profile_backfill("one").unwrap();
    core.backfill_contact_profiles("one").unwrap();
    // The batch, then each friend on its own.
    assert_eq!(lookups.requests.lock().unwrap().len(), 3);
    assert!(rebuilt(&core, "other"));
    let job = saved_job(&core);
    assert_eq!(job.pending, ["peer"]);
    assert_eq!(job.failures.get("peer"), Some(&1));
}

#[test]
fn lookups_that_never_reach_wechat_count_against_no_friend() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let lookups = Arc::new(Lookups {
        fail: true,
        ..Default::default()
    });
    use_upstream(&mut core, lookups.clone());
    core.queue_contact_profile_backfill("one").unwrap();
    core.backfill_contact_profiles("one").unwrap();
    let job = saved_job(&core);
    assert_eq!(job.pending.len(), 2);
    assert!(job.failures.is_empty());
    assert_eq!(job.retries, 1);
}

#[test]
fn a_friend_whose_record_cant_be_read_stays_pending() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    let lookups = Arc::new(Lookups {
        unreadable: Some("peer"),
        ..Default::default()
    });
    use_upstream(&mut core, lookups.clone());
    core.queue_contact_profile_backfill("one").unwrap();
    assert!(core.backfill_contact_profiles("one").unwrap().is_some());
    assert!(rebuilt(&core, "other"));
    assert!(!rebuilt(&core, "peer"));
    // Nothing was saved for it, so it is asked again later.
    let job = saved_job(&core);
    assert_eq!(job.pending, ["peer"]);
    assert_eq!(job.failures.get("peer"), Some(&1));
    assert_eq!(job.last_error.as_deref(), Some("unsettled:1"));
}
