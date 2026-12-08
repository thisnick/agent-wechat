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
/// Failed attempts before a batch is dropped.
const MAX_ATTEMPTS: u8 = 8;

#[derive(Serialize, Deserialize)]
struct Backfill {
    /// The account's logout epoch when the queue was made.
    epoch: Option<Vec<u8>>,
    /// Friends still to look up, in order.
    pending: Vec<String>,
    /// Failed attempts of the first batch.
    attempts: u8,
    /// Unix seconds before which the next pass waits.
    not_before: i64,
    /// Why the last lookup didn't settle every friend it asked for, kept
    /// for diagnosis.
    #[serde(default)]
    last_error: Option<String>,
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
                attempts: 0,
                not_before: 0,
                last_error: None,
            },
        };
        let now = chrono::Utc::now().timestamp();
        if job.not_before <= now && !job.pending.is_empty() {
            let batch: Vec<String> = job.pending.iter().take(LOOKUPS_PER_PASS).cloned().collect();
            // Friends the reply settled (saved, or refused by WeChat) leave
            // the queue; the rest are asked again after a delay.
            let failure = match self.refresh_contact_snapshot(account, &batch) {
                Ok(settled) => {
                    job.pending.retain(|name| !settled.contains(name));
                    (settled.len() < batch.len())
                        .then(|| format!("unsettled:{}", batch.len() - settled.len()))
                }
                Err(error) => Some(format!("{error:#}").chars().take(500).collect()),
            };
            match failure {
                None => {
                    job.attempts = 0;
                    job.not_before = now + PASS_INTERVAL as i64;
                }
                Some(_) if job.attempts + 1 >= MAX_ATTEMPTS => {
                    job.pending.retain(|name| !batch.contains(name));
                    job.attempts = 0;
                    job.not_before = now + PASS_INTERVAL as i64;
                }
                Some(_) => {
                    job.attempts += 1;
                    job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
                }
            }
            if failure.is_some() {
                job.last_error = failure;
            }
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

#[cfg(test)]
#[path = "contact_profile_backfill_tests.rs"]
mod tests;
