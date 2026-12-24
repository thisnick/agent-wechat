//! Group version notifications schedule read-only reconciliation. Unknown
//! controls stay in the sync journal; refresh completion never resubmits edits.
use super::*;
use anyhow::ensure;
use wechat_error::codes;
use wechat_profile::{GroupProjection, RawFields, SqlValue};
use wechat_protocol::{protobuf as p, ContactRecord, MetadataReply};

/// Groups refreshed per pass. Each group makes up to three sequential metadata
/// requests (contact, member roster, detail), so 5 groups caps one pass at at
/// most 15 requests — comparable to `contact_remarks::LOOKUPS_PER_PASS` (10)
/// and `big_xml::EXPANSIONS_PER_PASS` (4) — while returning to the account loop
/// between passes so sync projection, sends and other queues are not starved.
const GROUPS_PER_PASS: usize = 5;
/// A failing refresh moves to `incoming-group-held:` after this many attempts
/// and emits `group.refresh_blocked`.
const MAX_ATTEMPTS: u8 = 3;
/// Initial retry delay in seconds after a failed refresh attempt; doubles on
/// the next failure (5 s, then 10 s before moving to `held:` on attempt 3) so
/// one failing group does not block healthy groups queued behind it.
const RETRY_BACKOFF_BASE_SECONDS: i64 = 5;

/// Fails when a reply says that WeChat ended the session. Other codes are left
/// to the reply's decoder.
fn session_accepted(raw: &[u8]) -> Result<()> {
    use wechat_protocol::{Service, ServiceRejected};
    let code = p::decode(raw).and_then(|fields| p::base_code(&fields));
    ensure!(
        !matches!(code, Ok(ServiceRejected::SESSION_REJECTED)),
        ServiceRejected::new(Service::Room, ServiceRejected::SESSION_REJECTED)
    );
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Refresh {
    group: String,
    source: String,
    origin: String,
    members: bool,
    detail: bool,
    member_version: u32,
    detail_version: u32,
    #[serde(
        default,
        deserialize_with = "crate::media::plan_bytes::option::deserialize"
    )]
    epoch: Option<Vec<u8>>,
    attempts: u8,
    #[serde(
        default,
        deserialize_with = "crate::media::plan_bytes::option::deserialize"
    )]
    contact_raw: Option<Vec<u8>>,
    #[serde(
        default,
        deserialize_with = "crate::media::plan_bytes::option::deserialize"
    )]
    roster_raw: Option<Vec<u8>>,
    #[serde(
        default,
        deserialize_with = "crate::media::plan_bytes::option::deserialize"
    )]
    detail_raw: Option<Vec<u8>>,
    #[serde(
        default,
        deserialize_with = "crate::media::plan_bytes::option::deserialize"
    )]
    contact_revision: Option<Vec<u8>>,
    #[serde(default)]
    not_before: i64,
}
impl Refresh {
    fn has_owned_responses(&self) -> bool {
        self.contact_raw.is_some()
            && (!self.members || self.roster_raw.is_some())
            && (!self.detail || self.detail_raw.is_some())
    }
}
struct GroupRefreshSession<'a> {
    permit: &'a mut crate::account_network::AccountNetworkPermit,
    fence: &'a SessionFence,
    desired: Option<&'a [u8]>,
}
fn retry_backoff_seconds(attempts: u8) -> i64 {
    let shift = u32::from(attempts.saturating_sub(1)).min(8);
    RETRY_BACKOFF_BASE_SECONDS << shift
}
fn is_session_ended(error: &anyhow::Error) -> bool {
    wechat_protocol::AccountInterrupted::find(error).is_some()
        || codes::SESSION_SUPERSEDED.is_in(error)
        || codes::PUSH_SESSION_SUPERSEDED.is_in(error)
        || error
            .chain()
            .any(|cause| cause.to_string() == "account runtime stopped")
}
fn key(receipt: &str) -> String {
    format!(
        "incoming-group-pending:{:x}",
        Sha256::digest(receipt.as_bytes())
    )
}
/// Response bodies a refresh replaced after the group changed again, one copy
/// per replacement. Raw replies for investigation; nothing reads them back.
fn superseded(key: &str, attempts: u8) -> String {
    format!("{}:{attempts}", key.replace("pending:", "superseded:"))
}
fn done(receipt: &str) -> String {
    format!(
        "incoming-group-done:{:x}",
        Sha256::digest(receipt.as_bytes())
    )
}
fn scalar(fields: &[p::Field], field: u32) -> Result<Option<u32>> {
    match p::optional(fields, field)? {
        None => Ok(None),
        Some(p::Value::Varint(n)) => Ok(Some(u32::try_from(*n)?)),
        _ => bail!(codes::INVALID_GROUP_METADATA),
    }
}
impl Core {
    /// Returns whether a known version signal is still awaiting reconciliation.
    pub(super) fn queue_incoming_group(
        &self,
        account: &str,
        contact: &ContactRecord,
        receipt: &str,
        origin: &str,
    ) -> Result<bool> {
        let f = p::decode(&contact.raw)?;
        let member_version = scalar(&f, 53)?.unwrap_or_default();
        let detail_version = scalar(&f, 64)?.unwrap_or_default();
        let members = member_version > 0 || p::optional_data(&f, 57)?.is_some();
        let detail = detail_version > 0;
        if !members && !detail {
            return Ok(false);
        }
        if self.store.runtime(account, &done(receipt))?.is_some() {
            return Ok(false);
        }
        let key = key(receipt);
        if self
            .store
            .runtime(account, &key.replace("pending:", "held:"))?
            .is_some()
        {
            return Ok(true);
        }
        if self.store.runtime(account, &key)?.is_none() {
            let job = Refresh {
                group: contact.username.clone(),
                source: receipt.into(),
                origin: origin.into(),
                members,
                detail,
                member_version,
                detail_version,
                epoch: self.store.runtime(account, "logout-epoch")?,
                attempts: 0,
                contact_raw: None,
                roster_raw: None,
                detail_raw: None,
                contact_revision: None,
                not_before: 0,
            };
            self.save_incoming_group(account, &key, &job)?;
            self.wake_account(account);
        }
        Ok(true)
    }
    fn save_incoming_group(&self, account: &str, key: &str, job: &Refresh) -> Result<()> {
        self.store.put_runtime(
            account,
            key,
            &self.vault.seal(account, key, &serde_json::to_vec(job)?)?,
        )
    }
    pub(super) fn group_read<F>(
        &self,
        account: &str,
        epoch: Option<&[u8]>,
        read: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce(&mut AccountState) -> Result<Vec<u8>>,
    {
        let mut state = self.account_state(account)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        ensure!(
            self.store.runtime(account, "logout-epoch")?.as_deref() == epoch
                && self
                    .store
                    .saved_login_authorization_current(account, &expected, epoch)?,
            codes::AUTHORIZATION_GENERATION_CHANGED
        );
        let raw = read(&mut state)?;
        self.check_state_profile(account, &state)?;
        let sealed = self
            .vault
            .seal(account, "account-state", &serde_json::to_vec(&state)?)?;
        self.store
            .save_push_authorization(account, &sealed, &expected, epoch)?;
        session_accepted(&raw)?;
        Ok(raw)
    }
    fn group_read_with_permit<F>(
        &self,
        account: &str,
        epoch: Option<&[u8]>,
        session: Option<&mut GroupRefreshSession<'_>>,
        read: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce(&Arc<dyn crate::upstream::Upstream>, &mut AccountState) -> Result<Vec<u8>>,
    {
        let (active_fence, active_desired, permit) = match session {
            Some(session) => (
                session.fence.clone(),
                session.desired.map(ToOwned::to_owned),
                Some(&mut *session.permit),
            ),
            None => (
                self.session_fence(account)?,
                self.store.runtime(account, "desired")?,
                None,
            ),
        };
        let mut state = self.session_state(account, &active_fence)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        ensure!(
            self.store.runtime(account, "logout-epoch")?.as_deref() == epoch
                && self
                    .store
                    .saved_login_authorization_current(account, &expected, epoch)?,
            codes::AUTHORIZATION_GENERATION_CHANGED
        );
        let before_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
        let upstream = self.account_upstream(account)?;
        let raw = match permit {
            Some(permit) => permit.transfer(self, account, || read(&upstream, &mut state))?,
            None => read(&upstream, &mut state)?,
        };
        ensure!(
            self.store.runtime(account, "logout-epoch")?.as_deref() == epoch,
            codes::AUTHORIZATION_GENERATION_CHANGED
        );
        ensure!(
            !self.stopping.load(Ordering::SeqCst),
            codes::SESSION_SUPERSEDED
        );
        let returned_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
        if returned_bytes.as_slice() == before_bytes.as_slice() {
            self.session_state(account, &active_fence)?;
            ensure!(
                self.store.runtime(account, "desired")?.as_deref() == active_desired.as_deref(),
                codes::SESSION_SUPERSEDED
            );
            self.check_state_profile(account, &state)?;
            self.persisted_native_state(account, &state)?;
        } else {
            self.save_network_state(
                account,
                &state,
                &expected,
                &active_fence,
                active_desired.as_deref(),
            )?;
        }
        // Checked before the caller saves the reply: a saved one would be read
        // again after the renewal and end the new session too.
        session_accepted(&raw)?;
        Ok(raw)
    }
    fn finish_incoming_group(&self, account: &str, key: &str, job: &Refresh) -> Result<()> {
        self.apply_incoming_group(account, key, job)?;
        // Retain all verified response bodies for offline local repair.
        let retained_key = key.replace("pending:", "receipt:");
        self.store.put_runtime(
            account,
            &retained_key,
            &sealed_receipt(self, account, &retained_key, job)?,
        )?;
        self.store.append_event_once(
            account,
            &format!("group-refreshed:{}", job.source),
            &crate::GroupUpdatedEvent {
                announcement_refreshed: Some(job.detail),
                members_refreshed: Some(job.members),
                origin: Some(job.origin.clone()),
                ..crate::GroupUpdatedEvent::of(
                    &job.group,
                    "remote_sync_refresh",
                    wechat_store::ProfileProjection::Partial,
                )
            },
        )?;
        // Store the source receipt so retention can match this marker
        // against unfinished sync batches.
        self.store
            .put_runtime(account, &done(&job.source), job.source.as_bytes())?;
        // Keep the completed job until its original command has been
        // revisited, so a restart cannot lose this local recovery work.
        self.resume_incoming_group_source(account, job)?;
        self.store.clear_runtime(account, key)?;
        Ok(())
    }
    fn has_due_incoming_group_refreshes(&self, account: &str, now: i64) -> Result<bool> {
        let current_epoch = self.store.runtime(account, "logout-epoch")?;
        for (key, sealed) in self.store.incoming_group_refreshes(account)? {
            let job: Refresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.not_before <= now && job.epoch == current_epoch {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Seconds until the earliest backed-off current-epoch group refresh is
    /// due, capped to `max_seconds`. Ignores jobs already due so a network
    /// outage keeps its normal tick interval instead of retrying every second.
    pub(super) fn next_incoming_group_retry_delay(
        &self,
        account: &str,
        max_seconds: u64,
    ) -> Result<Option<u64>> {
        let max_seconds = max_seconds.max(1);
        let now = chrono::Utc::now().timestamp();
        let current_epoch = self.store.runtime(account, "logout-epoch")?;
        let mut earliest: Option<u64> = None;
        for (key, sealed) in self.store.incoming_group_refreshes(account)? {
            let job: Refresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.epoch != current_epoch || job.not_before <= now {
                continue;
            }
            let wait = u64::try_from(job.not_before - now)
                .unwrap_or(max_seconds)
                .clamp(1, max_seconds);
            earliest = Some(earliest.map_or(wait, |prev| prev.min(wait)));
        }
        Ok(earliest)
    }
    /// A normal worker may fetch missing metadata. Local repair passes false
    /// and uses only responses already owned by the journal.
    pub(super) fn refresh_incoming_groups(
        &self,
        account: &str,
        allow_fetch: bool,
    ) -> Result<usize> {
        self.refresh_incoming_groups_with_permit(account, allow_fetch, None, None, None)
    }
    #[expect(clippy::too_many_lines)]
    pub(super) fn refresh_incoming_groups_with_permit(
        &self,
        account: &str,
        allow_fetch: bool,
        permit: Option<&mut crate::account_network::AccountNetworkPermit>,
        fence: Option<&SessionFence>,
        desired: Option<&[u8]>,
    ) -> Result<usize> {
        let mut session = match (permit, fence) {
            (Some(permit), Some(fence)) => Some(GroupRefreshSession {
                permit,
                fence,
                desired,
            }),
            _ => None,
        };
        let rows = self.store.incoming_group_refreshes(account)?;
        if rows.is_empty() {
            return Ok(0);
        }
        if !allow_fetch {
            // Local repair never fetches, increments attempts or holds jobs; it
            // only finishes refreshes whose responses are already owned.
            let mut applied = 0usize;
            for (key, sealed) in rows {
                let job: Refresh =
                    serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
                if !job.has_owned_responses() {
                    continue;
                }
                let outcome = (|| -> Result<()> {
                    self.account_state(account)?;
                    ensure!(
                        job.epoch == self.store.runtime(account, "logout-epoch")?,
                        codes::AUTHORIZATION_GENERATION_CHANGED
                    );
                    self.finish_incoming_group(account, &key, &job)
                })();
                if outcome.is_ok() {
                    applied += 1;
                }
            }
            return Ok(applied);
        }

        let now = chrono::Utc::now().timestamp();
        let current_epoch = self.store.runtime(account, "logout-epoch")?;
        let mut ready = Vec::new();
        for (key, sealed) in rows {
            let job: Refresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            if job.not_before <= now {
                ready.push((key, job));
            }
        }
        if ready.is_empty() {
            return Ok(0);
        }
        // Prefer current-epoch fresh jobs over retries while keeping FIFO order
        // within each tier so one failing group does not block healthy ones.
        ready.sort_by_key(|(_, job)| (job.epoch != current_epoch, job.attempts, job.not_before));

        let mut applied = 0usize;
        let mut hit_error = false;
        for (processed, (key, mut job)) in ready.into_iter().take(GROUPS_PER_PASS).enumerate() {
            if processed > 0 {
                if let Some(active) = session.as_mut() {
                    self.yield_sync_writer(account, active.permit, active.fence, active.desired)?;
                }
            } else if let Some(active) = session.as_ref() {
                self.check_sync_replay_session(account, active.fence, active.desired)?;
            }

            job.attempts = job.attempts.saturating_add(1);
            self.save_incoming_group(account, &key, &job)?;

            let outcome = (|| -> Result<()> {
                self.account_state(account)?;
                ensure!(
                    job.epoch == self.store.runtime(account, "logout-epoch")?,
                    codes::AUTHORIZATION_GENERATION_CHANGED
                );
                let current = self.group_revision(account, &job.group)?;
                if job.contact_raw.is_some()
                    && current != job.contact_revision
                    && current.as_deref() != Some(key.as_bytes())
                {
                    // Keep the replaced bodies for investigation, outside
                    // the refresh queue: a key under `incoming-group-pending:`
                    // would be picked up as a new job that is always
                    // superseded again, refetching on every tick (#722).
                    let prior = superseded(&key, job.attempts);
                    self.store.put_runtime(
                        account,
                        &prior,
                        &sealed_receipt(self, account, &prior, &job)?,
                    )?;
                    job.contact_raw = None;
                    job.roster_raw = None;
                    job.detail_raw = None;
                    // A failed refetch must not save the same bodies again.
                    self.save_incoming_group(account, &key, &job)?;
                }
                if job.contact_raw.is_none() {
                    job.contact_revision = self.group_revision(account, &job.group)?;
                    let raw = self.group_read_with_permit(
                        account,
                        job.epoch.as_deref(),
                        session.as_mut(),
                        |upstream, state| {
                            upstream.lookup_contacts_raw(state, std::slice::from_ref(&job.group))
                        },
                    )?;
                    job.contact_raw = Some(raw);
                    self.save_incoming_group(account, &key, &job)?;
                }
                if job.members && job.roster_raw.is_none() {
                    let raw = self.group_read_with_permit(
                        account,
                        job.epoch.as_deref(),
                        session.as_mut(),
                        |upstream, state| upstream.lookup_room_raw(state, &job.group, 0),
                    )?;
                    job.roster_raw = Some(raw);
                    self.save_incoming_group(account, &key, &job)?;
                }
                if job.detail && job.detail_raw.is_none() {
                    let raw = self.group_read_with_permit(
                        account,
                        job.epoch.as_deref(),
                        session.as_mut(),
                        |upstream, state| upstream.group_detail_raw(state, &job.group),
                    )?;
                    job.detail_raw = Some(raw);
                    self.save_incoming_group(account, &key, &job)?;
                }
                self.finish_incoming_group(account, &key, &job)
            })();

            match outcome {
                Ok(()) => applied += 1,
                Err(error) => {
                    let auth_rejected = wechat_protocol::is_session_rejected(&error)
                        || super::session_auth::authentication_required(&error);
                    let session_ended = is_session_ended(&error)
                        || session.as_ref().is_some_and(|active| {
                            self.check_sync_replay_session(account, active.fence, active.desired)
                                .is_err()
                        });
                    if auth_rejected || session_ended {
                        job.attempts = job.attempts.saturating_sub(1);
                        if wechat_protocol::is_session_rejected(&error) {
                            // Older versions saved a reply before checking it,
                            // so a saved one may be what says so.
                            job.contact_raw = None;
                            job.roster_raw = None;
                            job.detail_raw = None;
                        }
                        let _ = self.save_incoming_group(account, &key, &job);
                        return Err(error);
                    }
                    hit_error = true;
                    if job.attempts >= MAX_ATTEMPTS {
                        // Keep any fetched bodies under `receipt:` for 7-day
                        // investigation, and store only the source receipt under
                        // `held:` so retention can match unfinished sync batches.
                        let retained_key = key.replace("pending:", "receipt:");
                        self.store.put_runtime(
                            account,
                            &retained_key,
                            &sealed_receipt(self, account, &retained_key, &job)?,
                        )?;
                        let held_key = key.replace("pending:", "held:");
                        self.store
                            .put_runtime(account, &held_key, job.source.as_bytes())?;
                        self.store.clear_runtime(account, &key)?;
                        self.store.append_event_once(
                            account,
                            &format!("group-refresh-held:{}", job.source),
                            &wechat_store::Diagnostic::new(
                                wechat_store::EventKind::GroupRefreshBlocked,
                                json!({
                                    "groupId": job.group,
                                    "source": "remote_sync",
                                    "reason": "metadata_refresh_unavailable",
                                    "retryable": false
                                }),
                            ),
                        )?;
                    } else if !codes::GROUP_REFRESH_SUPERSEDED.is(&error) {
                        let fail_now = chrono::Utc::now().timestamp();
                        job.not_before = fail_now + retry_backoff_seconds(job.attempts);
                        self.save_incoming_group(account, &key, &job)?;
                    }
                    if !codes::GROUP_REFRESH_SUPERSEDED.is(&error) {
                        break;
                    }
                }
            }
        }

        if applied > 0
            && !hit_error
            && self.has_due_incoming_group_refreshes(account, chrono::Utc::now().timestamp())?
        {
            self.wake_account(account);
        }
        Ok(applied)
    }
    fn resume_incoming_group_source(&self, account: &str, job: &Refresh) -> Result<()> {
        let Some(source) = job.source.strip_prefix("projected:") else {
            // A direct metadata application has no enclosing sync batch.
            return Ok(());
        };
        let (batch_id, index) = source
            .rsplit_once(':')
            .context(codes::INVALID_GROUP_SOURCE_RECEIPT)?;
        let index: usize = index.parse().context(codes::INVALID_GROUP_SOURCE_RECEIPT)?;
        let Some((stream, sealed)) = self.store.retained_sync_batch(account, batch_id)? else {
            return Ok(());
        };
        let raw = self
            .vault
            .open_record(account, &format!("apply:{batch_id}"), &sealed)?;
        let commands = match stream.as_str() {
            "message" => serde_json::from_slice::<wechat_protocol::wire::SyncBatch>(&raw)?.commands,
            "contact" => {
                serde_json::from_slice::<wechat_protocol::contact_sync::ContactSyncBatch>(&raw)?
                    .commands
            }
            _ => bail!(codes::INVALID_GROUP_SOURCE_STREAM),
        };
        let command = commands
            .get(index)
            .context(codes::INVALID_GROUP_SOURCE_RECEIPT)?;
        ensure!(
            matches!(command.id, 2 | 17),
            codes::GROUP_SOURCE_COMMAND_MISMATCH
        );
        ensure!(
            wechat_protocol::wire::decode_contact_record(&command.payload)?.username == job.group,
            codes::GROUP_SOURCE_COMMAND_MISMATCH
        );
        if self.store.runtime(account, &job.source)?.is_none() {
            if let Err(error) = self.apply_sync_command(account, command, &job.source, &job.origin)
            {
                if sync_projection::projection_blocker(&error).is_some() {
                    // The refreshed fields may coexist with unsupported controls.
                    // Keep their batch blocked until a separately requested repair.
                    return Ok(());
                }
                return Err(error);
            }
        }
        // Completion checks read receipts only. They never dispatch unrelated
        // commands in this batch or reopen the account's other blocked batches.
        for start in (0..commands.len()).step_by(500) {
            let receipts: Vec<_> = (start..commands.len().min(start + 500))
                .map(|index| format!("projected:{batch_id}:{index}"))
                .collect();
            if self.store.runtime_keys(account, &receipts)?.len() != receipts.len() {
                return Ok(());
            }
        }
        self.store.finish_sync(account, batch_id)
    }
    fn apply_incoming_group(&self, account: &str, intent: &str, job: &Refresh) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, intent)?;
        let current = self.group_revision(account, &job.group)?;
        ensure!(
            current == job.contact_revision || current.as_deref() == Some(intent.as_bytes()),
            codes::GROUP_REFRESH_SUPERSEDED
        );
        let reply = wechat_protocol::wire::decode_contacts(
            job.contact_raw
                .as_deref()
                .context(codes::GROUP_REFRESH_PENDING)?,
            std::slice::from_ref(&job.group),
        )?;
        let contact = reply
            .contacts
            .iter()
            .find(|c| c.username == job.group)
            .context(codes::GROUP_REFRESH_UNAVAILABLE)?;
        let target = (&location, &keys, &options);
        let projection = self.contact_record_projection(
            account,
            target,
            contact,
            super::contact_record::RecordPath::Contacts,
        )?;
        self.save_contact_record(account, target, contact, &projection)?;
        self.mark_group_revision(account, &job.group, intent)?;
        wechat_profile::apply_group_patch(
            &location,
            &keys,
            &GroupProjection {
                username: job.group.clone(),
                fields: RawFields::new(),
                detail_fields: None,
                members: vec![],
                complete_roster: false,
            },
            &options,
        )?;
        if let Some(raw) = &job.roster_raw {
            let roster = wechat_protocol::wire::decode_room(raw, &job.group)?;
            ensure!(
                roster.version >= job.member_version && roster.full_member_ids.is_some(),
                codes::GROUP_ROSTER_REFRESH_INCOMPLETE
            );
            let version_key = format!(
                "group-roster-version:{:x}",
                Sha256::digest(job.group.as_bytes())
            );
            let old = self
                .store
                .runtime(account, &version_key)?
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or_default();
            if roster.version >= old {
                self.project_metadata_roster(
                    &location,
                    &keys,
                    &MetadataReply {
                        value: roster.clone(),
                        raw: raw.clone(),
                    },
                    &options,
                    true,
                )?;
                self.store.put_runtime(
                    account,
                    &version_key,
                    roster.version.to_string().as_bytes(),
                )?;
            }
        }
        if let Some(raw) = &job.detail_raw {
            self.project_group_detail(account, &job.group, raw, job.detail_version, intent)?;
        }
        Ok(())
    }
    pub(super) fn project_group_detail(
        &self,
        account: &str,
        group: &str,
        raw: &[u8],
        required_version: u32,
        intent: &str,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, intent)?;

        let detail = wechat_protocol::decode_group_detail(raw, group)?;
        ensure!(
            detail.version >= required_version,
            codes::GROUP_DETAIL_REFRESH_INCOMPLETE
        );
        let version_key = format!(
            "group-detail-version:{:x}",
            Sha256::digest(group.as_bytes())
        );
        let old = self
            .store
            .runtime(account, &version_key)?
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or_default();
        if detail.version >= old {
            let fields = [
                ("username_", SqlValue::Text(group.to_owned())),
                ("announcement_", SqlValue::Text(detail.announcement)),
                ("announcement_editor_", SqlValue::Text(detail.editor)),
                (
                    "announcement_publish_time_",
                    SqlValue::Integer(detail.published_at.to_string()),
                ),
                (
                    "chat_room_status_",
                    SqlValue::Integer(detail.status.to_string()),
                ),
                ("xml_announcement_", SqlValue::Text(detail.xml)),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect();
            wechat_profile::apply_group_patch(
                &location,
                &keys,
                &GroupProjection {
                    username: group.to_owned(),
                    fields: RawFields::new(),
                    detail_fields: Some(fields),
                    members: vec![],
                    complete_roster: false,
                },
                &options,
            )?;
            self.store
                .put_runtime(account, &version_key, detail.version.to_string().as_bytes())?;
        }

        Ok(())
    }
}
/// Compact receipt view of [`Refresh`] serialized with base64 byte fields for
/// investigation receipts (`incoming-group-receipt:` and
/// `incoming-group-superseded:`). In-flight `incoming-group-pending:` jobs
/// keep [`Refresh`]'s legacy array serialization so a downgrade to 4.4.0 can
/// still deserialize queued refreshes without error.
#[derive(Serialize)]
struct CompactRefreshReceipt<'a> {
    group: &'a str,
    source: &'a str,
    origin: &'a str,
    members: bool,
    detail: bool,
    member_version: u32,
    detail_version: u32,
    #[serde(serialize_with = "crate::media::plan_bytes::option::serialize")]
    epoch: &'a Option<Vec<u8>>,
    attempts: u8,
    #[serde(serialize_with = "crate::media::plan_bytes::option::serialize")]
    contact_raw: &'a Option<Vec<u8>>,
    #[serde(serialize_with = "crate::media::plan_bytes::option::serialize")]
    roster_raw: &'a Option<Vec<u8>>,
    #[serde(serialize_with = "crate::media::plan_bytes::option::serialize")]
    detail_raw: &'a Option<Vec<u8>>,
    #[serde(serialize_with = "crate::media::plan_bytes::option::serialize")]
    contact_revision: &'a Option<Vec<u8>>,
    not_before: i64,
}
fn sealed_receipt(core: &Core, account: &str, key: &str, job: &Refresh) -> Result<Vec<u8>> {
    let compact = CompactRefreshReceipt {
        group: &job.group,
        source: &job.source,
        origin: &job.origin,
        members: job.members,
        detail: job.detail,
        member_version: job.member_version,
        detail_version: job.detail_version,
        epoch: &job.epoch,
        attempts: job.attempts,
        contact_raw: &job.contact_raw,
        roster_raw: &job.roster_raw,
        detail_raw: &job.detail_raw,
        contact_revision: &job.contact_revision,
        not_before: job.not_before,
    };
    core.vault
        .seal(account, key, &serde_json::to_vec(&compact)?)
}

#[cfg(test)]
#[path = "incoming_groups_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "incoming_group_projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
#[path = "store_cost_tests.rs"]
mod store_cost_tests;
