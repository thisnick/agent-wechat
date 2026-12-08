//! Personal remarks arrive with per-field controls (field 89) whose stored-version
//! merge is not implemented. A pushed update whose only controlled fields are the
//! remark fields is therefore not applied from its own copy, which could be older
//! than the saved value, and is not held either: it queues an exact lookup of the
//! contact, and the lookup reply supplies the service's current remark.
//!
//! The queue is operational state only (one sealed record per contact, removed
//! once the lookup settles); the remark itself is saved in the official profile.
use super::*;

/// Retry delays grow from 30 seconds to an hour; a refresh is dropped after this
/// many failed attempts. A later change or a manual refresh queues it again.
const MAX_ATTEMPTS: u8 = 8;
/// Lookups sent per pass, so a backlog acknowledged at once (for example
/// after a startup replay) is spread over several ticks.
const LOOKUPS_PER_PASS: usize = 10;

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
    /// nothing; the normal worker fetches. Network failures leave the lookup
    /// queued with a delay and stop this pass.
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
            let mut job: RemarkRefresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.epoch != self.store.runtime(account, "logout-epoch")? {
                // Queued under an earlier authorization; never use it after logout.
                self.store.clear_runtime(account, &key)?;
                continue;
            }
            if job.not_before > now {
                continue;
            }
            let source = job.source.clone();
            sent += 1;
            match self.refresh_contact_snapshot(account, std::slice::from_ref(&job.contact)) {
                Ok(answered) if !answered.is_empty() => {
                    self.clear_remark_refresh(account, &key, &source)?;
                    settled += 1;
                }
                Ok(_) | Err(_) => {
                    job.attempts = job.attempts.saturating_add(1);
                    if job.attempts >= MAX_ATTEMPTS {
                        self.clear_remark_refresh(account, &key, &source)?;
                    } else {
                        job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
                        self.store.put_runtime(
                            account,
                            &key,
                            &self.vault.seal(account, &key, &serde_json::to_vec(&job)?)?,
                        )?;
                    }
                    break;
                }
            }
        }
        Ok(settled)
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
    fn push(remark: &str, version: u64, controls: &[u64]) -> SyncCommand {
        SyncCommand {
            id: 2,
            payload: record(remark, version, controls),
        }
    }
    struct CurrentRemark(&'static str);
    impl crate::upstream::Upstream for CurrentRemark {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            assert_eq!(ids, ["peer"]);
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &record(self.0, 13, &[10, 11, 12])),
                p::uint(4, 0),
            ])
        }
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
    fn remark_updates_follow_their_versions_without_a_lookup() {
        let (_temp, core) = super::super::groups::tests::fixture();
        // Phone edits A -> B -> A, then a stale copy of B with the same version.
        for (receipt, remark, version, expected) in [
            ("edit-1", "Name B", 12, "Name B"),
            ("edit-2", "Name A", 13, "Name A"),
            ("edit-3", "Name B", 13, "Name A"),
        ] {
            core.apply_sync_command(
                "one",
                &push(remark, version, &[10, 11, 12]),
                receipt,
                "live",
            )
            .unwrap();
            assert!(core.store.runtime("one", receipt).unwrap().is_some());
            assert_eq!(saved_remark(&core).as_deref(), Some(expected), "{receipt}");
        }
        assert_eq!(queued(&core), 0);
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

        Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
            .unwrap()
            .upstream = Arc::new(CurrentRemark("Name A"));
        assert_eq!(core.refresh_contact_remarks("one", false, None).unwrap(), 0);
        assert_eq!(queued(&core), 1);
        assert_eq!(core.refresh_contact_remarks("one", true, None).unwrap(), 1);
        assert_eq!(saved_remark(&core).as_deref(), Some("Name A"));
        assert_eq!(queued(&core), 0);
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
