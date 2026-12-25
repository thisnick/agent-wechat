//! Receiving WeChat ClawBot (`@weclaw`) chats. They arrive on their own sync
//! stream (CGI 3673), which a ReliableNotify push announces. Each page is
//! staged in the message journal as ordinary add-message commands, so storing,
//! unread counts and events work as they do for NewSync, and the message
//! SyncKey stays as it was. The stream's position is saved after its page is
//! staged: a stop in between reads that page again, and messages already in
//! the profile are not added twice.
use super::*;
use wechat_protocol::byp_sync::BypSyncPage;
use wechat_protocol::wire::{SyncBatch, SyncCommand};

const POSITION: &str = "clawbot-received-position";
/// Message types a forward can send on to a ClawBot chat.
const TEXT: i64 = 1;
const IMAGE: i64 = 3;
const VIDEO: i64 = 43;
/// NewSync's add-message command.
const ADD_MESSAGE: i32 = 5;
/// Most pages read at once; the next heartbeat goes on from there.
const PAGE_LIMIT: usize = 8;

/// How long after a failed sync it is tried again.
pub(super) const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// When a failed sync is made up for, unless a new notice does so first.
#[derive(Clone, Copy)]
pub(super) enum Retry {
    /// Once this time has come.
    Soon(Instant),
    /// With the next heartbeat.
    Heartbeat,
}

/// Refuse what the ClawBot send service does not take. It takes plain text,
/// images, videos, files and voice notes.
pub(crate) fn ensure_supported(thread: &str, supported: bool) -> Result<()> {
    anyhow::ensure!(
        supported || !wechat_protocol::byp_sync::is_clawbot_chat(thread),
        codes::CLAWBOT_SEND_UNSUPPORTED
    );
    Ok(())
}

/// Whether forwarding this message on its own sends something a ClawBot chat
/// takes. A quote reply is forwarded as its text.
fn forwardable(message: &wechat_profile::Message) -> bool {
    use crate::app_subtypes::{FILE, MESSAGE_TYPE, QUOTE};
    match message.message_type {
        TEXT | IMAGE | VIDEO => true,
        MESSAGE_TYPE => matches!(crate::recall_window::subtype(message), Some(FILE | QUOTE)),
        _ => false,
    }
}

impl Core {
    /// Refuse a forward to a ClawBot chat that would send anything other than
    /// text, images, videos and files, before any of it is sent. A source that
    /// cannot be read is left to the forward's own checks.
    pub(crate) async fn ensure_clawbot_forward(
        self: &Arc<Self>,
        account: &str,
        request: &crate::MessageForwardRequest,
    ) -> Result<()> {
        if !wechat_protocol::byp_sync::is_clawbot_chat(&request.destination) {
            return Ok(());
        }
        request.validate()?;
        ensure_supported(
            &request.destination,
            request.mode == crate::MessageForwardMode::Separate,
        )?;
        let (core, account, request) = (self.clone(), account.to_owned(), request.clone());
        blocking(move || {
            let reader = core.profile_reader_owned(&account)?;
            for id in &request.message_ids {
                let source = reader.message(&crate::source_message_id(id)?, None);
                ensure_supported(
                    &request.destination,
                    source.map_or(true, |m| forwardable(&m)),
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Read the ClawBot stream, and leave a failure to `retry` and pages past
    /// the limit to the next heartbeat. A rejected
    /// session ends the push session instead; the next one gets a new notice.
    /// Then read the contact records of chats that have none, which waits for
    /// the next notice when it fails.
    pub(super) async fn clawbot_sync_with(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        retry: Retry,
    ) -> Result<()> {
        let run = self.run_clawbot_sync(account, fence).await;
        {
            let mut retries = self.clawbot_retries.lock().unwrap();
            match run {
                Ok(false) => retries.remove(account),
                Ok(true) => retries.insert(account.to_owned(), Retry::Heartbeat),
                Err(_) => retries.insert(account.to_owned(), retry),
            };
        }
        let mut run = run.map(drop);
        if run.is_ok() {
            run = self.refresh_clawbot_contacts(account, fence, true).await;
        }
        self.sync_outcome(crate::SyncWork::ClawBotSyncFailed, run)
    }

    /// Make up for a failed sync, if there is one: at `now` when its time has
    /// come, or in any case with a heartbeat, which passes no time.
    pub(super) async fn retry_clawbot_sync(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        now: Option<Instant>,
    ) -> Result<()> {
        let retry = self.clawbot_retries.lock().unwrap().get(account).copied();
        let due = match (retry, now) {
            (None, _) | (Some(Retry::Heartbeat), Some(_)) => false,
            (Some(_), None) => true,
            (Some(Retry::Soon(at)), Some(now)) => now >= at,
        };
        if due {
            self.clawbot_sync_with(account, fence, Retry::Heartbeat)
                .await?;
        }
        Ok(())
    }

    /// Read the ClawBot stream until it has no more, or up to the page limit.
    /// Returns whether pages are left.
    pub(super) async fn run_clawbot_sync(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
    ) -> Result<bool> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(false);
        }
        for _ in 0..PAGE_LIMIT {
            let replay = self.lock_sync_replay(account).await?;
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let owned = account.to_owned();
            let active = fence.clone();
            let more = blocking(move || {
                let _replay = replay;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let mut state = core.push_state(&owned, &active)?;
                if core.cursor(&owned)?.is_empty() {
                    // The message sync runs first: its journal, which these
                    // messages share, has no SyncKey to keep yet.
                    return Ok(false);
                }
                let expected = core
                    .store
                    .runtime(&owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let position = core.clawbot_position(&owned)?;
                let upstream = core.account_upstream(&owned)?;
                let page = permit.transfer(&core, &owned, || {
                    upstream.clawbot_sync(&mut state, &position)
                })?;
                core.save_push_state(&owned, &state, &expected, &active)?;
                let more = page.more && page.position != position;
                core.commit_clawbot_page(&owned, page)?;
                Ok(more)
            })
            .await?;
            if !more {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The saved position, empty before the first page.
    fn clawbot_position(&self, account: &str) -> Result<Vec<u8>> {
        match self.store.runtime(account, POSITION)? {
            Some(sealed) => Ok(self.vault.open_record(account, POSITION, &sealed)?.to_vec()),
            None => Ok(Vec::new()),
        }
    }

    /// Stage a page's messages, save its position, then apply what is pending.
    fn commit_clawbot_page(&self, account: &str, page: BypSyncPage) -> Result<()> {
        let first = self.store.runtime(account, POSITION)?.is_none();
        if !page.messages.is_empty() {
            let batch = SyncBatch {
                code: 0,
                flags: 0,
                cursor: self.cursor(account)?,
                commands: page
                    .messages
                    .into_iter()
                    .map(|payload| SyncCommand {
                        id: ADD_MESSAGE,
                        payload,
                    })
                    .collect(),
                continuation: false,
            };
            let raw = zeroize::Zeroizing::new(serde_json::to_vec(&batch)?);
            let id = format!("clawbot:{:x}", Sha256::digest(raw.as_slice()));
            // The first page holds messages from before this device joined.
            let origin = if first { "catchup" } else { "live" };
            self.store.stage_sync_if_new(
                account,
                &id,
                &self.vault.seal(account, &format!("apply:{id}"), &raw)?,
                &self.vault.seal(account, "received-cursor", &batch.cursor)?,
                origin,
            )?;
        }
        self.store.put_runtime(
            account,
            POSITION,
            &self.vault.seal(account, POSITION, &page.position)?,
        )?;
        self.project_pending_with_yield(account, true, None)?;
        self.count_sync(crate::SyncWork::ClawBotSyncBatch);
        Ok(())
    }
}

#[cfg(test)]
#[path = "clawbot_sync_tests.rs"]
mod tests;
