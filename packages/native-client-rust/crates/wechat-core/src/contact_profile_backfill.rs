//! A one-time lookup of saved friends after upgrading to a build that saves
//! whole contact records (see `contact_record`).
//!
//! Rows saved by older builds lack the profile details (gender, region,
//! "What's Up", source and added time) and the saved field controls, and
//! WeChat sends a contact's record only when it changes. So once per account,
//! after its history has caught up, every friend whose row lacks them (no
//! `extra_buffer` field 10, which every whole record writes) is looked up
//! (CGI 182), a few at a time. A marker then records the job as done and it
//! never runs again for the account. Until the account catches up after a
//! start, and once the job is done, a worker pass reads nothing for it.
//!
//! The queue is pending work only, kept sealed in the sidecar; the looked-up
//! records are saved in the profile like any other. Its keys are separate from
//! the remark lookups', so contacts don't show `remarkPending` meanwhile.
use super::*;

/// Runtime key set once the job has finished for the account.
pub(super) const DONE_KEY: &str = "contact-profile-backfill:done";
/// Runtime key of the sealed queue.
const QUEUE_KEY: &str = "contact-profile-backfill:queue";
/// Friends looked up in one request, one request per pass.
const LOOKUPS_PER_PASS: usize = 10;
/// Seconds between passes while friends remain.
const PASS_INTERVAL: u64 = 30;
/// Failed lookups before a friend is dropped.
const MAX_ATTEMPTS: u8 = 8;

#[derive(Serialize, Deserialize)]
struct Backfill {
    /// The account's logout epoch when the queue was made.
    epoch: Option<Vec<u8>>,
    /// Friends still to look up, in order.
    pending: Vec<String>,
    /// Lookups of a friend that reached WeChat without saving the friend.
    /// A friend is dropped after [`MAX_ATTEMPTS`].
    #[serde(default)]
    failures: std::collections::BTreeMap<String, u8>,
    /// Passes in a row that left a friend unsaved, which set the delay.
    #[serde(default)]
    retries: u8,
    /// Unix seconds before which the next pass waits.
    not_before: i64,
    /// Why the last lookup didn't settle every friend it asked for, kept
    /// for diagnosis.
    #[serde(default)]
    last_error: Option<String>,
}

/// What one pass's lookups did.
#[derive(Default)]
struct LookupPass {
    /// Friends WeChat answered for (saved, or refused).
    settled: Vec<String>,
    /// Whether any lookup got a reply from WeChat.
    reached: bool,
    /// Why a friend wasn't saved, kept for diagnosis.
    error: Option<String>,
}

impl Core {
    fn backfill_accounts(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeSet<String>> {
        self.contact_profile_backfills
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Let the account's worker passes run the job, when its history has
    /// caught up after a start, unless it is done.
    pub(super) fn queue_contact_profile_backfill(&self, account: &str) -> Result<()> {
        if self.store.runtime(account, DONE_KEY)?.is_none() {
            self.backfill_accounts().insert(account.to_owned());
        }
        Ok(())
    }

    /// Run one pass of the job if it is due. Returns the seconds until the
    /// next pass, `None` when there is none to schedule.
    pub(super) fn backfill_contact_profiles(&self, account: &str) -> Result<Option<u64>> {
        if !self.backfill_accounts().contains(account) {
            return Ok(None);
        }
        if self.store.runtime(account, DONE_KEY)?.is_some() {
            self.backfill_accounts().remove(account);
            return Ok(None);
        }
        let epoch = self.store.runtime(account, "logout-epoch")?;
        let saved = match self.store.runtime(account, QUEUE_KEY)? {
            Some(sealed) => Some(serde_json::from_slice::<Backfill>(
                &self.vault.open_record(account, QUEUE_KEY, &sealed)?,
            )?),
            None => None,
        };
        // A queue from before a logout is made again for the new session.
        let mut job = match saved.filter(|job| job.epoch == epoch) {
            Some(job) => job,
            None => Backfill {
                epoch,
                pending: self.friends_without_profiles(account)?,
                failures: Default::default(),
                retries: 0,
                not_before: 0,
                last_error: None,
            },
        };
        let now = chrono::Utc::now().timestamp();
        if job.not_before <= now && !job.pending.is_empty() {
            let batch: Vec<String> = job.pending.iter().take(LOOKUPS_PER_PASS).cloned().collect();
            let pass = self.look_up_friends(account, &batch);
            job.pending.retain(|name| !pass.settled.contains(name));
            let unsaved: Vec<&String> = batch
                .iter()
                .filter(|name| !pass.settled.contains(name))
                .collect();
            if unsaved.is_empty() {
                job.retries = 0;
                job.not_before = now + PASS_INTERVAL as i64;
            } else {
                // A lookup that never reached WeChat (the network, the
                // session) counts against nobody; it only delays the next pass.
                if pass.reached {
                    for name in &unsaved {
                        *job.failures.entry((*name).clone()).or_default() += 1;
                    }
                    let failures = &job.failures;
                    job.pending
                        .retain(|name| failures.get(name).copied().unwrap_or(0) < MAX_ATTEMPTS);
                }
                job.retries = job.retries.saturating_add(1);
                job.not_before = now + (30i64 << (job.retries.min(8) - 1)).min(3600);
                job.last_error = pass.error;
            }
            job.failures.retain(|name, _| job.pending.contains(name));
        }
        if job.pending.is_empty() {
            self.store.put_runtime(account, DONE_KEY, b"1")?;
            self.store.clear_runtime(account, QUEUE_KEY)?;
            self.backfill_accounts().remove(account);
            return Ok(None);
        }
        self.store.put_runtime(
            account,
            QUEUE_KEY,
            &self
                .vault
                .seal(account, QUEUE_KEY, &serde_json::to_vec(&job)?)?,
        )?;
        Ok(Some(
            u64::try_from(job.not_before - now).unwrap_or(1).max(1),
        ))
    }

    /// Look `batch` up in one request. If the request fails, one record in
    /// the reply may be what failed it, so each friend is then looked up on
    /// its own.
    fn look_up_friends(&self, account: &str, batch: &[String]) -> LookupPass {
        let reason = |error: anyhow::Error| format!("{error:#}").chars().take(500).collect();
        let mut pass = LookupPass::default();
        match self.refresh_contact_snapshot(account, batch) {
            Ok(answer) => {
                pass.reached = true;
                pass.settled = saved_or_refused(answer);
            }
            Err(error) if batch.len() == 1 => pass.error = Some(reason(error)),
            Err(_) => {
                for name in batch {
                    match self.refresh_contact_snapshot(account, std::slice::from_ref(name)) {
                        Ok(answer) => {
                            pass.reached = true;
                            pass.settled.extend(saved_or_refused(answer));
                        }
                        Err(error) => pass.error = Some(reason(error)),
                    }
                }
            }
        }
        if pass.error.is_none() && pass.settled.len() < batch.len() {
            pass.error = Some(format!("unsettled:{}", batch.len() - pass.settled.len()));
        }
        pass
    }

    /// Saved friends whose rows weren't rebuilt from a whole record.
    fn friends_without_profiles(&self, account: &str) -> Result<Vec<String>> {
        let own = self.profile_username(account)?;
        let reader = self.profile_reader_owned(account)?;
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = reader.contacts(&wechat_profile::ListQuery {
                limit: Some(200),
                cursor,
                search: None,
            })?;
            for contact in page.items {
                if contact.local_type == Some(1)
                    && !contact.username.contains('@')
                    && own.as_deref() != Some(contact.username.as_str())
                    && !wechat_profile::contact_profile(&contact)
                        .map(|profile| profile.rebuilt)
                        .unwrap_or(true)
                {
                    out.push(contact.username);
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(out),
            }
        }
    }
}

/// The friends a lookup saved or WeChat refused. One whose record couldn't
/// be read wasn't saved, so it stays pending and is asked again.
fn saved_or_refused(answer: super::metadata::ContactHydration) -> Vec<String> {
    let unreadable = answer.unreadable;
    answer
        .settled
        .into_iter()
        .filter(|name| !unreadable.contains(name))
        .collect()
}

#[cfg(test)]
#[path = "contact_profile_backfill_tests.rs"]
mod tests;
