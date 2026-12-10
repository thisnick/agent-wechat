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
//! WeChat refuses the contact, or the lookups give up after WeChat answered at
//! least once, the pin, mute and privacy marks left by the receipts that queued
//! the lookup are released, so the profile's saved values stand, as when the
//! official client can't parse a record. Marks a later receipt set stay, and so
//! do pending friend and privacy operations; a privacy change WeChat applied in
//! part keeps its privacy mark. When every attempt failed to reach WeChat, the
//! marks stay too.
use super::*;

/// Retry delays grow from 30 seconds to an hour; a refresh is dropped after this
/// many failed attempts. A later change or a manual refresh queues it again.
/// The catalog sync gives up on a record it can't read after as many passes.
pub(super) const MAX_ATTEMPTS: u8 = 8;
/// Lookups sent per pass, so a backlog acknowledged at once (for example
/// after a startup replay) is spread over several ticks.
const LOOKUPS_PER_PASS: usize = 10;
/// Earlier queuing receipts a re-queued lookup keeps. A receipt that still
/// owns one of the contact's marks is kept beyond this.
const MAX_EARLIER: usize = 16;

/// Why a lookup didn't settle its contact, as the `contacts.lookup` event
/// reports it.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub(super) enum LookupFailure {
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
    /// Receipts that queued this lookup before `source` replaced them, oldest
    /// first. Their marks wait for this lookup too.
    #[serde(default)]
    earlier: Vec<String>,
    epoch: Option<Vec<u8>>,
    attempts: u8,
    #[serde(default)]
    not_before: i64,
    /// Whether WeChat answered an attempt, with a record that couldn't be
    /// read or no answer for the contact, rather than every attempt failing.
    #[serde(default)]
    answered: bool,
}

fn key(contact: &str) -> String {
    format!(
        "contact-remark-refresh:{:x}",
        Sha256::digest(contact.as_bytes())
    )
}

impl Core {
    /// Queue (or re-queue) an exact lookup for a contact whose remark changed.
    /// Repeated changes to one contact share a single queued lookup, which
    /// keeps the receipts that queued it under the same session.
    pub(super) fn queue_remark_refresh(
        &self,
        account: &str,
        contact: &str,
        source: &str,
    ) -> Result<()> {
        let key = key(contact);
        let epoch = self.store.runtime(account, "logout-epoch")?;
        let replaced = self
            .queued_remark_refresh(account, &key)?
            .filter(|job| job.epoch == epoch);
        let (mut earlier, answered) = match replaced {
            Some(mut job) => {
                job.earlier.push(job.source);
                (job.earlier, job.answered)
            }
            None => (Vec::new(), false),
        };
        let mut seen = std::collections::HashSet::from([source.to_owned()]);
        earlier.retain(|receipt| seen.insert(receipt.clone()));
        if earlier.len() > MAX_EARLIER {
            // Drop the oldest receipts, but never one whose mark a give-up
            // must still release.
            let owners = self.mark_owners(account, contact)?;
            let mut excess = earlier.len() - MAX_EARLIER;
            earlier.retain(|receipt| {
                let drop = excess > 0 && !owners.contains(receipt);
                excess -= usize::from(drop);
                !drop
            });
        }
        let job = RemarkRefresh {
            contact: contact.to_owned(),
            source: source.to_owned(),
            earlier,
            epoch,
            attempts: 0,
            not_before: 0,
            answered,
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

    /// The receipts that own the contact's pin, mute and privacy marks.
    fn mark_owners(&self, account: &str, contact: &str) -> Result<Vec<String>> {
        let mut owners = Vec::new();
        for kind in ["notifications", "pinning"] {
            let key = format!("contact-{kind}-unresolved:{contact}");
            owners.extend(self.store.runtime(account, &key)?);
        }
        owners.extend(self.contact_privacy_owner(account, contact)?);
        Ok(owners
            .into_iter()
            .map(|receipt| String::from_utf8_lossy(&receipt).into_owned())
            .collect())
    }

    /// The lookup queued under `key`. One this build can't open counts as
    /// none: the caller replaces it.
    fn queued_remark_refresh(&self, account: &str, key: &str) -> Result<Option<RemarkRefresh>> {
        Ok(self.store.runtime(account, key)?.and_then(|sealed| {
            let plain = self.vault.open_record(account, key, &sealed).ok()?;
            serde_json::from_slice(&plain).ok()
        }))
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
                        // Saved or refused: WeChat answered for good. A
                        // saved record already settled the marks; after a
                        // refusal the saved values stand.
                        let released = self.release_lookup_marks(account, &job)?;
                        self.clear_remark_refresh(account, &key, &job.source)?;
                        if released {
                            self.announce_released(account, &job.contact)?;
                        }
                        settled += 1;
                        continue;
                    }
                    Ok(_) => (LookupFailure::Unanswered, None),
                    Err(error) => (
                        LookupFailure::Failed,
                        Some(format!("{error:#}").chars().take(500).collect()),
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
    /// After [`MAX_ATTEMPTS`] the lookup is dropped. If WeChat answered any
    /// attempt, the marks its queuing receipts left are released first; if
    /// releasing fails, the lookup stays queued and the next tick drops it
    /// again. A drop is always reported, and so is each unreadable reply.
    fn retry_remark_refresh(
        &self,
        account: &str,
        key: &str,
        mut job: RemarkRefresh,
        now: i64,
        (failure, error): (LookupFailure, Option<String>),
    ) -> Result<()> {
        job.attempts = job.attempts.saturating_add(1);
        job.answered |= failure != LookupFailure::Failed;
        let dropped = job.attempts >= MAX_ATTEMPTS;
        let released = if !dropped {
            job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
            self.store.put_runtime(
                account,
                key,
                &self.vault.seal(account, key, &serde_json::to_vec(&job)?)?,
            )?;
            false
        } else {
            let released = job.answered && self.release_lookup_marks(account, &job)?;
            self.clear_remark_refresh(account, key, &job.source)?;
            released
        };
        // Network retries stay quiet as before.
        if dropped || failure == LookupFailure::RecordUnreadable {
            let state = if dropped { "dropped" } else { "retrying" };
            let data = json!({"contactId":job.contact,"state":state,"reason":failure,
                "attempts":job.attempts,"error":error,"released":released});
            self.store.append_event(
                account,
                &wechat_store::Diagnostic::new(wechat_store::EventKind::ContactsLookup, data),
            )?;
        }
        if released {
            self.announce_released(account, &job.contact)?;
        }
        Ok(())
    }

    /// Tell clients to refetch a contact whose marks were released: its
    /// mute, pin and privacy now read the saved values.
    fn announce_released(&self, account: &str, contact: &str) -> Result<()> {
        self.store.append_event(
            account,
            &crate::ContactsUpdatedEvent {
                contact_id: contact.to_owned(),
                operation_id: None,
                origin: "lookup".into(),
            },
        )?;
        Ok(())
    }

    /// Release the pin, mute and privacy marks the receipts that queued this
    /// lookup left, so the profile's saved values stand. Each mark is cleared
    /// only while it still names one of those receipts. Returns whether any
    /// mark was cleared.
    fn release_lookup_marks(&self, account: &str, job: &RemarkRefresh) -> Result<bool> {
        let mut released = false;
        for receipt in job.earlier.iter().chain([&job.source]) {
            released |= self.settle_contact_notifications(account, &job.contact, receipt)?;
            released |= self.settle_contact_pinning(account, &job.contact, receipt)?;
            released |= self.release_contact_privacy(account, &job.contact, receipt)?;
        }
        Ok(released)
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
#[path = "contact_remarks_tests.rs"]
pub(super) mod tests;
