//! Independent contact drain. Received cursors commit with sealed command bytes;
//! official cursor publication waits for every contact command to be applied.
use super::*;
use wechat_error::codes;
use wechat_protocol::contact_sync::{self, ContactSyncBatch};
use wechat_protocol::openim::ContactSyncScene;

/// A sealed `rs_config` publication journal: the original MMKV files and the
/// value to save. The WeCom stream (`sync_12`) uses the same shape.
#[derive(Serialize, Deserialize)]
pub(super) struct Publication {
    pub(super) username: String,
    pub(super) data: Vec<u8>,
    pub(super) metadata: Vec<u8>,
    pub(super) cursor: Vec<u8>,
    /// The sealed received position this saves. Journals written before this
    /// was recorded have none.
    #[serde(default)]
    pub(super) received: Vec<u8>,
    /// Whether the save rewrites the store instead of appending to it.
    #[serde(default)]
    pub(super) rewrite: bool,
}

impl Publication {
    /// The save this journals; `position` is the stream whose journal it is.
    pub(super) fn save(
        &self,
        position: wechat_profile::AccountPosition,
    ) -> position_save::PositionSave<'_> {
        position_save::PositionSave {
            position,
            username: &self.username,
            data: &self.data,
            metadata: &self.metadata,
            value: &self.cursor,
        }
    }

    /// Seal the journal of a new save, deciding first how it saves.
    pub(super) fn seal(
        &mut self,
        core: &Core,
        account: &str,
        purpose: &str,
        position: wechat_profile::AccountPosition,
    ) -> Result<Vec<u8>> {
        self.rewrite = self.save(position).needs_rewrite()?;
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(self)?);
        core.vault.seal(account, purpose, &plain)
    }

    /// The received generation this saves, given the `current` one of the same
    /// stream. A later sync can have replaced it since the save was journaled.
    pub(super) fn generation(
        &self,
        core: &Core,
        account: &str,
        purpose: &str,
        current: &[u8],
    ) -> Result<Vec<u8>> {
        if !self.received.is_empty() {
            return Ok(self.received.clone());
        }
        let position = core.vault.open_record(account, purpose, current)?;
        Ok(if position.as_slice() == self.cursor {
            current.to_vec()
        } else {
            b"legacy-unbound-generation".to_vec()
        })
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.data.zeroize();
        self.metadata.zeroize();
        self.cursor.zeroize();
    }
}
/// Which session fence guards a save to `rs_config`.
#[derive(Clone, Copy)]
pub(super) enum ContactCheckpointGuard<'a> {
    /// Active push loop (`drain_contact_sync`): checks `push_state`.
    Push(&'a SessionFence),
    /// Online recovery (`recover_projection_online` / startup retry): checks
    /// `logged-out` and `session_state` without requiring `desired == "connected"`.
    Session(&'a SessionFence),
    /// Offline CLI recovery (`recover_projection`): no live session fence.
    Offline,
}

impl Core {
    pub(super) fn contact_store(
        &self,
        account: &str,
    ) -> Result<(
        wechat_profile::ProfileLocation,
        wechat_profile::ProfileIdentity,
        std::path::PathBuf,
    )> {
        let binding = self
            .identity_binding(account)?
            .context(codes::CONTACT_IDENTITY_UNAVAILABLE)?;
        let identity = self.read_bound_identity(account, &binding)?;
        let (location, _) = self.profile_location_keys(account)?;
        self.ensure_contact_sync_store(account, &identity, &location)?;
        let path = wechat_profile::account_contact_sync_store_path(&location, &identity)?;
        Ok((location, identity, path))
    }
    pub(super) fn profile_contact_cursor(&self, account: &str) -> Result<Vec<u8>> {
        let (location, identity, path) = self.contact_store(account)?;
        let data = checkpoint::read_cursor_file(&path, location.root(), 4 * 1024 * 1024)?;
        let metadata =
            checkpoint::read_cursor_file(&path.with_extension("crc"), location.root(), 4096)?;
        Ok(wechat_profile::read_account_position(
            &data,
            &metadata,
            &identity.username,
            wechat_profile::AccountPosition::Contacts,
        )?
        .to_vec())
    }
    fn contact_cursor(&self, account: &str) -> Result<Vec<u8>> {
        let cursor = match self.store.runtime(account, "contact-received-cursor")? {
            Some(sealed) => self
                .vault
                .open_record(account, "contact-received-cursor", &sealed)?
                .to_vec(),
            None => self.profile_contact_cursor(account)?,
        };
        contact_sync::validate_cursor(&cursor)?;
        Ok(cursor)
    }
    /// Run the contact drain (CGI 8674) from `scene`, following continue
    /// flags with scene 4. `notify` is the push's notify sequence, 0 at
    /// login; Linux sends it as field 3 on every page.
    pub(super) async fn drain_contact_sync(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        scene: ContactSyncScene,
        notify: u64,
    ) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(());
        }
        for page in 0..32 {
            let scene = if page == 0 {
                scene
            } else {
                ContactSyncScene::Continuation
            };
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let owned = account.to_owned();
            let active = fence.clone();
            let more = blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let mut state = core.push_state(&owned, &active)?;
                core.project_contact_pending(&owned)?;
                let saved = core.publish_contact_checkpoint(&owned, &active);
                core.contact_position_saved(&owned, &active, saved)?;
                let expected = core
                    .store
                    .runtime(&owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let cursor = core.contact_cursor(&owned)?;
                let sync_cursor = core.cursor(&owned)?;
                let rpc = contact_sync::sync_request(&state, scene, notify, &cursor, &sync_cursor)?;
                let raw = permit.transfer(&core, &owned, || {
                    core.account_upstream(&owned)?
                        .contact_rpc_raw(&mut state, &rpc)
                })?;
                let batch = contact_sync::decode(&raw)?;
                core.save_push_state(&owned, &state, &expected, &active)?;
                let more = batch.continuation.iter().any(|value| *value != 0);
                let stalled = more && batch.cursor == cursor;
                core.commit_contact_batch(&owned, batch)?;
                let saved = core.publish_contact_checkpoint(&owned, &active);
                core.contact_position_saved(&owned, &active, saved)?;
                if stalled {
                    bail!(codes::CONTACT_SYNC_CURSOR_DID_NOT_PROGRESS);
                }
                if !more {
                    core.store.put_runtime(
                        &owned,
                        "contact-sync-ready",
                        core.ownership_generation.as_bytes(),
                    )?;
                    core.count_sync(crate::SyncWork::ContactSyncCaughtUp);
                }
                Ok(more)
            })
            .await?;
            if !more {
                return Ok(());
            }
        }
        bail!(codes::CONTACT_SYNC_PAGE_LIMIT)
    }
    fn commit_contact_batch(&self, account: &str, batch: ContactSyncBatch) -> Result<()> {
        let raw = zeroize::Zeroizing::new(serde_json::to_vec(&batch)?);
        let id = format!("contact:{:x}", Sha256::digest(raw.as_slice()));
        self.store.stage_contact_sync(
            account,
            &id,
            &self.vault.seal(account, &format!("apply:{id}"), &raw)?,
            &self
                .vault
                .seal(account, "contact-received-cursor", &batch.cursor)?,
        )?;
        self.project_contact_pending(account)?;
        self.count_sync(crate::SyncWork::ContactSyncBatch);
        Ok(())
    }
    /// Apply staged contact-drain and WeCom pages. Returns the batches left
    /// held, up to the report limit, with the commands holding each one.
    pub(super) fn project_contact_pending(&self, account: &str) -> Result<Vec<Value>> {
        let mut held = Vec::new();
        // WeCom (CGI 15031) pages share this read; see `project_openim_page`.
        for (stream, id, sealed) in self.store.pending_reliable_sync(account)? {
            let raw = self
                .vault
                .open_record(account, &format!("apply:{id}"), &sealed)?;
            if stream == wechat_store::ReliableStream::OpenIm {
                if let Some(report) = self.project_openim_page(account, &id, &raw)? {
                    if held.len() < held_batches::HELD_BATCH_REPORT_LIMIT {
                        held.push(report);
                    }
                }
                continue;
            }
            let batch: ContactSyncBatch = serde_json::from_slice(&raw)?;
            let mut blockers = Vec::new();
            let mut blocked_count = 0usize;
            for (index, command) in batch.commands.iter().enumerate() {
                let receipt = format!("projected:{id}:{index}");
                if self.store.runtime(account, &receipt)?.is_some() {
                    continue;
                }
                // Contact stream commands are metadata, never message content.
                let result = if command.id == 5 {
                    Err(anyhow::anyhow!(codes::UNEXPECTED_CONTACT_MESSAGE_COMMAND))
                } else {
                    self.apply_sync_command(account, command, &receipt, "contact_sync")
                };
                if let Err(error) = result {
                    let error = held_batches::unless_signed_out(error)?;
                    blocked_count += 1;
                    if blockers.len() < 50 {
                        blockers.push(held_batches::held_command(command.id, &error));
                    }
                }
            }
            if blockers.is_empty() {
                self.store.finish_sync(account, &id)?;
            } else {
                self.store.block_sync(account, &id)?;
                self.store.append_event_once(
                    account,
                    &format!("blocked:{id}"),
                    &wechat_store::Diagnostic::new(
                        wechat_store::EventKind::ProjectionBlocked,
                        json!({"batchId":id,"stream":"contact","commands":blockers}),
                    ),
                )?;
                if held.len() < held_batches::HELD_BATCH_REPORT_LIMIT {
                    held.push(json!({"batchId":id,"stream":"contact","commands":blockers,"blockedCommandCount":blocked_count,"truncated":blocked_count>50}));
                }
            }
        }
        Ok(held)
    }
    pub(super) fn publish_contact_checkpoint(
        &self,
        account: &str,
        fence: &SessionFence,
    ) -> Result<()> {
        self.publish_contact_checkpoint_inner(account, ContactCheckpointGuard::Push(fence))
    }

    #[cfg(test)]
    pub(super) fn project_pending(&self, account: &str) -> Result<Value> {
        self.project_pending_with_yield(account, false, None)
    }

    /// Keep online and offline recovery in the same order.
    fn prepare_projection_recovery(&self, account: &str) -> Result<()> {
        self.repair_group_mutations(account)?;
        self.repair_contact_mutations(account)?;
        self.repair_message_forwards(account)?;
        self.refresh_incoming_groups(account, false)?;
        self.refresh_big_xml(account, false)?;
        self.settle_stale_streaming_voices(account, chrono::Utc::now().timestamp())?;
        if self.store.pending_sync(account)?.is_empty() {
            self.store.retry_blocked(account)?;
        }
        Ok(())
    }

    /// Run recovery, publishing the contact checkpoint before the message
    /// checkpoint so both clear cleanly without duplicate saves.
    pub(super) fn finish_projection_recovery(
        &self,
        account: &str,
        guard: ContactCheckpointGuard<'_>,
        yield_writer: Option<&mut dyn FnMut() -> Result<()>>,
    ) -> Result<Value> {
        self.prepare_projection_recovery(account)?;
        self.project_pending_inner(account, false, Some(guard), yield_writer)
    }

    pub(super) fn publish_recovered_contact_checkpoint(
        &self,
        account: &str,
        guard: ContactCheckpointGuard<'_>,
    ) {
        let log = |saved: Result<()>| {
            if let Err(error) = saved {
                self.log_failure(account, position_save::UNSAVED, &error);
            }
        };
        // A WeCom save that was started holds back contact saves, and an export
        // of the profile, until it is finished.
        let started = self.store.runtime(account, "openim-cursor-publication");
        let started = matches!(started, Ok(Some(_)));
        if started {
            log(self.publish_openim_checkpoint(account, guard));
        }
        if self
            .store
            .pending_contact_sync_count(account)
            .is_ok_and(|pending| pending == 0)
        {
            log(self.publish_contact_checkpoint_inner(account, guard));
        }
        if !started {
            log(self.publish_openim_checkpoint(account, guard));
        }
    }

    /// Whether recovery has nothing to save for a stream (`contact` or
    /// `openim`): its `received` position is already in the profile and no save
    /// waits, or the account has no profile of its own.
    pub(super) fn position_recovered(
        &self,
        account: &str,
        stream: &str,
        received: &[u8],
    ) -> Result<bool> {
        let runtime = |key: &str| self.store.runtime(account, &format!("{stream}-{key}"));
        let generation = format!("{:x}", Sha256::digest(received));
        let saved = runtime("cursor-publication")?.is_none()
            && runtime("projected-cursor")?.is_some_and(|bytes| !bytes.is_empty())
            && runtime("projected-received-generation")?.as_deref() == Some(generation.as_bytes());
        Ok(saved || self.identity_binding(account)?.is_none())
    }

    /// Save the received contact position. A save that stopped earlier is
    /// finished first, also when a newer position has been received since.
    pub(super) fn publish_contact_checkpoint_inner(
        &self,
        account: &str,
        guard: ContactCheckpointGuard<'_>,
    ) -> Result<()> {
        if self.publish_contact_save(account, guard)? {
            self.publish_contact_save(account, guard)?;
        }
        Ok(())
    }

    /// Make one save, and return whether a newer position is still to be saved.
    fn publish_contact_save(
        &self,
        account: &str,
        guard: ContactCheckpointGuard<'_>,
    ) -> Result<bool> {
        if self.store.pending_contact_sync_count(account)? != 0 {
            return Ok(false);
        }
        let Some(received) = self.store.runtime(account, "contact-received-cursor")? else {
            return Ok(false);
        };
        let is_recovery = !matches!(guard, ContactCheckpointGuard::Push(_));
        if is_recovery && self.position_recovered(account, "contact", &received)? {
            return Ok(false);
        }
        // Both streams save to `rs_config`, and a journal binds the file as
        // it was. Never start a publication while the WeCom stream's journal
        // waits: that would make it stale. Its next pass finishes it first.
        if self
            .store
            .runtime(account, "contact-cursor-publication")?
            .is_none()
            && self
                .store
                .runtime(account, "openim-cursor-publication")?
                .is_some()
        {
            return Ok(false);
        }
        let (location, identity, path) = self.contact_store(account)?;
        let purpose = "contact-cursor-publication";
        let position = wechat_profile::AccountPosition::Contacts;
        let (journal, sealed) = match self.store.runtime(account, purpose)? {
            Some(sealed) => {
                let plain = self.vault.open_record(account, purpose, &sealed)?;
                (serde_json::from_slice::<Publication>(&plain)?, sealed)
            }
            None => {
                let cursor = self
                    .vault
                    .open_record(account, "contact-received-cursor", &received)?
                    .to_vec();
                let data = checkpoint::read_cursor_file(&path, location.root(), 4 * 1024 * 1024)?;
                let metadata = checkpoint::read_cursor_file(
                    &path.with_extension("crc"),
                    location.root(),
                    4096,
                )?;
                if let Some(projected) = self.store.runtime(account, "contact-projected-cursor")? {
                    let prior =
                        self.vault
                            .open_record(account, "contact-projected-cursor", &projected)?;
                    if self.profile_contact_cursor(account)? != prior.as_slice() {
                        bail!(codes::CONTACT_PROFILE_GENERATION_CHANGED);
                    }
                    if prior.as_slice() == cursor {
                        self.store.finish_contact_cursor_projection(
                            account, &received, &projected, None,
                        )?;
                        return Ok(false);
                    }
                }
                let mut journal = Publication {
                    username: identity.username.clone(),
                    data,
                    metadata,
                    cursor,
                    received: received.clone(),
                    rewrite: false,
                };
                let sealed = journal.seal(self, account, purpose, position)?;
                self.store.put_runtime(account, purpose, &sealed)?;
                (journal, sealed)
            }
        };
        anyhow::ensure!(
            journal.username == identity.username,
            codes::CONTACT_PUBLICATION_IDENTITY_OR_GENERATION_MISMATCH
        );
        contact_sync::validate_cursor(&journal.cursor)?;
        let staged = journal.save(position).stage(journal.rewrite)?;
        let published = self.publish_contact_position(account, &path, &staged, purpose, guard)?;
        self.count_position_save(position, &staged, &published, sealed.len());
        let saved = journal.generation(self, account, "contact-received-cursor", &received)?;
        self.store.finish_contact_cursor_projection(
            account,
            &saved,
            &self
                .vault
                .seal(account, "contact-projected-cursor", &journal.cursor)?,
            Some(&sealed),
        )?;
        Ok(saved != received)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::{protobuf as p, wire::SyncCommand};
    fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>, SessionFence) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let mut state = super::super::tests::state();
        state.database_password = vec![42; 32];
        state.auto_auth_key =
            p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))]).unwrap();
        state.key_info = vec![4; 180];
        core.test_managed_profile("one", &state).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let fence = SessionFence {
            authorization: authorization(&state).unwrap(),
            logout_epoch: None,
        };
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let fields = [
            ("flag".into(), wechat_profile::SqlValue::Integer("3".into())),
            (
                "local_type".into(),
                wechat_profile::SqlValue::Integer("1".into()),
            ),
            (
                "delete_flag".into(),
                wechat_profile::SqlValue::Integer("0".into()),
            ),
        ]
        .into_iter()
        .collect();
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &wechat_profile::ContactProjection {
                username: "peer".into(),
                fields,
            },
            &core.write_options("one", "seed").unwrap(),
        )
        .unwrap();
        (dir, store, core, fence)
    }
    fn cursor(value: u64) -> Vec<u8> {
        p::bytes(
            1,
            &p::message(&[p::uint(1, 11), p::uint(2, value)]).unwrap(),
        )
    }
    fn batch(value: u64, muted: bool, unknown: bool) -> ContactSyncBatch {
        let mut commands = vec![SyncCommand {
            id: 2,
            payload: p::message(&[
                p::bytes(1, &p::bytes(1, b"peer")),
                p::uint(7, u64::from(u32::MAX)),
                p::uint(8, 3 | if muted { 512 } else { 0 }),
            ])
            .unwrap(),
        }];
        if unknown {
            commands.push(SyncCommand {
                id: 912,
                payload: b"retain me".to_vec(),
            });
        }
        ContactSyncBatch {
            cursor: cursor(value),
            continuation: vec![0],
            commands,
            raw: vec![value as u8],
        }
    }
    fn muted(core: &Core) -> Option<bool> {
        core.profile_reader("one")
            .unwrap()
            .thread_muted(&["peer".into()])
            .unwrap()["peer"]
    }
    /// Each replay names a contact batch it left held, with its error code.
    #[test]
    fn a_held_contact_batch_is_reported_with_its_error_code() {
        let (_dir, store, core, _fence) = fixture();
        let mut held = batch(1, true, false);
        held.commands.push(SyncCommand {
            id: 5,
            payload: vec![],
        });
        core.commit_contact_batch("one", held).unwrap();
        store.retry_blocked("one").unwrap();
        let reported = core.project_contact_pending("one").unwrap();
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0]["stream"], "contact");
        assert_eq!(reported[0]["blockedCommandCount"], 1);
        assert_eq!(reported[0]["truncated"], false);
        let expected = json!([{"commandId":5,"reason":"unsupported_or_unavailable_profile","errorCode":"unexpected_contact_message_command"}]);
        assert_eq!(reported[0]["commands"], expected);
        let events = store.events("one", 0, 100).unwrap();
        let mut blocked = events.iter().filter(|e| e.kind == "projection.blocked");
        assert_eq!(blocked.next().unwrap().data["commands"], expected);
        assert!(blocked.next().is_none());
    }
    #[test]
    fn a_batch_met_by_a_sign_out_stays_pending_and_is_saved_after_sign_in() {
        let (_dir, store, core, _fence) = fixture();
        core.logout_local("one").unwrap();
        let error = core
            .commit_contact_batch("one", batch(1, true, false))
            .unwrap_err();
        assert!(codes::AUTH_REQUIRED.is_in(&error), "{error:#}");
        assert_eq!(muted(&core), Some(false));
        assert_eq!(store.pending_contact_sync_count("one").unwrap(), 1);
        let events = store.events("one", 0, 100).unwrap();
        assert!(events.iter().all(|e| e.kind != "projection.blocked"));
        // A sign-in clears the marker.
        store.clear_runtime("one", "logged-out").unwrap();
        assert!(core.project_contact_pending("one").unwrap().is_empty());
        assert_eq!(muted(&core), Some(true));
        assert_eq!(store.pending_contact_sync_count("one").unwrap(), 0);
    }
    #[test]
    fn independent_stream_updates_mute_skips_unknown_and_does_not_replay_stale_fields() {
        let (_dir, store, core, fence) = fixture();
        assert_eq!(muted(&core), Some(false));
        core.commit_contact_batch("one", batch(1, true, false))
            .unwrap();
        assert!(store.pending_cursor_projection("one").unwrap());
        core.publish_contact_checkpoint("one", &fence).unwrap();
        assert!(!store.pending_cursor_projection("one").unwrap());
        // An empty response with an unchanged cursor still gets its own sealed
        // received generation, without an unnecessary official-file rewrite.
        let mut repeated = batch(1, true, false);
        repeated.commands.clear();
        core.commit_contact_batch("one", repeated).unwrap();
        assert!(store.pending_cursor_projection("one").unwrap());
        core.publish_contact_checkpoint("one", &fence).unwrap();
        assert!(!store.pending_cursor_projection("one").unwrap());
        assert_eq!(muted(&core), Some(true));
        assert_eq!(core.profile_contact_cursor("one").unwrap(), cursor(1));
        assert!(store.runtime("one", "received-cursor").unwrap().is_none());
        core.commit_contact_batch("one", batch(2, false, true))
            .unwrap();
        core.publish_contact_checkpoint("one", &fence).unwrap();
        assert_eq!(muted(&core), Some(false));
        assert_eq!(core.contact_cursor("one").unwrap(), cursor(2));
        // The unknown command is skipped as handled, with its bytes kept
        // sealed, so the contact cursor moves on.
        assert_eq!(core.profile_contact_cursor("one").unwrap(), cursor(2));
        assert_eq!(store.pending_contact_sync_count("one").unwrap(), 0);
        assert_eq!(
            store
                .runtime_prefix("one", "skipped-control:", 10)
                .unwrap()
                .len(),
            1
        );
        core.commit_contact_batch("one", batch(3, true, false))
            .unwrap();
        store.retry_blocked("one").unwrap();
        core.project_contact_pending("one").unwrap();
        assert_eq!(muted(&core), Some(true));
        assert!(store.pending_sync("one").unwrap().is_empty());
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(|event| event.kind == "contact.updated"
                    && event.data["source"] == "remote_sync")
                .count(),
            3
        );
    }
    #[test]
    fn group_mute_and_unmute_use_the_same_contact_stream_and_emit_saved_state() {
        let (_dir, store, core, fence) = fixture();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let room = "synthetic@chatroom";
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &wechat_profile::ContactProjection {
                username: room.into(),
                fields: [
                    ("flag", 2),
                    ("local_type", 2),
                    ("delete_flag", 0),
                    ("chat_room_notify", 1),
                    ("is_in_chat_room", 1),
                ]
                .into_iter()
                .map(|(key, value)| {
                    (
                        key.into(),
                        wechat_profile::SqlValue::Integer(value.to_string()),
                    )
                })
                .collect(),
            },
            &core.write_options("one", "seed-room").unwrap(),
        )
        .unwrap();
        for (index, muted) in [true, false].into_iter().enumerate() {
            let mut next = batch(index as u64 + 1, false, false);
            next.commands = vec![SyncCommand {
                id: 2,
                payload: p::message(&[
                    p::bytes(1, &p::bytes(1, room.as_bytes())),
                    p::uint(7, u64::from(u32::MAX)),
                    p::uint(8, 2),
                    p::uint(17, u64::from(!muted)),
                    p::uint(85, 1),
                ])
                .unwrap(),
            }];
            core.commit_contact_batch("one", next).unwrap();
            core.publish_contact_checkpoint("one", &fence).unwrap();
            let reader = core.profile_reader("one").unwrap();
            assert_eq!(
                reader.thread_muted(&[room.into()]).unwrap()[room],
                Some(muted)
            );
            let mut rows = vec![json!({"id":room})];
            core.thread_summaries("one", &mut rows, &reader, None)
                .unwrap();
            assert_eq!(rows[0]["muted"], muted);
        }
        assert_eq!(store.pending_contact_sync_count("one").unwrap(), 0);
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(
                    |event| event.kind == "group.updated" && event.data["origin"] == "contact_sync"
                )
                .count(),
            2
        );
    }
    #[test]
    fn interrupted_cursor_publication_replays_and_obeys_logout_fence() {
        let (_dir, store, core, fence) = fixture();
        let (location, identity, path) = core.contact_store("one").unwrap();
        let journal = Publication {
            username: identity.username.clone(),
            data: std::fs::read(&path).unwrap(),
            metadata: std::fs::read(path.with_extension("crc")).unwrap(),
            cursor: cursor(1),
            received: Vec::new(),
            rewrite: false,
        };
        store
            .put_runtime(
                "one",
                "contact-received-cursor",
                &core
                    .vault
                    .seal("one", "contact-received-cursor", &journal.cursor)
                    .unwrap(),
            )
            .unwrap();
        store
            .put_runtime(
                "one",
                "contact-cursor-publication",
                &core
                    .vault
                    .seal(
                        "one",
                        "contact-cursor-publication",
                        &serde_json::to_vec(&journal).unwrap(),
                    )
                    .unwrap(),
            )
            .unwrap();
        store.put_runtime("one", "logout-epoch", b"new").unwrap();
        assert!(core.publish_contact_checkpoint("one", &fence).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), journal.data);
        store.clear_runtime("one", "logout-epoch").unwrap();
        let staged = wechat_profile::stage_account_contact_sync_key(
            &journal.data,
            &journal.metadata,
            &identity.username,
            &journal.cursor,
        )
        .unwrap();
        // Crash between data and metadata publication leaves the old prefix valid.
        std::fs::write(&path, staged.data()).unwrap();
        core.publish_contact_checkpoint("one", &fence).unwrap();
        assert_eq!(core.profile_contact_cursor("one").unwrap(), cursor(1));
        assert!(path.starts_with(location.root()));
        assert!(store
            .runtime("one", "contact-cursor-publication")
            .unwrap()
            .is_none());
    }
}
