use super::clawbot_sync::{Retry, RETRY_AFTER};
use super::openim_sync::OpenImTrigger;
use super::*;
use crate::local_fault::ConnectionFailure;
use wechat_error::codes;
use wechat_protocol::favorites::FavoriteSyncScene;
use wechat_protocol::openim::{ContactSyncScene, OPENIM_SELECTOR};
use wechat_protocol::wire::{Heartbeat, SyncBatch};

fn heartbeat_interval(heartbeat: &Heartbeat) -> Duration {
    Duration::from_secs((heartbeat.next_interval as u64).clamp(30, 180))
}
impl Core {
    pub(super) fn push_connected(&self, account: &str) -> bool {
        self.push_health
            .lock()
            .ok()
            .and_then(|m| m.get(account).cloned())
            .is_some_and(|ready| ready.load(Ordering::Acquire))
    }
    fn push_allowed(&self, account: &str) -> Result<bool> {
        Ok(!self.stopping.load(Ordering::SeqCst)
            && self.store.runtime(account, "desired")?.as_deref() == Some(b"connected")
            && self.store.runtime(account, "logged-out")?.is_none()
            && self
                .store
                .runtime(account, "validated-generation")?
                .as_deref()
                == Some(self.ownership_generation.as_bytes()))
    }
    /// Refuse once the account was signed out or disconnected after `fence`.
    fn check_not_signed_out(&self, account: &str, fence: &SessionFence) -> Result<()> {
        if !self.push_allowed(account)?
            || self.store.runtime(account, "logout-epoch")? != fence.logout_epoch
        {
            bail!(codes::PUSH_SESSION_SUPERSEDED);
        }
        Ok(())
    }
    pub(super) fn push_state(&self, account: &str, fence: &SessionFence) -> Result<AccountState> {
        self.check_not_signed_out(account, fence)?;
        let state = self.account_state(account)?;
        if authorization(&state)? != fence.authorization {
            bail!(codes::PUSH_SESSION_SUPERSEDED);
        }
        Ok(state)
    }
    pub(super) fn save_push_state(
        &self,
        account: &str,
        state: &AccountState,
        expected: &[u8],
        fence: &SessionFence,
    ) -> Result<()> {
        let current = self.push_state(account, fence)?;
        self.check_state_profile(account, state)?;
        if let Some(accepted) = self.persisted_native_state(account, state)? {
            let _ = self.project_saved_login(account, &accepted);
            return Ok(());
        }
        // Concurrent requests may reseal identical credentials with a new nonce.
        // Preserve that stored record when the returned state already matches it.
        // A changed cookie or credential still requires the original CAS below.
        let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
        let returned_bytes = zeroize::Zeroizing::new(serde_json::to_vec(state)?);
        if current_bytes.as_slice() == returned_bytes.as_slice()
            && self.store.runtime(account, "account-state")?.as_deref() != Some(expected)
        {
            return Ok(());
        }
        let sealed = self.vault.seal(account, "account-state", &returned_bytes)?;
        self.store.save_push_authorization(
            account,
            &sealed,
            expected,
            fence.logout_epoch.as_deref(),
        )?;
        let _ = self.project_saved_login(account, state);
        Ok(())
    }
    pub(super) fn start_push_worker(self: &Arc<Self>, account: &str) -> Result<()> {
        let ready = Arc::new(AtomicBool::new(false));
        self.push_health
            .lock()
            .map_err(|_| anyhow::anyhow!("push manager unavailable"))?
            .insert(account.into(), ready.clone());
        let core = self.clone();
        let account = account.to_owned();
        tokio::spawn(async move {
            let mut backoff = 1;
            while !core.stopping.load(Ordering::SeqCst) && core.store.account(&account).is_ok() {
                if core.push_allowed(&account).unwrap_or(false) {
                    let result = core.push_session(&account, &ready).await;
                    let was_ready = ready.swap(false, Ordering::AcqRel);
                    if was_ready {
                        backoff = 1;
                    }
                    if let Err(error) = result {
                        if core.push_allowed(&account).unwrap_or(false) {
                            let event = wechat_store::Diagnostic::new(
                                wechat_store::EventKind::AccountPush,
                                json!({
                                    "state": "reconnecting",
                                    "fallback": "heartbeat_polling",
                                    "reason": ConnectionFailure::of(&error).reason(),
                                }),
                            );
                            let minute = wechat_store::unix_seconds() / 60;
                            let _ = core.store.append_event_once(
                                &account,
                                &format!("push:reconnecting:{minute}"),
                                &event,
                            );
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(backoff)).await;
                    backoff = (backoff * 2).min(60);
                } else {
                    ready.store(false, Ordering::Release);
                    backoff = 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            ready.store(false, Ordering::Release);
        });
        Ok(())
    }
    async fn push_session(self: &Arc<Self>, account: &str, ready: &AtomicBool) -> Result<()> {
        self.push_session_request(account, |fence| {
            self.push_session_active(account, ready, fence)
        })
        .await
    }
    async fn push_session_active(
        self: &Arc<Self>,
        account: &str,
        ready: &AtomicBool,
        fence: SessionFence,
    ) -> Result<()> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let owned = account.to_owned();
        let (mut connection, fence, heartbeat) = blocking(move || {
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            if !core.push_allowed(&owned)? {
                bail!(codes::PUSH_SESSION_SUPERSEDED);
            }
            let mut state = core.push_state(&owned, &fence)?;
            let expected = core
                .store
                .runtime(&owned, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let cursor = core.cursor(&owned)?;
            let (connection, heartbeat) = permit.transfer(&core, &owned, || {
                let mut connection = core.account_upstream(&owned)?.push_connection(&state)?;
                let heartbeat = connection.heartbeat(&mut state, &cursor)?;
                Ok((connection, heartbeat))
            })?;
            core.save_push_state(&owned, &state, &expected, &fence)?;
            Ok((connection, fence, heartbeat))
        })
        .await?;
        // Catch-up uses the same durable staging/projection path as manual sync.
        // Only a fully drained baseline makes later commits live inbound events.
        connection = self.drain_push_sync(account, connection, &fence, 6).await?;
        // Linux's post-login order: NewSync, then WeCom 810, the contact
        // drain, then WeCom 15031 (scene 7).
        let login = self
            .run_openim_sync(account, &fence, OpenImTrigger::Login)
            .await;
        self.openim_outcome(account, login)?;
        self.drain_contact_sync(account, &fence, ContactSyncScene::Login, 0)
            .await?;
        let login = self
            .drain_openim_contact_sync(
                account,
                &fence,
                ContactSyncScene::Login,
                0,
                OpenImTrigger::Login,
            )
            .await;
        self.openim_outcome(account, login)?;
        self.clawbot_sync_on_connect(account, &fence).await?;
        // A sign-out during the drains must not be announced as connected.
        self.check_not_signed_out(account, &fence)?;
        ready.store(true, Ordering::Release);
        // The push request itself returns only when the connection ends.
        self.session_accepted(account, &fence, "push");
        self.start_favorites_sync(account, FavoriteSyncScene::Login);
        // Exit any longer polling sleep so push-connected housekeeping and
        // backed-off background work resume on the shorter push cadence.
        self.wake_account(account);
        // The official client sends sticker pieces on the long link while it is
        // connected. This session runs them between polls until it ends.
        let long_link = self.open_long_link(account, connection.as_ref());
        let mailbox = long_link
            .as_ref()
            .map(|registration| registration.mailbox.clone());
        self.sticker_reconnected(account)?;
        self.store.append_event(
            account,
            &wechat_store::Diagnostic::new(wechat_store::EventKind::AccountPush, json!({"state":"connected","transport":if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {"simulator"} else {"native_longlink"}})),
        )?;
        let mut next_heartbeat = Instant::now() + heartbeat_interval(&heartbeat);
        let _running = self.loop_running(crate::LoopKind::Push);
        loop {
            let _pass = self.loop_pass(crate::LoopKind::Push);
            self.push_state(account, &fence)?;
            if Instant::now() >= next_heartbeat {
                let _beat = self.loop_pass(crate::LoopKind::PushHeartbeat);
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let owned = account.to_owned();
                let active = fence.clone();
                let result = blocking(move || {
                    let mut permit = crate::account_network::AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let mut state = core.push_state(&owned, &active)?;
                    let expected = core
                        .store
                        .runtime(&owned, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let cursor = core.cursor(&owned)?;
                    let beat = permit
                        .transfer(&core, &owned, || connection.heartbeat(&mut state, &cursor))?;
                    core.save_push_state(&owned, &state, &expected, &active)?;
                    Ok((connection, beat))
                })
                .await?;
                next_heartbeat = Instant::now() + heartbeat_interval(&result.1);
                connection = self
                    .on_push_heartbeat(account, result.0, &fence, &result.1)
                    .await?;
            }
            self.retry_clawbot_sync(account, &fence, Some(Instant::now()))
                .await?;
            let pieces = mailbox.clone();
            let result = blocking(move || {
                let notification = poll_with_long_link(
                    connection.as_mut(),
                    pieces.as_deref(),
                    Duration::from_secs(1),
                )?;
                Ok((connection, notification))
            })
            .await?;
            connection = result.0;
            if let Some(notification) = result.1 {
                connection = self
                    .on_push_notice(account, connection, &fence, notification)
                    .await?;
            }
        }
    }
    /// Act on a push heartbeat's selector. The Moments sync is asked for
    /// first, so a failed message drain can't drop it; it still waits for the
    /// last page of a catch-up. Then message work, then WeCom sync.
    pub(crate) async fn on_push_heartbeat(
        self: &Arc<Self>,
        account: &str,
        mut connection: Box<dyn crate::upstream::PushConnection>,
        fence: &SessionFence,
        beat: &wechat_protocol::wire::Heartbeat,
    ) -> Result<Box<dyn crate::upstream::PushConnection>> {
        if beat.requests_moments_sync() {
            self.request_moments_sync(account, true);
        }
        if beat.requests_message_sync() {
            connection = self.drain_push_sync(account, connection, fence, 7).await?;
        }
        if beat.selector & OPENIM_SELECTOR != 0 {
            let run = self
                .run_openim_sync(account, fence, OpenImTrigger::Heartbeat)
                .await;
            self.openim_outcome(account, run)?;
        }
        self.retry_clawbot_sync(account, fence, None).await?;
        Ok(connection)
    }
    /// Act on one push notice: the contact or WeCom contact sync, WeCom
    /// sync, the Favorites sync, or message work and the Moments sync. A
    /// notice's Moments bit is taken first, so a failed sync can't drop it.
    pub(crate) async fn on_push_notice(
        self: &Arc<Self>,
        account: &str,
        mut connection: Box<dyn crate::upstream::PushConnection>,
        fence: &SessionFence,
        notification: wechat_protocol::push::Notification,
    ) -> Result<Box<dyn crate::upstream::PushConnection>> {
        // Recheck after waiting; an old socket cannot act after logout,
        // disconnect or replacement of its authenticated key generation.
        self.push_state(account, fence)?;
        // Counted, not logged: one event per notice crowded the event log.
        self.count_sync(crate::SyncWork::PushNotice);
        if notification.is_contact_notice() {
            let notify = u64::from(notification.selector);
            let run = self
                .drain_contact_sync(account, fence, ContactSyncScene::Notified, notify)
                .await;
            self.sync_outcome(crate::SyncWork::ContactSyncFailed, run)?;
        } else if notification.is_openim_contact_notice() {
            let notify = u64::from(notification.selector);
            let run = self
                .drain_openim_contact_sync(
                    account,
                    fence,
                    ContactSyncScene::Notified,
                    notify,
                    OpenImTrigger::Notified,
                )
                .await;
            self.openim_outcome(account, run)?;
        } else if notification.is_openim_sync_notice() {
            // The same notice can also carry the Moments bit.
            if notification.requests_moments_sync() {
                self.request_moments_sync(account, true);
            }
            let run = self
                .run_openim_sync(account, fence, OpenImTrigger::Push)
                .await;
            self.openim_outcome(account, run)?;
        } else if notification.is_clawbot_notice() {
            self.clawbot_sync_with(account, fence, Retry::Soon(Instant::now() + RETRY_AFTER))
                .await?;
        } else if notification.is_clawbot_contact_notice() {
            let run = self.refresh_clawbot_contacts(account, fence, false).await;
            self.sync_outcome(crate::SyncWork::ClawBotSyncFailed, run)?;
        } else if notification.is_typing_ticket_notice() {
            let _ = self
                .refresh_typing_tickets_if_active(
                    account,
                    fence,
                    wechat_protocol::typing::TICKET_SYNC_SCENE_NOTIFIED,
                )
                .await;
        } else if notification.is_favorites_notice() {
            // Every notice runs the whole sync, as the official client
            // does, whatever stream it names.
            self.start_favorites_sync(account, FavoriteSyncScene::Notified);
        } else {
            // A sync notice asks for message work, the Moments sync or both;
            // a Moments-only notice syncs no messages. The Moments sync waits
            // for the last page of the message catch-up.
            if notification.requests_moments_sync() {
                self.request_moments_sync(account, true);
            }
            if notification.requests_message_sync() {
                connection = self.drain_push_sync(account, connection, fence, 1).await?;
            }
        }
        Ok(connection)
    }
    pub(super) async fn drain_push_sync(
        self: &Arc<Self>,
        account: &str,
        mut connection: Box<dyn crate::upstream::PushConnection>,
        fence: &SessionFence,
        scene: u32,
    ) -> Result<Box<dyn crate::upstream::PushConnection>> {
        let mut openim_wanted = false;
        for _ in 0..8 {
            let replay = self.lock_sync_replay(account).await?;
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let owned = account.to_owned();
            let active = fence.clone();
            let (next, continuation, openim) = blocking(move || {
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
                let cursor = core.cursor(&owned)?;
                let batch = permit.transfer(&core, &owned, || {
                    connection.sync(&mut state, &cursor, scene)
                })?;
                core.save_push_state(&owned, &state, &expected, &active)?;
                let continuation = batch.continuation;
                // Linux runs WeCom sync (CGI 810) when a NewSync continue flag
                // has its bit.
                let openim = batch.flags & OPENIM_SELECTOR != 0;
                let replay_fence = core.session_fence(&owned)?;
                core.commit_sync_batch_with_yield(
                    &owned,
                    batch,
                    Some(&mut || {
                        permit.transfer(&core, &owned, || Ok(()))?;
                        // A long link also needs validation by the current daemon
                        // owner after a yield, even if its credentials still match.
                        core.push_state(&owned, &replay_fence).map(|_| ())
                    }),
                )?;
                Ok((connection, continuation, openim))
            })
            .await?;
            connection = next;
            openim_wanted |= openim;
            if !continuation {
                if openim_wanted {
                    let run = self
                        .run_openim_sync(account, fence, OpenImTrigger::NewSyncFlag)
                        .await;
                    self.openim_outcome(account, run)?;
                }
                return Ok(connection);
            }
        }
        // Never leave a truncated catch-up falsely classified as live. The
        // fallback/reconnect resumes from the already durable received cursor.
        bail!("Native push sync page limit")
    }
    #[cfg(test)]
    pub(crate) fn commit_sync_batch(
        self: &Arc<Self>,
        account: &str,
        batch: SyncBatch,
    ) -> Result<Value> {
        self.commit_sync_batch_with_yield(account, batch, None)
    }

    /// Journal the whole response and received cursor before applying it in chunks.
    pub(crate) fn commit_sync_batch_with_yield(
        self: &Arc<Self>,
        account: &str,
        batch: SyncBatch,
        yield_writer: Option<&mut dyn FnMut() -> Result<()>>,
    ) -> Result<Value> {
        let caught_up = self.store.runtime(account, "history-caught-up")?.is_some();
        let origin = if caught_up { "live" } else { "catchup" };
        let raw = serde_json::to_vec(&batch)?;
        let id = format!("{:x}", Sha256::digest(&raw));
        // The origin is staged with the batch, so a stop right after staging
        // can't leave a live batch to be replayed as catch-up.
        let fresh = self.store.stage_sync_if_new(
            account,
            &id,
            &self.vault.seal(account, &format!("apply:{id}"), &raw)?,
            &self.vault.seal(account, "received-cursor", &batch.cursor)?,
            origin,
        )?;
        if fresh {
            crate::calls::notifications::after_sync_staged(self, account, &id, &batch, origin);
        }
        let continuation = batch.continuation;
        let command_count = batch.commands.len();
        // The reply's continue flag can ask for a Moments sync, as in the
        // official client after every NewSync reply.
        let moments = batch.requests_moments_sync();
        drop(batch);
        // Noted before projection, so a failed projection can't drop it.
        self.defer_moments_sync(account, moments);
        let projection = self.project_pending_with_yield(account, true, yield_writer)?;
        let _ = self.schedule_sticker_reconciliation(account);
        // Only a worker start clears it, so a batch that found it set has
        // nothing to write.
        if !continuation && !caught_up {
            self.store.put_runtime(account, "history-caught-up", b"1")?;
            self.queue_contact_profile_backfill(account)?;
        }
        self.count_sync(crate::SyncWork::SyncBatch);
        let pending = self.store.pending_sync_count(account)?;
        self.after_newsync_page(account, continuation, moments, pending)?;
        Ok(
            json!({"batchId":id,"commandCount":command_count,"continuation":continuation,"projection":projection,"profileProjection":if pending==0{"complete"}else{"pending"},"checkpointProjection":if self.store.pending_cursor_projection(account)?{"pending"}else{"complete"}}),
        )
    }
}

/// Wait up to `timeout` for a notification. With a long-link mailbox, poll in
/// short slices and run queued sticker pieces between them, so a piece waits at
/// most one slice for the session.
fn poll_with_long_link(
    connection: &mut dyn crate::upstream::PushConnection,
    mailbox: Option<&crate::long_link::LongLinkMailbox>,
    timeout: Duration,
) -> Result<Option<wechat_protocol::push::Notification>> {
    let Some(mailbox) = mailbox else {
        return connection.poll(timeout);
    };
    let deadline = Instant::now() + timeout;
    loop {
        let size = mailbox.sticker_chunk_size;
        mailbox.run(|chunk| {
            connection.send_sticker_chunk(&chunk.borrowed(), size, chunk.quote.clone())
        })?;
        mailbox.run_typing(|frame| {
            connection.send_typing(frame.status, &frame.receiver, &frame.ticket)
        })?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        if let Some(notification) = connection.poll(remaining.min(Duration::from_millis(50)))? {
            return Ok(Some(notification));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cookie_rotation_keeps_socket_but_key_routing_or_identity_changes_do_not() {
        let original = super::super::tests::state();
        let mut changed = original.clone();
        changed.cookie = vec![1, 2, 3];
        assert_eq!(
            authorization(&original).unwrap(),
            authorization(&changed).unwrap()
        );
        for which in 0..5 {
            let mut changed = original.clone();
            match which {
                0 => changed.request_key[0] ^= 1,
                1 => changed.uin += 1,
                2 => changed.device.device_id[0] ^= 1,
                3 => changed.long_host = "sglong.wechat.com".into(),
                _ => changed.auto_auth_key = vec![9; 16],
            }
            assert_ne!(
                authorization(&original).unwrap(),
                authorization(&changed).unwrap()
            );
        }
    }
    #[test]
    fn push_admission_and_notifications_cannot_cross_disconnect_logout_or_renewal() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let state = super::super::tests::state();
        core.save_state("one", &state).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        let fence = SessionFence {
            authorization: authorization(&state).unwrap(),
            logout_epoch: None,
        };
        assert!(core.push_state("one", &fence).is_err());
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        assert!(core.push_state("one", &fence).is_ok());
        core.disconnect("one").unwrap();
        assert!(core.push_state("one", &fence).is_err());
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let mut renewed = state.clone();
        renewed.request_key[0] ^= 1;
        core.save_state("one", &renewed).unwrap();
        assert!(core.push_state("one", &fence).is_err());
        core.save_state("one", &state).unwrap();
        store.put_runtime("one", "logout-epoch", b"new").unwrap();
        assert!(core.push_state("one", &fence).is_err());
        assert_eq!(
            heartbeat_interval(&Heartbeat {
                next_interval: 149,
                selector: 6
            }),
            Duration::from_secs(149)
        );
    }
    #[test]
    fn save_push_state_preserves_concurrent_identical_reseal_but_rejects_stale_cookie_write() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let state = super::super::tests::state();
        core.save_state("one", &state).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let fence = SessionFence {
            authorization: authorization(&state).unwrap(),
            logout_epoch: None,
        };
        let expected = store.runtime("one", "account-state").unwrap().unwrap();
        // Reseal the exact same credentials with a fresh nonce, as another
        // concurrent request may do while push I/O is in flight.
        core.save_state("one", &state).unwrap();
        let resealed = store.runtime("one", "account-state").unwrap().unwrap();
        assert_ne!(resealed, expected);
        assert!(core
            .save_push_state("one", &state, &expected, &fence)
            .is_ok());
        // A mutated cookie still requires the original CAS and fails against a stale expected record.
        let mut rotated = state.clone();
        rotated.cookie = vec![9, 8, 7];
        assert!(core
            .save_push_state("one", &rotated, &expected, &fence)
            .is_err());
    }
}
