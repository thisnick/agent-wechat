//! Personal remarks arrive with per-field controls (field 89) whose stored-version
//! merge is not implemented. A pushed update whose only controlled fields are the
//! remark fields is therefore not applied from its own copy, which could be older
//! than the saved value, and is not held either: it queues an exact lookup of the
//! contact, and the lookup reply supplies the service's current remark.
//!
//! The queue is operational state only (one sealed record per contact, removed
//! once the lookup settles); the remark itself is saved in the official profile.
//!
//! A reply whose record for the contact can't be read either (malformed field
//! controls) doesn't settle it: the lookup is retried like a failed one. When
//! the lookups give up, the pin, mute and privacy state that the queuing update
//! marked uncertain is settled, so the profile's saved values stand, as when
//! the official client can't parse a record. Marks a later receipt set stay.
use super::*;

/// Retry delays grow from 30 seconds to an hour; a refresh is dropped after this
/// many failed attempts. A later change or a manual refresh queues it again.
const MAX_ATTEMPTS: u8 = 8;
/// Lookups sent per pass, so a backlog acknowledged at once (for example
/// after a startup replay) is spread over several ticks.
const LOOKUPS_PER_PASS: usize = 10;

/// Why a lookup didn't settle its contact, as the `contacts.lookup` event
/// reports it.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum LookupFailure {
    /// The reply's record for the contact couldn't be read, so nothing was saved.
    #[serde(rename = "contact_record_unreadable")]
    RecordUnreadable,
    /// The reply gave no answer for the contact.
    #[serde(rename = "contact_lookup_unresolved")]
    Unanswered,
    /// The lookup itself failed: the network, the session or the service.
    #[serde(rename = "contact_lookup_failed")]
    Failed,
}

#[derive(Serialize, Deserialize)]
struct RemarkRefresh {
    contact: String,
    source: String,
    epoch: Option<Vec<u8>>,
    attempts: u8,
    #[serde(default)]
    not_before: i64,
}

fn key(contact: &str) -> String {
    format!(
        "contact-remark-refresh:{:x}",
        Sha256::digest(contact.as_bytes())
    )
}

impl Core {
    /// Queue (or re-queue) an exact lookup for a contact whose remark changed.
    /// Repeated changes to one contact share a single queued lookup.
    pub(super) fn queue_remark_refresh(
        &self,
        account: &str,
        contact: &str,
        source: &str,
    ) -> Result<()> {
        let key = key(contact);
        let job = RemarkRefresh {
            contact: contact.to_owned(),
            source: source.to_owned(),
            epoch: self.store.runtime(account, "logout-epoch")?,
            attempts: 0,
            not_before: 0,
        };
        self.store.put_runtime(
            account,
            &key,
            &self.vault.seal(account, &key, &serde_json::to_vec(&job)?)?,
        )?;
        // The lookup runs on the account's tick; don't leave it waiting for the
        // next scheduled one, which can be 30 seconds away.
        self.wake_account(account);
        Ok(())
    }

    /// Run due remark lookups. Local repair passes `allow_fetch = false` and does
    /// nothing; the normal worker fetches. A lookup that doesn't settle its
    /// contact stays queued with a delay. A failed or unanswered one stops this
    /// pass; an unreadable reply came from WeChat, so the pass goes on.
    pub(super) fn refresh_contact_remarks(
        &self,
        account: &str,
        allow_fetch: bool,
        permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<usize> {
        if !allow_fetch {
            return Ok(0);
        }
        let now = chrono::Utc::now().timestamp();
        let mut settled = 0;
        let mut sent = 0;
        let (remarks, wecom): (Vec<_>, Vec<_>) = self
            .store
            .queued_lookups(account)?
            .into_iter()
            .partition(|(key, _)| key.starts_with("contact-remark-refresh:"));
        // WeCom lookups and label fetches share this read and keep their own
        // retry delays; a failure there never stops the tick.
        let _ = self.run_openim_jobs(account, wecom, permit);
        for (key, sealed) in remarks {
            if sent >= LOOKUPS_PER_PASS {
                break;
            }
            let job: RemarkRefresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.epoch != self.store.runtime(account, "logout-epoch")? {
                // Queued under an earlier authorization; never use it after logout.
                self.store.clear_runtime(account, &key)?;
                continue;
            }
            if job.not_before > now {
                continue;
            }
            sent += 1;
            let (failure, error) =
                match self.refresh_contact_snapshot(account, std::slice::from_ref(&job.contact)) {
                    Ok(answer) if answer.unreadable.contains(&job.contact) => {
                        (LookupFailure::RecordUnreadable, None)
                    }
                    Ok(answer) if !answer.settled.is_empty() => {
                        self.clear_remark_refresh(account, &key, &job.source)?;
                        settled += 1;
                        continue;
                    }
                    Ok(_) => (LookupFailure::Unanswered, None),
                    Err(error) => (
                        LookupFailure::Failed,
                        wechat_error::ErrorCode::of(&error).map(|code| code.to_string()),
                    ),
                };
            self.retry_remark_refresh(account, &key, job, now, (failure, error))?;
            if failure != LookupFailure::RecordUnreadable {
                break;
            }
        }
        Ok(settled)
    }

    /// Count a lookup that didn't settle its contact and schedule the next one.
    /// After [`MAX_ATTEMPTS`] the lookup is dropped and the profile's saved
    /// values stand: the pin, mute and privacy marks its queuing update (the
    /// job's `source`) set are settled. Each settle helper clears a mark only
    /// while it still names that receipt, so a later receipt's marks stay.
    fn retry_remark_refresh(
        &self,
        account: &str,
        key: &str,
        mut job: RemarkRefresh,
        now: i64,
        (failure, error): (LookupFailure, Option<String>),
    ) -> Result<()> {
        job.attempts = job.attempts.saturating_add(1);
        let dropped = job.attempts >= MAX_ATTEMPTS;
        if dropped {
            let marks = self
                .settle_contact_notifications(account, &job.contact, &job.source)
                .and_then(|()| self.settle_contact_pinning(account, &job.contact, &job.source))
                .and_then(|()| {
                    self.settle_contact_privacy_projection(account, &job.contact, &job.source)
                });
            // Drop the lookup even if settling failed, so it isn't sent again
            // on every tick.
            self.clear_remark_refresh(account, key, &job.source)?;
            marks?;
            // Clients refetch the contact, whose mute and privacy now read
            // the saved values.
            self.store.append_event(
                account,
                "contacts.updated",
                &json!({"contactId":job.contact,"origin":"lookup"}),
            )?;
        } else {
            job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
            self.store.put_runtime(
                account,
                key,
                &self.vault.seal(account, key, &serde_json::to_vec(&job)?)?,
            )?;
        }
        // Network retries stay quiet as before; an unreadable reply, and any
        // drop, is reported so the uncertain state isn't silent.
        if dropped || failure == LookupFailure::RecordUnreadable {
            self.store.append_event(
                account,
                "contacts.lookup",
                &json!({"contactId":job.contact,"state":if dropped {"dropped"} else {"retrying"},"reason":failure,"attempts":job.attempts,"error":error}),
            )?;
        }
        Ok(())
    }

    /// Whether a remark change for this contact is waiting for its lookup.
    pub(super) fn remark_refresh_pending(&self, account: &str, contact: &str) -> Result<bool> {
        Ok(self.store.runtime(account, &key(contact))?.is_some())
    }
    /// One read of every pending remark lookup, for annotating a page of contacts.
    pub(super) fn remark_refresh_pending_set(
        &self,
        account: &str,
    ) -> Result<std::collections::HashSet<String>> {
        Ok(self
            .store
            .contact_remark_refresh_keys(account)?
            .into_iter()
            .collect())
    }
    /// The queue key for a contact, to test membership in `remark_refresh_pending_set`.
    pub(super) fn remark_refresh_key(contact: &str) -> String {
        key(contact)
    }

    /// Remove a queued lookup unless a newer change re-queued it meanwhile.
    fn clear_remark_refresh(&self, account: &str, key: &str, source: &str) -> Result<()> {
        if let Some(sealed) = self.store.runtime(account, key)? {
            let current: RemarkRefresh =
                serde_json::from_slice(&self.vault.open_record(account, key, &sealed)?)?;
            if current.source == source {
                self.store.clear_runtime(account, key)?;
            }
        }
        Ok(())
    }
}

/// Queued remark lookups, for tests.
#[cfg(test)]
pub(super) fn remark_lookups(store: &Store) -> usize {
    store
        .queued_lookups("one")
        .unwrap()
        .iter()
        .filter(|(key, _)| key.starts_with("contact-remark-refresh:"))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::{protobuf as p, wire::SyncCommand};

    /// A pushed or looked-up `ModContact` for "peer" carrying only names, with
    /// field 89 controlling the remark fields (scope 1, the given version).
    fn record(remark: &str, version: u64, controls: &[u64]) -> Vec<u8> {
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
    /// Answers every lookup of "peer" with `record` (CGI 182, result 0) and
    /// counts the lookups.
    struct Answer {
        record: Vec<u8>,
        lookups: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl crate::upstream::Upstream for Answer {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            assert_eq!(ids, ["peer"]);
            self.lookups.fetch_add(1, Ordering::SeqCst);
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &self.record),
                p::uint(4, 0),
            ])
        }
    }
    /// Answer lookups with `record` from now on. Returns the lookup count.
    fn answer(core: &mut Arc<Core>, record: Vec<u8>) -> Arc<std::sync::atomic::AtomicUsize> {
        let lookups = Arc::default();
        Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
            .unwrap()
            .upstream = Arc::new(Answer {
            record,
            lookups: Arc::clone(&lookups),
        });
        lookups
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
    /// Make the queued lookup of "peer" due now, as if its retry delay had
    /// passed. Returns its failed attempts so far.
    fn make_due(core: &Core) -> u8 {
        let key = key("peer");
        let sealed = core.store.runtime("one", &key).unwrap().unwrap();
        let mut job: RemarkRefresh =
            serde_json::from_slice(&core.vault.open_record("one", &key, &sealed).unwrap()).unwrap();
        assert!(job.not_before > chrono::Utc::now().timestamp());
        job.not_before = 0;
        let sealed = core
            .vault
            .seal("one", &key, &serde_json::to_vec(&job).unwrap())
            .unwrap();
        core.store.put_runtime("one", &key, &sealed).unwrap();
        job.attempts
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
    /// The `contacts.lookup` events so far.
    fn lookup_events(core: &Core) -> Vec<Value> {
        core.store
            .events("one", 0, 200)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == "contacts.lookup")
            .map(|event| event.data)
            .collect()
    }

    /// A pushed record whose field controls this build can't read (the list
    /// count is text), so it is acknowledged and looked up instead.
    fn unreadable(remark: &str) -> SyncCommand {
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
            assert_eq!(
                event,
                &json!({"contactId":"peer","state":state,"reason":"contact_record_unreadable","attempts":index+1,"error":null})
            );
        }
        // Clients are told to refetch the contact once its marks clear.
        assert!(core.store.events("one", 0, 200).unwrap().iter().any(|event| {
            event.kind == "contacts.updated" && event.data == json!({"contactId":"peer","origin":"lookup"})
        }));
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
}
