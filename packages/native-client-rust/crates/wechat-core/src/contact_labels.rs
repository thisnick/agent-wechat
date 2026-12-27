//! Contact labels ("tags"), stored where the official Linux client keeps them:
//! the account's labels in `contact.db` `contact_label`, a contact's label IDs
//! in its `extra_buffer` field 30 (copied from ModContact field 61).
//!
//! WeChat pushes nothing when the label list changes, so the list is fetched
//! (CGI 639) at the points the official client fetches it: once when the
//! account's worker starts, when a contact names a label the profile doesn't
//! have, and on request. The queue of pending fetches is kept in memory only:
//! a restart fetches the list anyway, and an idle worker pass reads nothing
//! for it. The labels themselves are saved in the official profile, and the
//! last list reply is kept sealed as a raw receipt.
use super::*;
use wechat_profile::{KeyFile, ProfileLocation, WriteOptions};
use wechat_protocol::contact_labels::{self as labels, ContactLabel};

/// Runtime key of the sealed raw CGI 639 reply last applied.
const RECEIPT_KEY: &str = "contact-labels-receipt";
/// Retry delays grow from 30 seconds to an hour; the job is dropped after
/// this many failed attempts. The next trigger queues it again.
const MAX_ATTEMPTS: u8 = 8;

/// One queued label list fetch.
#[derive(Clone, Debug)]
pub(crate) struct LabelRefresh {
    /// Unique per queued job, so a finishing attempt only updates its own job.
    id: u64,
    /// The account's logout epoch when queued; `None` when it couldn't be read
    /// then, in which case the first attempt reads it.
    epoch: Option<Option<Vec<u8>>>,
    attempts: u8,
    not_before: i64,
    /// Why the last attempt failed, kept for diagnosis.
    last_error: Option<String>,
}

impl Core {
    fn label_refreshes(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, LabelRefresh>> {
        self.contact_label_refreshes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The queued fetch for an account, if any.
    pub(crate) fn contact_label_refresh(&self, account: &str) -> Option<LabelRefresh> {
        self.label_refreshes().get(account).cloned()
    }

    /// Forget an account's queued fetch, when its worker stops.
    pub(super) fn drop_contact_label_refresh(&self, account: &str) {
        self.label_refreshes().remove(account);
    }

    /// Queue a label list fetch on the account's tick. Repeated triggers
    /// share one job, and a job already waiting out a retry delay keeps it.
    pub(crate) fn queue_contact_label_refresh(&self, account: &str) {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let epoch = self.store.runtime(account, "logout-epoch").ok();
        let queued = {
            let mut jobs = self.label_refreshes();
            if jobs.contains_key(account) {
                false
            } else {
                jobs.insert(
                    account.to_owned(),
                    LabelRefresh {
                        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                        epoch,
                        attempts: 0,
                        not_before: 0,
                        last_error: None,
                    },
                );
                true
            }
        };
        if queued {
            self.wake_account(account);
        }
    }

    /// Run a due queued fetch. With nothing queued this touches no store. A
    /// failure keeps the job with a growing delay and its reason; a job
    /// queued before a logout is dropped.
    pub(super) fn refresh_due_contact_labels(
        &self,
        account: &str,
        permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<bool> {
        let now = chrono::Utc::now().timestamp();
        let Some(mut job) = self
            .contact_label_refresh(account)
            .filter(|job| job.not_before <= now)
        else {
            return Ok(false);
        };
        let epoch = self.store.runtime(account, "logout-epoch")?;
        if job.epoch.as_ref().is_some_and(|queued| *queued != epoch) {
            // Queued under an earlier authorization; never use it after logout.
            self.update_contact_label_refresh(account, job.id, None);
            return Ok(false);
        }
        job.epoch = Some(epoch);
        match self.fetch_contact_labels(account, permit) {
            // A successful fetch clears the job itself.
            Ok(_) => Ok(true),
            Err(error) => {
                job.attempts = job.attempts.saturating_add(1);
                job.last_error = Some(wechat_error::ErrorCode::of(&error).map_or_else(
                    || "contact_labels_fetch_failed".into(),
                    |code| code.to_string(),
                ));
                let id = job.id;
                if job.attempts >= MAX_ATTEMPTS {
                    self.update_contact_label_refresh(account, id, None);
                } else {
                    job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
                    self.update_contact_label_refresh(account, id, Some(job));
                }
                Ok(false)
            }
        }
    }

    /// Refresh due labels, then check for a sign-out since `fence`: the account
    /// lock is free during the request, so one can come then. Only that is an
    /// error. A refresh that failed is retried later, and one that renewed the
    /// session goes on.
    pub(super) fn refresh_labels_in_session(
        &self,
        account: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
        fence: &super::session_auth::SessionFence,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let due = |job: LabelRefresh| job.not_before <= now;
        if !self.contact_label_refresh(account).is_some_and(due) {
            return Ok(());
        }
        let _ = self.refresh_due_contact_labels(account, Some(permit));
        if self.store.runtime(account, "logout-epoch")? != fence.logout_epoch {
            bail!(codes::SESSION_SUPERSEDED);
        }
        Ok(())
    }

    /// Replace (or with `None`, remove) the account's job if it is still job `id`.
    fn update_contact_label_refresh(&self, account: &str, id: u64, job: Option<LabelRefresh>) {
        let mut jobs = self.label_refreshes();
        if jobs.get(account).is_some_and(|current| current.id == id) {
            match job {
                Some(job) => jobs.insert(account.to_owned(), job),
                None => jobs.remove(account),
            };
        }
    }

    /// Fetch the account's labels (CGI 639) and rewrite the profile's
    /// `contact_label` table from the reply, in reply order. The caller holds
    /// the account lock; with a `permit`, it is released during the request.
    /// Profile writes are checked first, so no request is sent whose reply
    /// can't be saved.
    pub(super) fn fetch_contact_labels(
        &self,
        account: &str,
        mut permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<Vec<ContactLabel>> {
        let options = self.write_options(account, RECEIPT_KEY)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let mut state = self.account_state(account)?;
        let mut request = |state: &mut wechat_protocol::AccountState| -> Result<Vec<u8>> {
            let rpc = labels::label_list_request(state)?;
            let upstream = self.account_upstream(account)?;
            match permit.as_deref_mut() {
                Some(permit) => {
                    permit.transfer(self, account, || upstream.contact_rpc_raw(state, &rpc))
                }
                None => upstream.contact_rpc_raw(state, &rpc),
            }
        };
        let raw = match request(&mut state) {
            Ok(raw) => raw,
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, &self.computer_name())?;
                request(&mut state)?
            }
            Err(error) => return Err(error),
        };
        self.save_state(account, &state)?;
        self.save_label_list(account, &raw, (&location, &keys, &options))
    }

    /// Fetch the label list again right after an accepted label edit, under
    /// the same guards as the edit: the reply is saved only to the session
    /// that is current when the request is sent, with the account lock held
    /// again. A rejected session is not renewed here; the caller queues a
    /// refresh for the account's tick instead.
    pub(super) fn refetch_contact_labels(
        &self,
        account: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<Vec<ContactLabel>> {
        let options = self.write_options(account, RECEIPT_KEY)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let fence = self.session_fence(account)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        let mut state = self.session_state(account, &fence)?;
        let rpc = labels::label_list_request(&state)?;
        let upstream = self.account_upstream(account)?;
        let raw = permit.transfer(self, account, || upstream.contact_rpc_raw(&mut state, &rpc))?;
        self.save_network_state(account, &state, &expected, &fence, desired.as_deref())?;
        self.save_label_list(account, &raw, (&location, &keys, &options))
    }

    /// Keep a label list reply and rewrite the profile's `contact_label`
    /// table from it, in reply order.
    fn save_label_list(
        &self,
        account: &str,
        raw: &[u8],
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
    ) -> Result<Vec<ContactLabel>> {
        // Keep the verified reply before decoding, so a decoder failure can
        // be investigated without asking WeChat again.
        self.store.put_runtime(
            account,
            RECEIPT_KEY,
            &self.vault.seal(account, RECEIPT_KEY, raw)?,
        )?;
        let fetched = labels::decode_label_list(raw)?;
        let rows: Vec<(u32, String)> = fetched
            .iter()
            .map(|label| (label.id, label.name.clone()))
            .collect();
        // Any queued fetch is now answered, whoever asked for it.
        self.drop_contact_label_refresh(account);
        if wechat_profile::replace_contact_labels(location, keys, &rows, options)? {
            self.store.append_event(
                account,
                &crate::ContactLabelsUpdatedEvent {
                    label_count: fetched.len(),
                },
            )?;
        }
        Ok(fetched)
    }

    /// Queue a label list refresh when a contact's saved label list (ModContact
    /// field 61) names a label the profile doesn't have, as the official
    /// client does. A list this build can't read names no labels.
    pub(super) fn queue_unknown_contact_labels(&self, account: &str, list: &str) -> Result<()> {
        let Ok(ids) = labels::parse_label_ids(list) else {
            return Ok(());
        };
        if ids.is_empty() {
            return Ok(());
        }
        let known: std::collections::HashSet<u32> = self
            .profile_reader(account)?
            .contact_labels()?
            .into_iter()
            .map(|label| label.id)
            .collect();
        if ids.iter().any(|id| !known.contains(id)) {
            self.queue_contact_label_refresh(account);
        }
        Ok(())
    }
}

impl Core {
    /// The account's labels as saved in the profile, in `sort_order_` order,
    /// and whether a refresh is queued. No network access.
    pub(crate) fn contact_labels_page(&self, account: &str) -> Result<Value> {
        let saved = self.profile_reader_owned(account)?.contact_labels()?;
        Ok(json!({
            "items": saved
                .iter()
                .map(|label| json!({"id":label.id,"name":label.name,"sortOrder":label.sort_order}))
                .collect::<Vec<_>>(),
            "refreshPending": self.contact_label_refresh(account).is_some(),
        }))
    }

    /// Add what a contact read carries besides the catalog row: relationship
    /// privacy, saved labels, gender and the other profile details. `saved`
    /// holds the profile rows of `contacts`, read with `reader`.
    pub(crate) fn annotate_contacts(
        &self,
        account: &str,
        own: Option<&str>,
        reader: &wechat_profile::ProfileReader,
        contacts: &mut [Value],
        saved: &BTreeMap<String, wechat_profile::Contact>,
    ) -> Result<()> {
        self.add_contact_privacy(account, own, reader, contacts, saved)?;
        self.add_contact_details(reader, contacts, saved)
    }

    /// Add each contact's saved labels as `labels: [{id, name}]`, in the
    /// order the contact's list names them, and its profile details (see
    /// `contact_profile`). Like the official client, an ID the saved label
    /// list doesn't have is left out: a label deleted on WeChat stays in the
    /// contact's stored list (WeChat may not send the contact again), and a
    /// label new to this account appears once the queued list fetch brings
    /// it. A contact without a saved list, or with one this build can't
    /// read, gets an empty array.
    fn add_contact_details(
        &self,
        reader: &wechat_profile::ProfileReader,
        contacts: &mut [Value],
        saved: &BTreeMap<String, wechat_profile::Contact>,
    ) -> Result<()> {
        if contacts.is_empty() {
            return Ok(());
        }
        let names = saved_label_names(reader);
        for item in contacts.iter_mut() {
            let Some(id) = item["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let contact = saved.get(&id);
            crate::contact_profile::add_profile_fields(item, contact);
            if contact.is_some() && crate::peer_classification::openim_peer(&id) {
                // A WeCom contact's gender is in its saved WeCom details.
                item["gender"] = json!(crate::peer_classification::saved_gender(reader, &id));
            }
            let ids = contact.map(saved_label_ids).unwrap_or_default();
            item["labels"] = Value::Array(
                ids.into_iter()
                    .filter_map(|id| names.get(&id).map(|name| json!({"id":id,"name":name})))
                    .collect(),
            );
        }
        Ok(())
    }
}

/// The profile's label names by ID. A label table this build can't read
/// leaves the names unknown; it never fails the read that wanted them.
pub(crate) fn saved_label_names(
    reader: &wechat_profile::ProfileReader,
) -> std::collections::HashMap<u32, String> {
    reader
        .contact_labels()
        .unwrap_or_default()
        .into_iter()
        .map(|label| (label.id, label.name))
        .collect()
}

/// Parse a saved comma-separated label-ID string; returns empty when invalid.
pub(crate) fn parse_saved_label_ids(list: &str) -> Vec<u32> {
    labels::parse_label_ids(list).unwrap_or_default()
}

/// A contact's saved label IDs in its list's order: empty when it has no
/// saved list, or one this build can't read.
pub(crate) fn saved_label_ids(contact: &wechat_profile::Contact) -> Vec<u32> {
    wechat_profile::contact_label_list(contact)
        .ok()
        .flatten()
        .map(|list| parse_saved_label_ids(&list))
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "contact_labels_tests.rs"]
mod tests;
