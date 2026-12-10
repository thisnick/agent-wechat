//! Applying WeCom (OpenIM) sync commands to the official profile, and the
//! follow-up work Linux 4.1.13.26 starts from them.
//!
//! - 400 replaces the contact row (`contact_row`) and queues company labels.
//! - 402 deletes the contact row and its friend-request rows.
//! - 403 writes the WeCom group's contact row.
//! - 404 is acknowledged at once; a queued lookup (CGI 881 for `@openim`, CGI
//!   407 for `@im.chatroom`) saves the current record.
//! - Unknown command IDs (Linux skips them, 401 included) and payloads that
//!   don't decode are skipped as handled with their raw bytes kept. Linux would
//!   write a partial row from a payload it fails to parse; this build
//!   deliberately writes nothing from one (maintainer decision, 2026-12-08).
//!
//! Lookups and label fetches are queued per contact, group or application in
//! the sidecar (operational records only; results go to the profile) and run
//! on the account's tick with growing retry delays, like remark lookups.
use super::*;
use wechat_protocol::openim::{self, OpenImCommand, OpenImContactRecord};
use wechat_protocol::wire::SyncCommand;

/// Labels are fetched in Simplified Chinese (maintainer decision, 2026-12-08):
/// the daemon has no display language to send.
const LABEL_LANGUAGE: &str = "zh_CN";
/// Age at which Linux refreshes a saved company label when it shows one.
const LABEL_REFRESH_SECONDS: i64 = 1800;
const MAX_ATTEMPTS: u8 = 8;
const JOBS_PER_PASS: usize = 10;
const LOOKUP_PREFIX: &str = "openim-refresh:";
/// `contact.flag` bit for a pinned chat, as for ordinary contacts.
const PIN_FLAG: u32 = 0x800;
/// `contact.flag` bit of a muted chat.
const MUTE_FLAG: u32 = 0x200;
/// Runtime key prefix of a synced record's staged pin and mute change.
const FLAG_CHANGE_PREFIX: &str = "openim-flag-change:";
const LABEL_PREFIX: &str = "openim-labels:";
const LABEL_FETCHED_PREFIX: &str = "openim-labels-fetched:";
const LOOKUP_RECEIPT: &str = "openim-lookup-receipt";
const RESOURCE_RECEIPT: &str = "openim-resource-receipt";

/// One queued WeCom follow-up request.
#[derive(Clone, Serialize, Deserialize)]
enum OpenImWork {
    /// Look up one contact (CGI 881) or group (CGI 407), optionally with the
    /// ticket of an incoming friend request.
    Lookup {
        username: String,
        ticket: Option<String>,
    },
    /// Fetch one application's company labels (CGI 453).
    Labels {
        app_id: String,
        wording_ids: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct OpenImJob {
    work: OpenImWork,
    epoch: Option<Vec<u8>>,
    attempts: u8,
    not_before: i64,
}

fn job_key(prefix: &str, name: &str) -> String {
    format!("{prefix}{:x}", Sha256::digest(name.as_bytes()))
}

impl Core {
    /// Apply one staged CGI 15031 page (read with the contact drain's pages by
    /// `project_contact_pending`). Returns the held-batch report when a
    /// command couldn't be applied.
    pub(super) fn project_openim_page(
        &self,
        account: &str,
        id: &str,
        raw: &[u8],
    ) -> Result<Option<Value>> {
        let page: openim_sync::OpenImPage = serde_json::from_slice(raw)?;
        let mut blockers = Vec::new();
        for (index, command) in page.commands.iter().enumerate() {
            let receipt = format!("projected:{id}:{index}");
            if self.store.runtime(account, &receipt)?.is_some() {
                continue;
            }
            if let Err(error) = self.apply_openim_command(account, command, &receipt, "openim_sync")
            {
                if blockers.len() < 50 {
                    blockers.push(held_batches::held_command(command.id, &error));
                }
            }
        }
        if blockers.is_empty() {
            self.store.finish_sync(account, id)?;
            return Ok(None);
        }
        self.store.block_sync(account, id)?;
        self.store.append_event_once(
            account,
            &format!("blocked:{id}"),
            &wechat_store::Diagnostic::new(
                wechat_store::EventKind::ProjectionBlocked,
                json!({"batchId":id,"stream":"openim","commands":blockers}),
            ),
        )?;
        Ok(Some(
            json!({"batchId":id,"stream":"openim","commands":blockers}),
        ))
    }

    /// Apply one WeCom command from either stream and record its receipt.
    pub(super) fn apply_openim_command(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        let decoded = match openim::decode_command(command) {
            Ok(Some(decoded)) => decoded,
            Ok(None) => {
                return self.skip_openim_command(
                    account,
                    command,
                    receipt,
                    origin,
                    "unsupported_sync_control",
                )
            }
            Err(_) => {
                return self.skip_openim_command(
                    account,
                    command,
                    receipt,
                    origin,
                    "invalid_sync_control_metadata",
                )
            }
        };
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        let (event, contact) = match decoded {
            OpenImCommand::ModContact(record) => {
                self.save_openim_record(account, &record, receipt, Some(receipt))?;
                ("saved", record.username)
            }
            OpenImCommand::DelContact(username) => {
                wechat_profile::delete_openim_contact(&location, &keys, &username, &options)?;
                self.settle_contact_relationship(account, &username, false, receipt)?;
                ("removed", username)
            }
            OpenImCommand::ModChatroom(record) => {
                let row = openim_contacts::chatroom_row(&record);
                wechat_profile::apply_openim_chatroom(&location, &keys, &row, &options)?;
                ("saved", record.username)
            }
            OpenImCommand::Refresh(username) => {
                // Linux looks up only `@openim` (CGI 881) and `@im.chatroom`
                // (CGI 407) names; a customer-service ID is left alone.
                if username.ends_with("@openim") || username.ends_with("@im.chatroom") {
                    self.queue_openim_lookup(account, &username, None)?;
                    ("refresh_queued", username)
                } else {
                    ("refresh_skipped", username)
                }
            }
        };
        self.store.append_event_once(
            account,
            &format!("openim-contact:{receipt}"),
            &crate::ContactUpdatedEvent {
                origin: Some(origin.to_owned()),
                relationship: Some(event.to_owned()),
                source: Some(crate::ContactChangeSource::Openim),
                ..crate::ContactUpdatedEvent::of(&contact)
            },
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    /// Save one WeCom contact record as Linux does: replace the row, move the
    /// chat in the chat list when the pin bit changed, fetch the company
    /// label, and finish operations the record now shows. `receipt` names a
    /// synced command 400; a lookup (a CGI 881 reply or a search) has none
    /// and doesn't settle friend requests, which key their staged writes by
    /// receipt.
    pub(in crate::runtime) fn save_openim_record(
        &self,
        account: &str,
        record: &OpenImContactRecord,
        intent: &str,
        receipt: Option<&str>,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, intent)?;
        let (changed, time) = self.openim_flag_change(account, record, receipt)?;
        let row = openim_contacts::contact_row(record);
        wechat_profile::apply_openim_contact(&location, &keys, &row, &options)?;
        if changed & PIN_FLAG != 0 {
            wechat_profile::apply_openim_pin_transition(
                &location,
                &keys,
                &record.username,
                time,
                &options,
            )?;
        }
        if changed != 0 {
            // The chat's pinned or muted state changed, from this account or
            // another device.
            let key = match receipt {
                Some(receipt) => format!("thread-openim:{receipt}"),
                None => format!("thread-openim:{}", uuid::Uuid::new_v4()),
            };
            self.store.append_event_once(
                account,
                &key,
                &crate::ThreadUpdatedEvent {
                    origin: Some("contact_sync".into()),
                    refetch_required: Some(true),
                    ..crate::ThreadUpdatedEvent::of(&record.username)
                },
            )?;
            if let Some(receipt) = receipt {
                self.store
                    .clear_runtime(account, &format!("{FLAG_CHANGE_PREFIX}{receipt}"))?;
            }
        }
        self.queue_openim_labels(account, &record.app_id, &record.desc_wording_id)?;
        if let Some(receipt) = receipt {
            // A friend settles a pending add or accept and clears the
            // request's attention; a record without the friend bit settles a
            // pending removal, as an ordinary contact's membership does.
            self.settle_contact_relationship(
                account,
                &record.username,
                record.is_friend(),
                receipt,
            )?;
        }
        self.settle_wecom_contact_edits(account, record)
    }

    /// The pin and mute bits `record` changes, and the time a pin change
    /// moves the chat to. For a synced command both are staged under its
    /// receipt before the row is written, so a restart between the contact
    /// and chat-list writes replays them instead of finding no change.
    fn openim_flag_change(
        &self,
        account: &str,
        record: &OpenImContactRecord,
        receipt: Option<&str>,
    ) -> Result<(u32, u32)> {
        let key = receipt.map(|receipt| format!("{FLAG_CHANGE_PREFIX}{receipt}"));
        if let Some(key) = &key {
            if let Some(raw) = self.store.runtime(account, key)? {
                return Ok(serde_json::from_slice(&raw)?);
            }
        }
        let before = self
            .profile_reader_owned(account)?
            .contact(&record.username)
            .ok()
            .and_then(|contact| match contact.raw_fields.get("flag") {
                Some(wechat_profile::SqlValue::Integer(value)) => value.parse::<u32>().ok(),
                _ => None,
            });
        let changed = before.map_or(0, |flag| flag ^ record.flag) & (PIN_FLAG | MUTE_FLAG);
        let time = u32::try_from(chrono::Utc::now().timestamp()).unwrap_or(u32::MAX);
        if let (Some(key), true) = (&key, changed != 0) {
            self.store
                .put_runtime(account, key, &serde_json::to_vec(&(changed, time))?)?;
        }
        Ok((changed, time))
    }

    fn skip_openim_command(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
        reason: &'static str,
    ) -> Result<()> {
        let mut blocked = sync_projection::command_blocker(command);
        blocked.classification = "openim_contact";
        blocked.reason = reason;
        self.skip_unsupported_command(account, command, receipt, origin, &blocked)
    }

    /// Queue a lookup of one WeCom contact or group. An incoming friend
    /// request passes its ticket, as Linux's lookup on receipt does.
    pub(super) fn queue_openim_lookup(
        &self,
        account: &str,
        username: &str,
        ticket: Option<&str>,
    ) -> Result<()> {
        let work = OpenImWork::Lookup {
            username: username.to_owned(),
            ticket: ticket.map(str::to_owned),
        };
        self.put_openim_job(account, &job_key(LOOKUP_PREFIX, username), work)
    }

    /// Queue company labels for one contact's application, merging with any
    /// fetch already queued for it. Linux fetches labels after every 400.
    pub(super) fn queue_openim_labels(
        &self,
        account: &str,
        app_id: &str,
        wording_id: &str,
    ) -> Result<()> {
        if app_id.is_empty() || wording_id.is_empty() {
            return Ok(());
        }
        let key = job_key(LABEL_PREFIX, app_id);
        let mut wording_ids = match self.store.runtime(account, &key)? {
            Some(sealed) => match serde_json::from_slice::<OpenImJob>(
                &self.vault.open_record(account, &key, &sealed)?,
            )?
            .work
            {
                OpenImWork::Labels { wording_ids, .. } => wording_ids,
                OpenImWork::Lookup { .. } => Vec::new(),
            },
            None => Vec::new(),
        };
        if !wording_ids.iter().any(|id| id == wording_id) {
            wording_ids.push(wording_id.to_owned());
        }
        let work = OpenImWork::Labels {
            app_id: app_id.to_owned(),
            wording_ids,
        };
        self.put_openim_job(account, &key, work)
    }

    /// Queue a company-label fetch when a WeCom contact's label is read and
    /// isn't saved or is at least 30 minutes old, as Linux's
    /// `GetSingleResource` does when it shows one.
    pub(crate) fn refresh_stale_openim_label(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        openim: &wechat_profile::PeerOpenImMetadata,
    ) -> Result<()> {
        let (Some(app_id), Some(wording_id)) =
            (openim.app_id.as_deref(), openim.wording_id.as_deref())
        else {
            return Ok(());
        };
        let lang_id = openim::language_id(LABEL_LANGUAGE);
        let updated = reader.openim_wording_update_time(app_id, lang_id, wording_id)?;
        let now = chrono::Utc::now().timestamp();
        if updated.is_some_and(|time| now - time < LABEL_REFRESH_SECONDS) {
            return Ok(());
        }
        if self
            .store
            .runtime(account, &job_key(LABEL_PREFIX, app_id))?
            .is_some()
        {
            return Ok(());
        }
        // A fetch that ran recently and still left the label out is not
        // repeated on every read.
        let fetched = self
            .store
            .runtime(account, &job_key(LABEL_FETCHED_PREFIX, app_id))?;
        let fetched_at = fetched
            .and_then(|raw| String::from_utf8(raw).ok())
            .and_then(|text| text.parse::<i64>().ok());
        if fetched_at.is_some_and(|time| now - time < LABEL_REFRESH_SECONDS) {
            return Ok(());
        }
        self.queue_openim_labels(account, app_id, wording_id)
    }

    fn put_openim_job(&self, account: &str, key: &str, work: OpenImWork) -> Result<()> {
        let job = OpenImJob {
            work,
            epoch: self.store.runtime(account, "logout-epoch")?,
            attempts: 0,
            not_before: 0,
        };
        self.store.put_runtime(
            account,
            key,
            &self.vault.seal(account, key, &serde_json::to_vec(&job)?)?,
        )?;
        self.wake_account(account);
        Ok(())
    }

    /// Run due WeCom lookups and label fetches on the account's tick, from
    /// the queue rows `refresh_contact_remarks` read. A failure keeps the job
    /// with a growing delay and ends this pass.
    pub(super) fn run_openim_jobs(
        &self,
        account: &str,
        jobs: Vec<(String, Vec<u8>)>,
        mut permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<usize> {
        if jobs.is_empty() || self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(0);
        }
        let now = chrono::Utc::now().timestamp();
        let mut done = 0;
        for (key, sealed) in jobs.into_iter().take(JOBS_PER_PASS) {
            let Ok(mut job) = self.open_openim_job(account, &key, &sealed) else {
                // A record this build can't read never blocks the queue.
                self.store.clear_runtime(account, &key)?;
                self.store.append_event(
                    account,
                    &wechat_store::Diagnostic::new(
                        wechat_store::EventKind::ContactsOpenimJob,
                        json!({"state":"unreadable"}),
                    ),
                )?;
                continue;
            };
            if job.epoch != self.store.runtime(account, "logout-epoch")? {
                // Queued under an earlier authorization; never use it after logout.
                self.store.clear_runtime(account, &key)?;
                continue;
            }
            if job.not_before > now {
                continue;
            }
            let result = self.run_openim_work(account, &job.work, permit.as_deref_mut());
            // A newer change merged into this job while it ran keeps it queued.
            if self.store.runtime(account, &key)?.as_deref() != Some(sealed.as_slice()) {
                continue;
            }
            job.attempts = job.attempts.saturating_add(u8::from(result.is_err()));
            if let Err(error) = &result {
                self.record_openim_job_failure(account, &job, error)?;
            }
            if result.is_ok() || job.attempts >= MAX_ATTEMPTS {
                self.finish_openim_job(account, &key, &job.work, now)?;
                done += usize::from(result.is_ok());
                continue;
            }
            job.not_before = now + (30i64 << (job.attempts - 1)).min(3600);
            // Re-queue at the back, so jobs waiting out a delay don't keep
            // newer ones out of the shared read window.
            self.store.clear_runtime(account, &key)?;
            self.store.put_runtime(
                account,
                &key,
                &self.vault.seal(account, &key, &serde_json::to_vec(&job)?)?,
            )?;
            break;
        }
        Ok(done)
    }

    /// Record a failed WeCom job with its kind and WeChat's code, never the
    /// person, so a stuck lookup or label fetch can be seen.
    fn record_openim_job_failure(
        &self,
        account: &str,
        job: &OpenImJob,
        error: &anyhow::Error,
    ) -> Result<()> {
        let kind = match job.work {
            OpenImWork::Lookup { .. } => "lookup",
            OpenImWork::Labels { .. } => "labels",
        };
        let code = wechat_protocol::ServiceRejected::find(error)
            .map(|failure| failure.code)
            .or_else(|| {
                error
                    .downcast_ref::<wechat_protocol::OpenImServiceError>()
                    .map(|failure| failure.service_code)
            });
        let state = if job.attempts >= MAX_ATTEMPTS {
            "dropped"
        } else {
            "retrying"
        };
        self.store.append_event(
            account,
            &wechat_store::Diagnostic::new(
                wechat_store::EventKind::ContactsOpenimJob,
                json!({
                    "work": kind,
                    "state": state,
                    "attempts": job.attempts,
                    "serviceCode": code,
                    "error": wechat_error::ErrorCode::of(error).map(|code| code.to_string()),
                }),
            ),
        )?;
        Ok(())
    }

    fn open_openim_job(&self, account: &str, key: &str, sealed: &[u8]) -> Result<OpenImJob> {
        Ok(serde_json::from_slice(
            &self.vault.open_record(account, key, sealed)?,
        )?)
    }

    /// Remove a finished or abandoned job. A label fetch also records when it
    /// ran, so reads don't queue it again within Linux's 30-minute refresh.
    fn finish_openim_job(
        &self,
        account: &str,
        key: &str,
        work: &OpenImWork,
        now: i64,
    ) -> Result<()> {
        self.store.clear_runtime(account, key)?;
        if let OpenImWork::Labels { app_id, .. } = work {
            self.store.put_runtime(
                account,
                &job_key(LABEL_FETCHED_PREFIX, app_id),
                now.to_string().as_bytes(),
            )?;
        }
        Ok(())
    }

    fn run_openim_work(
        &self,
        account: &str,
        work: &OpenImWork,
        mut permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<()> {
        let mut state = self.account_state(account)?;
        let result = self.openim_work_once(account, &mut state, work, permit.as_deref_mut());
        let result = match result {
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, "agent-wechat WeCom contacts")?;
                self.openim_work_once(account, &mut state, work, permit)
            }
            other => other,
        };
        self.save_state(account, &state)?;
        result
    }

    /// Send one request with the account lock released, as the tick's other
    /// network work does, so reads and sends don't wait behind it.
    fn over_network<T>(
        &self,
        account: &str,
        permit: &mut Option<&mut crate::account_network::AccountNetworkPermit>,
        call: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        match permit {
            Some(permit) => permit.transfer(self, account, call),
            None => call(),
        }
    }

    fn openim_work_once(
        &self,
        account: &str,
        state: &mut AccountState,
        work: &OpenImWork,
        mut permit: Option<&mut crate::account_network::AccountNetworkPermit>,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, "openim-work")?;
        let upstream = self.account_upstream(account)?;
        match work {
            OpenImWork::Lookup { username, .. } if username.ends_with("@im.chatroom") => {
                let rpc = openim::chatroom_contact_request(username)?;
                let raw = self.over_network(account, &mut permit, || {
                    upstream.contact_rpc_raw(state, &rpc)
                })?;
                self.keep_openim_receipt(account, LOOKUP_RECEIPT, &raw)?;
                let record = openim::decode_chatroom_contact(&raw, username)?;
                let row = openim_contacts::chatroom_row(&record);
                wechat_profile::apply_openim_chatroom(&location, &keys, &row, &options)?;
            }
            OpenImWork::Lookup { username, ticket } => {
                // Linux sends the saved ticket only for a non-friend.
                let saved = match ticket {
                    Some(ticket) => Some(ticket.clone()),
                    None => self
                        .profile_reader_owned(account)?
                        .openim_details(username)?
                        .filter(|details| {
                            details.local_type == 6 && !details.antispam_ticket.is_empty()
                        })
                        .map(|details| details.antispam_ticket),
                };
                let raw = self.over_network(account, &mut permit, || {
                    upstream.lookup_openim_contact_raw(state, username, None, saved.as_deref())
                })?;
                self.keep_openim_receipt(account, LOOKUP_RECEIPT, &raw)?;
                let record = openim::decode_contact_reply(&raw, username)?;
                self.save_openim_record(account, &record, "openim-work", None)?;
            }
            OpenImWork::Labels {
                app_id,
                wording_ids,
            } => {
                let ids: Vec<&str> = wording_ids.iter().map(String::as_str).collect();
                let rpc = openim::resource_request(LABEL_LANGUAGE, app_id, &ids)?;
                let raw = self.over_network(account, &mut permit, || {
                    upstream.contact_rpc_raw(state, &rpc)
                })?;
                self.keep_openim_receipt(account, RESOURCE_RECEIPT, &raw)?;
                let rows = openim_contacts::resource_rows(
                    openim::language_id(LABEL_LANGUAGE),
                    app_id,
                    &openim::decode_resource(&raw)?,
                    chrono::Utc::now().timestamp(),
                );
                wechat_profile::save_openim_resource(&location, &keys, &rows, &options)?;
            }
        }
        Ok(())
    }

    /// Keep the verified reply before decoding, so a decoder failure can be
    /// investigated without asking WeChat again.
    fn keep_openim_receipt(&self, account: &str, key: &str, raw: &[u8]) -> Result<()> {
        self.store
            .put_runtime(account, key, &self.vault.seal(account, key, raw)?)
    }
}
