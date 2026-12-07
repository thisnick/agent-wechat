//! Contact labels ("tags"), stored where the official Linux client keeps them:
//! the account's labels in `contact.db` `contact_label`, a contact's label IDs
//! in its `extra_buffer` field 30 (copied from ModContact field 61).
//!
//! WeChat pushes nothing when the label list changes, so the list is fetched
//! (CGI 639) at the points the official client fetches it: once after the
//! account connects, when a contact names a label the profile doesn't have,
//! and on request. The refresh queue below is operational state only (one
//! sealed record, removed once a fetch settles); the labels themselves are
//! saved in the official profile, and the last list reply is kept sealed as a
//! raw receipt.
use super::*;
use wechat_profile::{KeyFile, ProfileLocation, WriteOptions};
use wechat_protocol::contact_labels::{self as labels, ContactLabel};
use wechat_protocol::ContactRecord;

/// Runtime key of the queued label list refresh.
const REFRESH_KEY: &str = "contact-labels-refresh";
/// Runtime key of the sealed raw CGI 639 reply last applied.
const RECEIPT_KEY: &str = "contact-labels-receipt";
/// Runtime key holding the process token of the last start-up refresh.
const BOOT_KEY: &str = "contact-labels-boot";
/// Retry delays grow from 30 seconds to an hour; the job is dropped after
/// this many failed attempts. The next trigger queues it again.
const MAX_ATTEMPTS: u8 = 8;

/// A token unique to this daemon process, so the list is fetched once after
/// each start, like the official client's fetch at initialization.
fn boot_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

#[derive(Serialize, Deserialize)]
struct LabelRefresh {
    source: String,
    epoch: Option<Vec<u8>>,
    attempts: u8,
    #[serde(default)]
    not_before: i64,
    /// Why the last attempt failed, kept for diagnosis.
    #[serde(default)]
    last_error: Option<String>,
}

impl Core {
    fn put_contact_label_refresh(&self, account: &str, job: &LabelRefresh) -> Result<()> {
        self.store.put_runtime(
            account,
            REFRESH_KEY,
            &self
                .vault
                .seal(account, REFRESH_KEY, &serde_json::to_vec(job)?)?,
        )
    }

    fn contact_label_refresh(&self, account: &str) -> Result<Option<LabelRefresh>> {
        self.store
            .runtime(account, REFRESH_KEY)?
            .map(|sealed| {
                Ok(serde_json::from_slice(&self.vault.open_record(
                    account,
                    REFRESH_KEY,
                    &sealed,
                )?)?)
            })
            .transpose()
    }

    /// Queue a label list refresh on the account's tick. Repeated triggers
    /// share one job, and a job already waiting out a retry delay keeps it.
    pub(crate) fn queue_contact_label_refresh(&self, account: &str, source: &str) -> Result<()> {
        let epoch = self.store.runtime(account, "logout-epoch")?;
        if self
            .contact_label_refresh(account)?
            .is_some_and(|job| job.epoch == epoch)
        {
            return Ok(());
        }
        self.put_contact_label_refresh(
            account,
            &LabelRefresh {
                source: source.to_owned(),
                epoch,
                attempts: 0,
                not_before: 0,
                last_error: None,
            },
        )?;
        self.wake_account(account);
        Ok(())
    }

    /// Run a due queued refresh, queueing the once-per-start fetch first.
    /// Local repair passes `allow_fetch = false` and does nothing. A failure
    /// keeps the job with a growing delay and its reason.
    pub(super) fn refresh_due_contact_labels(
        &self,
        account: &str,
        allow_fetch: bool,
        permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<bool> {
        if !allow_fetch {
            return Ok(false);
        }
        if self.store.runtime(account, BOOT_KEY)?.as_deref() != Some(boot_token().as_bytes()) {
            self.store
                .put_runtime(account, BOOT_KEY, boot_token().as_bytes())?;
            self.queue_contact_label_refresh(account, "connected")?;
        }
        let Some(mut job) = self.contact_label_refresh(account)? else {
            return Ok(false);
        };
        if job.epoch != self.store.runtime(account, "logout-epoch")? {
            // Queued under an earlier authorization; never use it after logout.
            self.store.clear_runtime(account, REFRESH_KEY)?;
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp();
        if job.not_before > now {
            return Ok(false);
        }
        let source = job.source.clone();
        match self.fetch_contact_labels(account, permit) {
            Ok(_) => {
                self.clear_contact_label_refresh(account, &source)?;
                Ok(true)
            }
            Err(error) => {
                job.attempts = job.attempts.saturating_add(1);
                job.last_error = Some(wechat_error::ErrorCode::of(&error).map_or_else(
                    || "contact_labels_fetch_failed".into(),
                    |code| code.to_string(),
                ));
                if job.attempts >= MAX_ATTEMPTS {
                    self.clear_contact_label_refresh(account, &source)?;
                } else {
                    job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
                    self.put_contact_label_refresh(account, &job)?;
                }
                Ok(false)
            }
        }
    }

    fn clear_contact_label_refresh(&self, account: &str, source: &str) -> Result<()> {
        if self
            .contact_label_refresh(account)?
            .is_some_and(|current| current.source == source)
        {
            self.store.clear_runtime(account, REFRESH_KEY)?;
        }
        Ok(())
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
                    .renew_session(&state, "agent-wechat contact labels")?;
                request(&mut state)?
            }
            Err(error) => return Err(error),
        };
        // Keep the verified reply before decoding, so a decoder failure can
        // be investigated without asking WeChat again.
        self.store.put_runtime(
            account,
            RECEIPT_KEY,
            &self.vault.seal(account, RECEIPT_KEY, &raw)?,
        )?;
        self.save_state(account, &state)?;
        let fetched = labels::decode_label_list(&raw)?;
        let rows: Vec<(u32, String)> = fetched
            .iter()
            .map(|label| (label.id, label.name.clone()))
            .collect();
        if wechat_profile::replace_contact_labels(&location, &keys, &rows, &options)? {
            self.store.append_event(
                account,
                "contacts.labels.updated",
                &json!({"labelCount":fetched.len()}),
            )?;
        }
        Ok(fetched)
    }

    /// Save a received contact's label list (ModContact field 61) after its
    /// other fields. A version-controlled list is left to the exact lookup
    /// that controlled updates already queue (`allow_controlled` is true only
    /// for that lookup's reply). A list naming a label the profile doesn't
    /// have queues a label list refresh, as the official client does.
    ///
    /// The rest of the contact is already saved, so a label list this build
    /// can't save never holds the command: it is recorded in an
    /// `account.control_observed` event and skipped; the command's raw bytes
    /// stay in its sync receipt.
    pub(crate) fn save_contact_label_list(
        &self,
        account: &str,
        target: (&ProfileLocation, &KeyFile, &WriteOptions),
        contact: &ContactRecord,
        allow_controlled: bool,
        source: &str,
    ) -> Result<()> {
        if let Err(error) =
            self.try_save_contact_label_list(account, target, contact, allow_controlled, source)
        {
            let code = wechat_error::ErrorCode::of(&error).map_or_else(
                || "contact_label_list_unsaved".into(),
                |code| code.to_string(),
            );
            self.store.append_event_once(
                account,
                &format!("contact-labels-unsaved:{source}:{}", contact.username),
                "account.control_observed",
                &json!({"classification":"contact_label_list_unsaved","contactId":contact.username,"reason":code}),
            )?;
        }
        Ok(())
    }

    fn try_save_contact_label_list(
        &self,
        account: &str,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        contact: &ContactRecord,
        allow_controlled: bool,
        source: &str,
    ) -> Result<()> {
        let Some(list) = labels::contact_label_list(contact)? else {
            return Ok(());
        };
        if !allow_controlled
            && wechat_protocol::controlled_contact_fields(&contact.raw)?.contains(&61)
        {
            return Ok(());
        }
        wechat_profile::apply_contact_label_list(
            location,
            keys,
            &contact.username,
            &list,
            options,
        )?;
        let Ok(ids) = labels::parse_label_ids(&list) else {
            // Saved verbatim like the official client; an unreadable list
            // can't name labels to look for.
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
            self.queue_contact_label_refresh(account, source)?;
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
            "refreshPending": self.store.runtime(account, REFRESH_KEY)?.is_some(),
        }))
    }

    /// Add what a contact read carries besides the catalog row: relationship
    /// privacy and saved labels.
    pub(crate) fn annotate_contacts(
        &self,
        account: &str,
        own: Option<&str>,
        reader: &wechat_profile::ProfileReader,
        contacts: &mut [Value],
    ) -> Result<()> {
        self.add_contact_privacy(account, own, reader, contacts)?;
        self.add_contact_labels(reader, contacts)
    }

    /// Add each contact's saved labels as `labels: [{id, name}]`, in the
    /// order the contact's list names them. A label the profile's list
    /// doesn't have yet has a null name. A contact without a saved list, or
    /// with one this build can't read, gets an empty array.
    fn add_contact_labels(
        &self,
        reader: &wechat_profile::ProfileReader,
        contacts: &mut [Value],
    ) -> Result<()> {
        if contacts.is_empty() {
            return Ok(());
        }
        // A label table this build can't read leaves the names unknown; it
        // never fails the contact read itself.
        let names: std::collections::HashMap<u32, String> = reader
            .contact_labels()
            .unwrap_or_default()
            .into_iter()
            .map(|label| (label.id, label.name))
            .collect();
        for item in contacts.iter_mut() {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let ids = match reader.contact(id) {
                Ok(contact) => wechat_profile::contact_label_list(&contact)
                    .ok()
                    .flatten()
                    .and_then(|list| labels::parse_label_ids(&list).ok())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            item["labels"] = Value::Array(
                ids.into_iter()
                    .map(|id| json!({"id":id,"name":names.get(&id)}))
                    .collect(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "contact_labels_tests.rs"]
mod tests;
