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
use wechat_protocol::openim::{self, OpenImCommand};
use wechat_protocol::wire::SyncCommand;

/// Labels are fetched in Simplified Chinese (maintainer decision, 2026-12-08):
/// the daemon has no display language to send.
const LABEL_LANGUAGE: &str = "zh_CN";
/// Age at which Linux refreshes a saved company label when it shows one.
const LABEL_REFRESH_SECONDS: i64 = 1800;
const MAX_ATTEMPTS: u8 = 8;
const JOBS_PER_PASS: usize = 10;
const LOOKUP_PREFIX: &str = "openim-refresh:";
const LABEL_PREFIX: &str = "openim-labels:";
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
            "projection.blocked",
            &json!({"batchId":id,"stream":"openim","commands":blockers}),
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
                let row = openim_contacts::contact_row(&record);
                wechat_profile::apply_openim_contact(&location, &keys, &row, &options)?;
                self.queue_openim_labels(account, &record.app_id, &record.desc_wording_id)?;
                if record.is_friend() {
                    // Settles a pending add or accept and clears the request's
                    // attention, as an ordinary contact's membership does.
                    self.settle_contact_relationship(account, &record.username, true, receipt)?;
                }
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
                self.queue_openim_lookup(account, &username, None)?;
                ("refresh_queued", username)
            }
        };
        self.store.append_event_once(
            account,
            &format!("openim-contact:{receipt}"),
            "contact.updated",
            &json!({"contactId":contact,"relationship":event,"source":"openim","origin":origin}),
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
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
    ) -> Result<usize> {
        if jobs.is_empty() || self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(0);
        }
        let now = chrono::Utc::now().timestamp();
        let mut done = 0;
        for (key, sealed) in jobs.into_iter().take(JOBS_PER_PASS) {
            let mut job: OpenImJob =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.epoch != self.store.runtime(account, "logout-epoch")? {
                // Queued under an earlier authorization; never use it after logout.
                self.store.clear_runtime(account, &key)?;
                continue;
            }
            if job.not_before > now {
                continue;
            }
            match self.run_openim_work(account, &job.work) {
                Ok(()) => {
                    self.store.clear_runtime(account, &key)?;
                    done += 1;
                }
                Err(_) => {
                    job.attempts = job.attempts.saturating_add(1);
                    if job.attempts >= MAX_ATTEMPTS {
                        self.store.clear_runtime(account, &key)?;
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
        Ok(done)
    }

    fn run_openim_work(&self, account: &str, work: &OpenImWork) -> Result<()> {
        let mut state = self.account_state(account)?;
        let result = self.openim_work_once(account, &mut state, work);
        let result = match result {
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, "agent-wechat WeCom contacts")?;
                self.openim_work_once(account, &mut state, work)
            }
            other => other,
        };
        self.save_state(account, &state)?;
        result
    }

    fn openim_work_once(
        &self,
        account: &str,
        state: &mut AccountState,
        work: &OpenImWork,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, "openim-work")?;
        let upstream = self.account_upstream(account)?;
        match work {
            OpenImWork::Lookup { username, .. } if username.ends_with("@im.chatroom") => {
                let raw = upstream
                    .contact_rpc_raw(state, &openim::chatroom_contact_request(username)?)?;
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
                let raw =
                    upstream.lookup_openim_contact_raw(state, username, None, saved.as_deref())?;
                self.keep_openim_receipt(account, LOOKUP_RECEIPT, &raw)?;
                let record = openim::decode_contact_reply(&raw, username)?;
                let row = openim_contacts::contact_row(&record);
                wechat_profile::apply_openim_contact(&location, &keys, &row, &options)?;
                self.queue_openim_labels(account, &record.app_id, &record.desc_wording_id)?;
            }
            OpenImWork::Labels {
                app_id,
                wording_ids,
            } => {
                let ids: Vec<&str> = wording_ids.iter().map(String::as_str).collect();
                let raw = upstream.contact_rpc_raw(
                    state,
                    &openim::resource_request(LABEL_LANGUAGE, app_id, &ids)?,
                )?;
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
