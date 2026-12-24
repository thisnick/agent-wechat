//! WeCom (OpenIM) contact sync as Linux 4.1.13.26 runs it: two streams that
//! both deliver commands 400 to 404 (applied in `openim_projection.rs`).
//!
//! - **CGI 810** sends selector `0x200000` and the shared message SyncKey. Its
//!   reply is staged in the *message* journal, like a NewSync page: the sealed
//!   commands and the merged SyncKey (the unsigned maximum per key, as
//!   `wire::apply_cursor` does) commit in one sidecar transaction, and the
//!   ordinary checkpoint publishes the key only after every staged batch is
//!   applied. One request per trigger; the reply's continue flag is not
//!   followed, as on Linux. A rejected reply changes nothing.
//! - **CGI 15031** is a reliable-sync stream with its own `sync_12` buffer in
//!   the profile's `config/rs_config`, built like the contact drain
//!   (`contact_sync.rs`): sealed pages in the sidecar `openim` stream, the
//!   received buffer beside them, and publication to `rs_config` only once
//!   every page is applied. Linux saves `sync_12` before its `contact.db`
//!   writes commit (the dispatch is asynchronous); this build deliberately
//!   applies the sealed page first, so a stop can't leave the buffer ahead of
//!   the profile.
//!
//! Triggers follow Linux: after sign-in 810 then 15031 (scene 7); a push
//! command 24 asking only for WeCom sync, a heartbeat selector bit and the
//! NewSync continue-flag bit run 810; a ReliableNotify for biz 12 runs 15031
//! (scene 3). The AutoAuth trigger is off by default on Linux and not run.
use super::*;
use wechat_protocol::openim::{self, ContactSyncScene, OpenImContactSyncReply};
use wechat_protocol::wire::{SyncBatch, SyncCommand};

const SYNC_RECEIPT: &str = "openim-sync-receipt";
const PAGE_LIMIT: usize = 32;

/// Why a WeCom sync request was sent; logged on rejection or page limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenImTrigger {
    /// The sync after sign-in (Linux `StartSync(5)`).
    Login,
    /// A push command 24 whose selector asks only for WeCom sync.
    Push,
    /// A heartbeat whose selector has the WeCom bit.
    Heartbeat,
    /// A NewSync reply whose continue flag has the WeCom bit.
    NewSyncFlag,
    /// A ReliableNotify push for biz 12.
    Notified,
}

/// A message-journal batch. CGI 810 replies carry `openim`; entries written
/// before this build have no marker and read as NewSync pages.
#[derive(Serialize, Deserialize)]
pub(crate) struct JournalBatch {
    #[serde(flatten)]
    pub(crate) batch: SyncBatch,
    /// True when the commands are WeCom commands from CGI 810.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) openim: bool,
}

/// One staged CGI 15031 page in the sidecar `openim` stream.
#[derive(Serialize, Deserialize)]
pub(super) struct OpenImPage {
    pub(super) commands: Vec<SyncCommand>,
    /// The reply as received, kept for investigation and later builds.
    pub(super) raw: Vec<u8>,
}

impl Core {
    /// Send one CGI 810 request and stage its reply in the message journal.
    pub(super) async fn run_openim_sync(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        trigger: OpenImTrigger,
    ) -> Result<()> {
        if !self.upstream.answers_openim() {
            return Ok(());
        }
        let replay = self.lock_sync_replay(account).await?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let owned = account.to_owned();
        let active = fence.clone();
        blocking(move || {
            let _replay = replay;
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let mut state = core.push_state(&owned, &active)?;
            let expected = core
                .store
                .runtime(&owned, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let key = core.cursor(&owned)?;
            if key.is_empty() {
                // Linux runs NewSync first, so 810 always has a key to send
                // and merge into; with none, there is nothing to sync against.
                return Ok(());
            }
            let rpc = openim::sync_request(&state, &key)?;
            let upstream = core.account_upstream(&owned)?;
            let raw =
                permit.transfer(&core, &owned, || upstream.contact_rpc_raw(&mut state, &rpc))?;
            core.save_push_state(&owned, &state, &expected, &active)?;
            let reply = match openim::decode_sync(&raw) {
                Ok(reply) => reply,
                Err(error) => {
                    return core.keep_rejected_openim_sync(&owned, 810, &raw, trigger, error)
                }
            };
            let cursor = wechat_protocol::wire::apply_cursor(&key, &reply.sync_key, 0)?;
            core.commit_openim_sync_batch(&owned, reply.commands, cursor)
        })
        .await
    }

    /// Stage a CGI 810 reply like a NewSync page, then apply what is pending.
    fn commit_openim_sync_batch(
        &self,
        account: &str,
        commands: Vec<SyncCommand>,
        cursor: Vec<u8>,
    ) -> Result<()> {
        let caught_up = self.store.runtime(account, "history-caught-up")?.is_some();
        let origin = if caught_up { "live" } else { "catchup" };
        let journal = JournalBatch {
            batch: SyncBatch {
                code: 0,
                // The continue flag is not followed (Linux ignores it), so it
                // can't start another request from the NewSync flag check.
                flags: 0,
                cursor,
                commands,
                continuation: false,
            },
            openim: true,
        };
        let raw = zeroize::Zeroizing::new(serde_json::to_vec(&journal)?);
        let id = format!("openim:{:x}", Sha256::digest(raw.as_slice()));
        self.store.stage_sync_if_new(
            account,
            &id,
            &self.vault.seal(account, &format!("apply:{id}"), &raw)?,
            &self
                .vault
                .seal(account, "received-cursor", &journal.batch.cursor)?,
            origin,
        )?;
        self.project_pending_with_yield(account, false, None)?;
        self.count_sync(crate::SyncWork::OpenImSyncBatch);
        Ok(())
    }

    /// WeCom sync never ends the push session, except when the session itself
    /// needs a new sign-in or renewal; other failures are counted.
    pub(super) fn openim_outcome(&self, _account: &str, result: Result<()>) -> Result<()> {
        self.sync_outcome(crate::SyncWork::OpenImSyncFailed, result)
    }

    /// The end of a pushed contact sync: a failure other than a rejected
    /// session is counted as `failed` and the push session goes on, as Linux
    /// waits for the next trigger after a failed sync.
    pub(super) fn sync_outcome(&self, failed: crate::SyncWork, result: Result<()>) -> Result<()> {
        match result {
            Ok(()) => Ok(()),
            Err(error)
                if auth_rejected(&error)
                    || authentication_required(&error)
                    || codes::PUSH_SESSION_SUPERSEDED.is_in(&error) =>
            {
                Err(error)
            }
            Err(_) => {
                self.count_sync(failed);
                Ok(())
            }
        }
    }

    /// Keep a rejected or unreadable sync reply. Linux waits for the next
    /// trigger without retrying; only a rejected session is an error here.
    fn keep_rejected_openim_sync(
        &self,
        account: &str,
        cgi: u16,
        raw: &[u8],
        trigger: OpenImTrigger,
        error: anyhow::Error,
    ) -> Result<()> {
        self.store.put_runtime(
            account,
            SYNC_RECEIPT,
            &self.vault.seal(account, SYNC_RECEIPT, raw)?,
        )?;
        let rejected = wechat_protocol::ServiceRejected::find(&error).copied();
        eprintln!(
            "[wechat-openim] sync cgi={cgi} trigger={trigger:?} rejected service_code={:?}",
            rejected.map(|r| r.code),
        );
        // Count here unless `openim_outcome` will receive and count this `Err`.
        if rejected.is_some() || auth_rejected(&error) || authentication_required(&error) {
            self.count_sync(crate::SyncWork::OpenImSyncFailed);
        }
        match rejected {
            Some(failure) if !failure.is_session_rejected() => Ok(()),
            _ => Err(error),
        }
    }

    /// Run CGI 15031 from `scene`, following continue flags with scene 4.
    pub(super) async fn drain_openim_contact_sync(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        scene: ContactSyncScene,
        notify: u64,
        trigger: OpenImTrigger,
    ) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(());
        }
        let mut scene = scene;
        for _ in 0..PAGE_LIMIT {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let owned = account.to_owned();
            let active = fence.clone();
            let more = blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                core.openim_contact_page(&owned, &active, &mut permit, scene, notify, trigger)
            })
            .await?;
            if !more {
                return Ok(());
            }
            scene = ContactSyncScene::Continuation;
        }
        // Linux has no page limit; the saved buffer resumes on the next trigger.
        self.count_sync(crate::SyncWork::OpenImSyncPageLimit);
        eprintln!("[wechat-openim] sync cgi=15031 trigger={trigger:?} hit page limit");
        Ok(())
    }

    /// One CGI 15031 page under the account lock. Returns whether to continue.
    fn openim_contact_page(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        permit: &mut crate::account_network::AccountNetworkPermit,
        scene: ContactSyncScene,
        notify: u64,
        trigger: OpenImTrigger,
    ) -> Result<bool> {
        let mut state = self.push_state(account, fence)?;
        self.project_contact_pending(account)?;
        let guard = contact_sync::ContactCheckpointGuard::Push(fence);
        let saved = self.publish_openim_checkpoint(account, guard);
        self.contact_position_saved(account, fence, saved)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let buffer = self.openim_buffer(account)?;
        let key = self.cursor(account)?;
        let Some(rpc) = openim::contact_sync_request(&state, scene, notify, &buffer, &key)? else {
            return Ok(false);
        };
        let upstream = self.account_upstream(account)?;
        let raw = permit.transfer(self, account, || upstream.contact_rpc_raw(&mut state, &rpc))?;
        self.save_push_state(account, &state, &expected, fence)?;
        let reply = match openim::decode_contact_sync(&raw) {
            Ok(reply) => reply,
            Err(error) => {
                self.keep_rejected_openim_sync(account, 15031, &raw, trigger, error)?;
                return Ok(false);
            }
        };
        let more = reply.has_more();
        self.commit_openim_page(account, reply, raw, &buffer)?;
        let guard = contact_sync::ContactCheckpointGuard::Push(fence);
        let saved = self.publish_openim_checkpoint(account, guard);
        self.contact_position_saved(account, fence, saved)?;
        Ok(more)
    }

    /// Stage one 15031 page with its new buffer, then apply what is pending.
    /// A reset keeps only the server's new buffer, as Linux does.
    fn commit_openim_page(
        &self,
        account: &str,
        reply: OpenImContactSyncReply,
        raw: Vec<u8>,
        current: &[u8],
    ) -> Result<()> {
        if reply.reset && reply.buffer.is_empty() {
            return Ok(());
        }
        // An empty buffer in an accepted reply keeps the one already saved.
        let cursor = if reply.buffer.is_empty() {
            current.to_vec()
        } else {
            reply.buffer
        };
        let page = OpenImPage {
            commands: if reply.reset {
                Vec::new()
            } else {
                reply.commands
            },
            raw,
        };
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&page)?);
        let id = format!("openim-contact:{:x}", Sha256::digest(plain.as_slice()));
        let received = match cursor.is_empty() {
            true => self
                .store
                .runtime(account, "openim-received-cursor")?
                .unwrap_or_default(),
            false => self
                .vault
                .seal(account, "openim-received-cursor", &cursor)?,
        };
        self.store.stage_openim_sync(
            account,
            &id,
            &self.vault.seal(account, &format!("apply:{id}"), &plain)?,
            &received,
        )?;
        self.project_contact_pending(account)?;
        self.count_sync(if reply.reset {
            crate::SyncWork::OpenImSyncReset
        } else {
            crate::SyncWork::OpenImSyncBatch
        });
        Ok(())
    }

    /// The `sync_12` buffer saved in the official `config/rs_config`.
    pub(super) fn profile_openim_buffer(&self, account: &str) -> Result<Vec<u8>> {
        let (location, identity, path) = self.contact_store(account)?;
        let data = checkpoint::read_cursor_file(&path, location.root(), 4 * 1024 * 1024)?;
        let metadata =
            checkpoint::read_cursor_file(&path.with_extension("crc"), location.root(), 4096)?;
        Ok(wechat_profile::read_account_position(
            &data,
            &metadata,
            &identity.username,
            wechat_profile::AccountPosition::WeCom,
        )?
        .to_vec())
    }

    /// The newest received `sync_12` buffer, else the profile's.
    fn openim_buffer(&self, account: &str) -> Result<Vec<u8>> {
        match self.store.runtime(account, "openim-received-cursor")? {
            Some(sealed) if !sealed.is_empty() => Ok(self
                .vault
                .open_record(account, "openim-received-cursor", &sealed)?
                .to_vec()),
            _ => self.profile_openim_buffer(account),
        }
    }

    /// Publish the received `sync_12` buffer to `rs_config` once every staged
    /// page is applied, with the same journal and generation checks as the
    /// contact drain's `sync_11`.
    pub(super) fn publish_openim_checkpoint(
        &self,
        account: &str,
        guard: contact_sync::ContactCheckpointGuard<'_>,
    ) -> Result<()> {
        if self.publish_openim_save(account, guard)? {
            self.publish_openim_save(account, guard)?;
        }
        Ok(())
    }

    /// Make one save, and return whether a newer position is still to be saved.
    fn publish_openim_save(
        &self,
        account: &str,
        guard: contact_sync::ContactCheckpointGuard<'_>,
    ) -> Result<bool> {
        if self.store.pending_openim_sync_count(account)? != 0 {
            return Ok(false);
        }
        let Some(received) = self
            .store
            .runtime(account, "openim-received-cursor")?
            .filter(|value| !value.is_empty())
        else {
            return Ok(false);
        };
        let is_recovery = !matches!(guard, contact_sync::ContactCheckpointGuard::Push(_));
        if is_recovery && self.position_recovered(account, "openim", &received)? {
            return Ok(false);
        }
        // Both streams save to `rs_config`, and a journal binds the file as
        // it was. Never start a publication while the contact drain's journal
        // waits: that would make it stale. Its next pass finishes it first.
        if self
            .store
            .runtime(account, "openim-cursor-publication")?
            .is_none()
            && self
                .store
                .runtime(account, "contact-cursor-publication")?
                .is_some()
        {
            return Ok(false);
        }
        let (location, identity, path) = self.contact_store(account)?;
        let purpose = "openim-cursor-publication";
        let buffer = self
            .vault
            .open_record(account, "openim-received-cursor", &received)?
            .to_vec();
        let position = wechat_profile::AccountPosition::WeCom;
        let (journal, sealed) = match self.store.runtime(account, purpose)? {
            Some(sealed) => {
                let plain = self.vault.open_record(account, purpose, &sealed)?;
                (
                    serde_json::from_slice::<contact_sync::Publication>(&plain)?,
                    sealed,
                )
            }
            None => {
                if let Some(projected) = self.store.runtime(account, "openim-projected-cursor")? {
                    let prior =
                        self.vault
                            .open_record(account, "openim-projected-cursor", &projected)?;
                    if self.profile_openim_buffer(account)? != prior.as_slice() {
                        bail!(codes::CONTACT_PROFILE_GENERATION_CHANGED);
                    }
                    if prior.as_slice() == buffer {
                        self.store.finish_openim_cursor_projection(
                            account, &received, &projected, None,
                        )?;
                        return Ok(false);
                    }
                }
                let mut journal = contact_sync::Publication {
                    username: identity.username.clone(),
                    data: checkpoint::read_cursor_file(&path, location.root(), 4 * 1024 * 1024)?,
                    metadata: checkpoint::read_cursor_file(
                        &path.with_extension("crc"),
                        location.root(),
                        4096,
                    )?,
                    cursor: buffer,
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
        let staged = journal.save(position).stage(journal.rewrite)?;
        let published = self.publish_contact_position(account, &path, &staged, purpose, guard)?;
        self.count_position_save(position, &staged, &published, sealed.len());
        let saved = journal.generation(self, account, "openim-received-cursor", &received)?;
        self.store.finish_openim_cursor_projection(
            account,
            &saved,
            &self
                .vault
                .seal(account, "openim-projected-cursor", &journal.cursor)?,
            Some(&sealed),
        )?;
        Ok(saved != received)
    }
}

#[cfg(test)]
#[path = "openim_sync_tests.rs"]
mod tests;
