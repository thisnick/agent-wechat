//! The Moments sync (CGI 214 `mmsnssync`), as the official Linux client runs
//! it: one request per trigger (a push notice, a heartbeat or a NewSync reply
//! whose selector has
//! [`SYNC_SELECTOR`](wechat_protocol::moments::SYNC_SELECTOR)), never repeated for its continue
//! flag, with triggers that arrive while one runs folded into one more run.
//! Nothing starts it at login, start-up or when Moments are read. While a
//! NewSync catch-up runs page by page, a Moments sync waits until its last
//! page: the official client's later NewSync pages send the key its own
//! earlier pages returned, so a Moments merge between them never changes
//! what they send; here every page sends the stored key.
//!
//! There is one account sync key, shared with NewSync: the sealed received
//! cursor. The reply's key is merged into the stored key (union by key ID,
//! the larger value of each) under the sync-replay and account locks NewSync
//! pages hold, and staged with the raw reply in one sidecar transaction over
//! the very key the merge read, before anything is applied. The staged reply
//! is then applied to the official `sns.db` and retired; until then the
//! profile checkpoint waits, so the profile never holds a key whose Moments
//! commands it lacks. A restart applies what is staged again: every write is
//! idempotent and the single-post requests it makes are reads.
use crate::account_network::AccountNetworkPermit;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments, moments_view, Core};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use wechat_error::{codes, ErrorCode};
use wechat_profile::{
    MomentActionGroupInput, MomentActionInput, MomentSyncWrite, MomentTimeline, ProfileError,
    MOMENT_COMMENT_FLAG_MUTED,
};
use wechat_protocol::moments::{
    SnsActionGroup, SnsActionKind, SnsObject, SyncItem, SyncReply, SYNC_CMD_ACTION_GROUP,
    SYNC_CMD_OBJECT,
};

/// The durable intent named for Moments sync profile writes.
const INTENT: &str = "moments-sync";

/// Whether a Moments sync is running for an account, what was asked for
/// while it ran, and whether a NewSync catch-up is between pages.
#[derive(Default)]
pub(crate) struct SyncRun {
    running: bool,
    request: bool,
    apply: bool,
    /// The last NewSync page said more pages follow. A Moments sync waits
    /// until a page says none do; a catch-up stopped early keeps it waiting
    /// until the next one finishes.
    newsync_continuing: bool,
    /// A Moments sync asked for while a catch-up was between pages.
    deferred: bool,
}

/// Why a command of a sync reply is left unapplied.
#[derive(Clone, Copy)]
enum Skipped {
    /// Not a post or a notice.
    UnknownCommand,
    /// A payload that does not decode.
    Undecodable,
    /// An advertising notice, which the official advertising handler takes.
    Advertising,
    /// A notice type the official client does not handle.
    UnknownAction,
    /// A write the profile refuses for good: over a bound, or an `sns.db`
    /// layout this build doesn't write.
    Unwritable,
    /// A staged reply this build can't read back.
    UnreadableReply,
}

impl Skipped {
    fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::UnknownCommand => ("moments_unknown_command", "unsupported_moments_command"),
            Self::Undecodable => ("moments_undecodable_command", "invalid_moments_command"),
            Self::Advertising => (
                "moments_advertising_action",
                "moments_advertising_out_of_scope",
            ),
            Self::UnknownAction => ("moments_unknown_action", "unsupported_moments_action"),
            Self::Unwritable => ("moments_unwritable_command", "moments_profile_refused"),
            Self::UnreadableReply => ("moments_unreadable_reply", "invalid_moments_reply"),
        }
    }
}

/// Whether the profile refused a write for good: something over one of its
/// bounds, or an `sns.db` layout this build doesn't write. Writing it again
/// would fail again, so its command is skipped as handled. Any other failure
/// (a busy or unowned profile, a file error) may pass later.
fn refused_for_good(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<ProfileError>()
        .is_some_and(profile_refused)
}

/// [`refused_for_good`] for a profile error itself.
fn profile_refused(error: &ProfileError) -> bool {
    matches!(
        error,
        ProfileError::ResourceLimit | ProfileError::UnsupportedSchema(_)
    )
}

/// Whether a failed single-post read stops applying a staged reply, which
/// is then applied again later, rather than leaving that post's notices out.
/// Only a definite answer from WeChat (a refusal, no such post, or a reply it
/// accepted but that cannot be read) or a post the profile refuses for good
/// leaves them out, as the official client does when its read fails; a
/// transport failure, an unavailable session or an unwritable profile stops
/// the apply, so an outage never drops notices.
fn stops_apply(error: &anyhow::Error) -> bool {
    !refused_for_good(error)
        && !matches!(
            ErrorCode::of(error),
            Some(codes::MOMENTS_REJECTED | codes::MOMENTS_REPLY_INVALID | codes::MOMENT_NOT_FOUND)
        )
}

/// The code to log for a failed Moments step.
fn code_of(error: &anyhow::Error) -> &'static str {
    ErrorCode::of(error).map_or(codes::MOMENTS_REQUEST_FAILED.as_str(), |c| c.as_str())
}

impl Core {
    /// Ask for a Moments sync (`request`) or only for staged replies to be
    /// applied. A run already going takes the request after it ends; nothing
    /// runs outside a Tokio runtime.
    pub(crate) fn request_moments_sync(self: &Arc<Self>, account: &str, request: bool) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let start = match self.moments.lock() {
            Ok(mut memory) => {
                let run = memory.sync_runs.entry(account.to_owned()).or_default();
                run.request |= request;
                run.apply = true;
                !std::mem::replace(&mut run.running, true)
            }
            Err(_) => false,
        };
        if start {
            let core = self.clone();
            let account = account.to_owned();
            runtime.spawn(async move { core.moments_sync_loop(&account).await });
        }
    }

    /// Take note of a committed NewSync page: whether more pages follow
    /// (`continuation`), whether its continue flag asks for a Moments sync
    /// (`moments`), and how much sync work is pending. A Moments sync asked
    /// for during a catch-up runs once its last page is in; a reply staged
    /// before a restart is applied then too.
    pub(crate) fn after_newsync_page(
        self: &Arc<Self>,
        account: &str,
        continuation: bool,
        moments: bool,
        pending: usize,
    ) -> Result<()> {
        let fire = match self.moments.lock() {
            Ok(mut memory) => {
                let run = memory.sync_runs.entry(account.to_owned()).or_default();
                run.newsync_continuing = continuation;
                run.deferred |= moments;
                !continuation && std::mem::take(&mut run.deferred)
            }
            Err(_) => false,
        };
        if fire {
            self.request_moments_sync(account, true);
        } else if !continuation && pending != 0 && self.store.has_pending_moments_sync(account)? {
            self.request_moments_sync(account, false);
        }
        Ok(())
    }

    /// Note that a NewSync page's continue flag asked for a Moments sync, so
    /// that it runs after the catch-up's last page even when applying this
    /// page fails.
    pub(crate) fn defer_moments_sync(&self, account: &str, moments: bool) {
        if !moments {
            return;
        }
        if let Ok(mut memory) = self.moments.lock() {
            memory
                .sync_runs
                .entry(account.to_owned())
                .or_default()
                .deferred = true;
        }
    }

    /// Whether a NewSync catch-up is between pages; if so, the Moments sync
    /// is marked to run after its last page.
    fn defer_during_catch_up(&self, account: &str) -> bool {
        match self.moments.lock() {
            Ok(mut memory) => {
                let run = memory.sync_runs.entry(account.to_owned()).or_default();
                run.deferred |= run.newsync_continuing;
                run.newsync_continuing
            }
            Err(_) => false,
        }
    }

    async fn moments_sync_loop(self: Arc<Self>, account: &str) {
        loop {
            let next = match self.moments.lock() {
                Ok(mut memory) => {
                    let run = memory.sync_runs.entry(account.to_owned()).or_default();
                    let next = (run.apply || run.request).then_some(run.request);
                    run.request = false;
                    run.apply = false;
                    if next.is_none() {
                        run.running = false;
                    }
                    next
                }
                Err(_) => None,
            };
            let Some(request) = next else {
                return;
            };
            if let Err(error) = self.apply_staged_moments(account).await {
                // Nothing was sent: the request stays for the next trigger,
                // and this run ends rather than trying again at once.
                if let Ok(mut memory) = self.moments.lock() {
                    let run = memory.sync_runs.entry(account.to_owned()).or_default();
                    run.request |= request;
                    run.running = false;
                }
                let code = code_of(&error);
                eprintln!("[wechat-moments] staged Moments replies stopped with {code}: {error:#}");
                return;
            }
            if request {
                if let Err(error) = self.moments_sync_and_apply(account).await {
                    let code = code_of(&error);
                    eprintln!("[wechat-moments] Moments sync stopped with {code}: {error:#}");
                }
            }
        }
    }

    /// Run one sync and apply its reply.
    async fn moments_sync_and_apply(self: &Arc<Self>, account: &str) -> Result<()> {
        if self.moments_sync_request(account).await? {
            self.apply_staged_moments(account).await?;
        }
        Ok(())
    }

    /// Send one Moments sync and stage its reply with the merged key.
    /// Returns `false` when this account takes no Moments sync (an upstream
    /// that does not answer Moments, or no profile this daemon may write).
    async fn moments_sync_request(self: &Arc<Self>, account: &str) -> Result<bool> {
        if !self.upstream.answers_moments() {
            return Ok(false);
        }
        self.session_request(account, "moments_sync", |fence| async move {
            let replay = self.lock_sync_replay(account).await?;
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<bool> {
                let _replay = replay;
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                // Between two pages of a NewSync catch-up nothing merges a
                // key; the last page starts this sync again.
                if core.defer_during_catch_up(&account) {
                    return Ok(false);
                }
                if core.write_options(&account, INTENT).is_err() {
                    return Ok(false);
                }
                let mut state = core.session_state(&account, &fence)?;
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account, "desired")?;
                core.ensure_moments_database(&account, &state)?;
                let key = core.cursor(&account)?;
                let reply = permit.transfer(&core, &account, || {
                    core.moments_read(&account, &mut state, MomentsRequest::Sync(key))
                        .and_then(MomentsReply::sync)
                        .map_err(moments::failed("sync"))
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                core.stage_moments_reply(&account, &reply)?;
                Ok(true)
            })
            .await
            .context("account worker stopped")?
        })
        .await
    }

    /// Merge the reply's key into the stored key and stage both. The merge
    /// keeps key IDs the reply leaves out and takes the larger value of each.
    /// When no key is stored yet, the reply's key is taken as it is: the
    /// official client's merge fails on an empty stored key and drops the
    /// reply's key, which is not repeated here.
    pub(crate) fn stage_moments_reply(&self, account: &str, reply: &SyncReply) -> Result<()> {
        for _ in 0..3 {
            let sealed = self.store.runtime(account, "received-cursor")?;
            let current = match &sealed {
                Some(sealed) => self
                    .vault
                    .open_record(account, "received-cursor", sealed)?
                    .to_vec(),
                None => Vec::new(),
            };
            let merged = wechat_protocol::wire::apply_cursor(&current, &reply.key, 0)?;
            if reply.commands.is_empty() && merged == current {
                return Ok(());
            }
            let raw = serde_json::to_vec(reply)?;
            let id = format!("moments-{:x}", Sha256::digest(&raw));
            let payload = self.vault.seal(account, &format!("apply:{id}"), &raw)?;
            let key = match (&sealed, merged == current) {
                (Some(sealed), true) => sealed.clone(),
                _ if merged.is_empty() => Vec::new(),
                _ => self.vault.seal(account, "received-cursor", &merged)?,
            };
            match self
                .store
                .stage_moments_sync(account, &id, &payload, sealed.as_deref(), &key)
            {
                Ok(_) => return Ok(()),
                Err(error) if codes::MOMENTS_SYNC_KEY_CHANGED.is(&error) => continue,
                Err(error) => return Err(error),
            }
        }
        anyhow::bail!(codes::MOMENTS_SYNC_KEY_CHANGED)
    }

    /// Apply every staged reply, oldest first, then publish the profile
    /// checkpoint when no sync work is left. A reply that fails in transport,
    /// or on a session or profile that may come back, stays staged and is
    /// applied again later. What can never be applied (a command the profile
    /// refuses for good, a staged reply this build can't read) is skipped as
    /// handled with its raw bytes kept, so it never holds the checkpoint back.
    pub(crate) async fn apply_staged_moments(self: &Arc<Self>, account: &str) -> Result<()> {
        let _apply = self.lock_operation(account, "moments_apply").await?;
        let pending = self.store.pending_moments_sync(account)?;
        if pending.is_empty() {
            return Ok(());
        }
        for (id, sealed) in pending {
            let raw = self
                .vault
                .open_record(account, &format!("apply:{id}"), &sealed)?;
            match serde_json::from_slice::<SyncReply>(&raw) {
                Ok(reply) => self.apply_moments_reply(account, &id, reply).await?,
                Err(_) => {
                    let receipt = format!("moments:{id}");
                    self.skip_moments_receipt(
                        account,
                        &receipt,
                        None,
                        &raw,
                        Skipped::UnreadableReply,
                    )?;
                }
            }
            self.store.finish_sync(account, &id)?;
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _guard = guard;
            core.refuse_signed_out(&account)?;
            if core.store.pending_sync_count(&account)? == 0 {
                core.save_profile_checkpoint(&account);
            }
            Ok(())
        })
        .await
        .context("account worker stopped")?
    }

    /// Apply one staged reply as the official client does: a friend's newest
    /// post sets the feed's red-dot row; notices are taken in post creation
    /// order, a deleted post is removed, and every post with a like, comment,
    /// mention or comment deletion is read once (a post whose read fails
    /// keeps its notices out) and stored before its notices are written.
    async fn apply_moments_reply(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        reply: SyncReply,
    ) -> Result<()> {
        let own = self
            .profile_username(account)?
            .context(codes::AUTH_REQUIRED)?;
        // Posts and notices, each with its command's index in the reply.
        let mut objects = Vec::new();
        let mut object_commands = Vec::new();
        let mut groups = Vec::new();
        for (index, item) in reply.commands.iter().enumerate() {
            let skipped = match item.id {
                SYNC_CMD_OBJECT => match SnsObject::decode(&item.payload) {
                    Ok(object) => {
                        objects.push(object);
                        object_commands.push(index);
                        None
                    }
                    Err(_) => Some(Skipped::Undecodable),
                },
                SYNC_CMD_ACTION_GROUP => match SnsActionGroup::decode(&item.payload) {
                    Ok(group) => match group.current.action_kind() {
                        Some(kind) if kind.is_advertising() => Some(Skipped::Advertising),
                        Some(_) => {
                            groups.push((index, group));
                            None
                        }
                        None => Some(Skipped::UnknownAction),
                    },
                    Err(_) => Some(Skipped::Undecodable),
                },
                _ => Some(Skipped::UnknownCommand),
            };
            if let Some(skipped) = skipped {
                self.skip_moments_command(account, id, index, item, skipped)?;
            }
        }
        if let Some((position, tid, top, author_name)) = newest_friend_post(&objects, &own) {
            let index = object_commands[position];
            self.write_top_item(account, id, &reply, index, tid, top, author_name)
                .await?;
        }
        let deleted_in_reply: BTreeSet<u64> = groups
            .iter()
            .filter(|(_, group)| group.current.action_kind() == Some(SnsActionKind::DeletePost))
            .map(|(_, group)| group.id)
            .collect();
        let own_posts =
            crate::moments_feed_status::self_published_posts(&objects, &own, &deleted_in_reply);
        self.announce_self_published_posts(account, own_posts)
            .await?;
        groups.sort_by_key(|(_, group)| group.object_create_time);
        let mut read: BTreeMap<u64, bool> = BTreeMap::new();
        let mut later = Vec::new();
        let mut unread_posts = Vec::new();
        for (index, group) in &groups {
            let index = *index;
            let kind = group.current.action_kind();
            if kind == Some(SnsActionKind::DeletePost) {
                let delete = MomentSyncWrite::DeletePost { tid: group.id };
                self.write_commands(account, id, &reply, vec![(index, delete)])
                    .await?;
                // Only write a non-expiring operational tombstone if the post
                // still has an album row in `SnsUserTimeLineBreakFlagV2` (or
                // its feed removal failed); feed-only posts are already
                // excluded by the official profile itself.
                self.sync_deleted_listed(account, group.id).await?;
                continue;
            }
            let stored = match read.get(&group.id) {
                Some(stored) => *stored,
                None => {
                    let stored = self.read_post_for_sync(account, group.id).await?;
                    read.insert(group.id, stored);
                    stored
                }
            };
            if !stored {
                // Not written; a notice an earlier apply stored before a stop
                // is still announced below.
                unread_posts.push(notice_write(group, &own));
                continue;
            }
            if kind == Some(SnsActionKind::DeleteComment) {
                later.push((index, notice_write(group, &own)));
                continue;
            }
            let muted = group.current.comment_flag & MOMENT_COMMENT_FLAG_MUTED != 0;
            let mute = MomentSyncWrite::Mute {
                tid: group.id,
                muted,
            };
            self.write_commands(account, id, &reply, vec![(index, mute)])
                .await?;
            later.push((index, notice_write(group, &own)));
        }
        // New notices first, then deleted comments, as the official client
        // writes them after reading every post: it collects deleted comments
        // and marks them after its loop, so a comment and its deletion in one
        // reply end deleted.
        later.sort_by_key(|(_, write)| matches!(write, MomentSyncWrite::RetractComment { .. }));
        self.write_commands(account, id, &reply, later).await?;
        self.announce_stored_moment_notices(account, unread_posts)
            .await
    }

    /// Write changes from the reply's commands, each paired with its
    /// command's index, in one transaction, and announce the notices they
    /// name. When the profile refuses them for good, each is written alone
    /// and a refused one's command is skipped as handled, its raw bytes kept
    /// as for any command this build can't apply: one command never holds the
    /// reply, and the profile checkpoint, back. Any other failure is
    /// returned, and the reply is applied again later.
    async fn write_commands(
        self: &Arc<Self>,
        account: &str,
        batch: &str,
        reply: &SyncReply,
        writes: Vec<(usize, MomentSyncWrite)>,
    ) -> Result<()> {
        if writes.is_empty() {
            return Ok(());
        }
        let all = writes.iter().map(|(_, write)| write.clone()).collect();
        if self.write_moments(account, all).await? {
            return Ok(());
        }
        for (index, write) in writes {
            if !self.write_moments(account, vec![write]).await? {
                let item = &reply.commands[index];
                self.skip_moments_command(account, batch, index, item, Skipped::Unwritable)?;
            }
        }
        Ok(())
    }

    /// Read one post with the single-post request and store it. `false` when
    /// the read failed or found no post; an unavailable session or profile
    /// stops the apply instead.
    async fn read_post_for_sync(self: &Arc<Self>, account: &str, id: u64) -> Result<bool> {
        match self
            .refresh_moments(account, MomentTimeline::Feed, 0, Some(id))
            .await
        {
            Ok(refreshed) => Ok(refreshed.found),
            Err(error) if stops_apply(&error) => Err(error),
            Err(error) => {
                let code = code_of(&error);
                eprintln!(
                    "[wechat-moments] a Moments sync post read failed with {code}; its notices are left out"
                );
                Ok(false)
            }
        }
    }

    /// Applying a reply takes the account lock once per step, so a sign-out can
    /// come between two of them. What is left then stays staged.
    pub(crate) fn refuse_signed_out(&self, account: &str) -> Result<()> {
        if self.store.runtime(account, "logged-out")?.is_some() {
            anyhow::bail!(codes::AUTH_REQUIRED);
        }
        Ok(())
    }

    /// Write the feed's top-item red-dot row under the account lock and
    /// announce `moment_feed.updated` once if it committed as an unread post.
    #[allow(clippy::too_many_arguments)]
    async fn write_top_item(
        self: &Arc<Self>,
        account: &str,
        batch: &str,
        reply: &SyncReply,
        index: usize,
        tid: u64,
        write: MomentSyncWrite,
        author_name: Option<String>,
    ) -> Result<()> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account_owned = account.to_owned();
        let written = tokio::task::spawn_blocking(move || -> Result<bool> {
            let _guard = guard;
            core.refuse_signed_out(&account_owned)?;
            let (location, keys) = core.profile_location_keys(&account_owned)?;
            let options = core.write_options(&account_owned, INTENT)?;
            match wechat_profile::apply_moments_sync(&location, &keys, &[write], &options) {
                Err(error) if profile_refused(&error) => return Ok(false),
                result => result?,
            }
            core.announce_moment_feed_update(&account_owned, tid, author_name)?;
            Ok(true)
        })
        .await
        .context("account worker stopped")??;
        if !written {
            let item = &reply.commands[index];
            self.skip_moments_command(account, batch, index, item, Skipped::Unwritable)?;
        }
        Ok(())
    }

    /// Announce remote `moment.published` events for self-authored posts
    /// observed in a Moments sync reply under the account lock.
    async fn announce_self_published_posts(
        self: &Arc<Self>,
        account: &str,
        posts: Vec<(u64, crate::MomentPublishedEvent)>,
    ) -> Result<()> {
        if posts.is_empty() {
            return Ok(());
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account_owned = account.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _guard = guard;
            core.refuse_signed_out(&account_owned)?;
            core.announce_remote_moment_published(&account_owned, posts)
        })
        .await
        .context("account worker stopped")?
    }

    /// Apply Moments sync writes to the profile in one transaction, then
    /// announce the notices they name, both under the account lock. `false`
    /// when the profile refuses the writes for good and nothing was written.
    async fn write_moments(
        self: &Arc<Self>,
        account: &str,
        writes: Vec<MomentSyncWrite>,
    ) -> Result<bool> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || -> Result<bool> {
            let _guard = guard;
            core.refuse_signed_out(&account)?;
            let (location, keys) = core.profile_location_keys(&account)?;
            let options = core.write_options(&account, INTENT)?;
            match wechat_profile::apply_moments_sync(&location, &keys, &writes, &options) {
                Err(error) if profile_refused(&error) => return Ok(false),
                result => result?,
            }
            core.announce_moment_notices(&account, &writes)?;
            Ok(true)
        })
        .await
        .context("account worker stopped")?
    }

    /// Keep a bounded sample of a command this build does not apply: its raw
    /// bytes sealed under `sync-control:` and a label of its kind, never its
    /// content, under `skipped-control:`, subject to the same per-form/total/age
    /// archive caps as NewSync commands.
    fn skip_moments_command(
        &self,
        account: &str,
        batch: &str,
        index: usize,
        item: &SyncItem,
        skipped: Skipped,
    ) -> Result<()> {
        let receipt = format!("moments:{batch}:{index}");
        self.skip_moments_receipt(account, &receipt, Some(item.id), &item.payload, skipped)
    }

    /// Keep what can't be applied under `receipt`: a command (`command` its
    /// ID) or, with none, a whole staged reply.
    fn skip_moments_receipt(
        &self,
        account: &str,
        receipt: &str,
        command: Option<i32>,
        raw: &[u8],
        skipped: Skipped,
    ) -> Result<()> {
        let key = format!("sync-control:{receipt}");
        if self.store.runtime(account, &key)?.is_none() {
            let sealed = self.vault.seal(account, &key, raw)?;
            self.store.put_runtime(account, &key, &sealed)?;
        }
        let (classification, reason) = skipped.label();
        let label = serde_json::json!({
            "commandId": command,
            "classification": classification,
            "reason": reason,
        });
        self.count_sync(crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::Skipped,
            classification,
        });
        self.store.put_runtime(
            account,
            &format!("skipped-control:{receipt}"),
            &serde_json::to_vec(&label)?,
        )?;
        self.enqueue_unsafe_moments_push(account, receipt, command, raw, classification, reason)?;
        Ok(())
    }
}

/// The red-dot row for a reply's posts, with the post's position in
/// `objects`, post ID, and display name when present: the newest by creation
/// time among those another account wrote (the post XML's author), as the
/// official client picks it.
fn newest_friend_post(
    objects: &[SnsObject],
    own: &str,
) -> Option<(usize, u64, MomentSyncWrite, Option<String>)> {
    let mut newest: Option<(usize, &SnsObject, String)> = None;
    for (position, object) in objects.iter().enumerate() {
        if object.no_change != 0 {
            continue;
        }
        let author = wechat_profile::stage_moment(&moments_view::object_input(object), false)
            .ok()
            .map(|row| row.user_name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| object.username.clone());
        if author.is_empty() || author == own {
            continue;
        }
        if newest
            .as_ref()
            .is_none_or(|(_, best, _)| object.create_time > best.create_time)
        {
            newest = Some((position, object, author));
        }
    }
    newest.map(|(position, object, username)| {
        let top = MomentSyncWrite::TopItem {
            tid: object.id,
            username,
            create_time: object.create_time,
        };
        let author_name = (!object.nickname.is_empty()).then(|| object.nickname.clone());
        (position, object.id, top, author_name)
    })
}

/// The write a like, comment, mention or comment deletion makes: its notice
/// row, or the deletion of the comment's notices.
fn notice_write(group: &SnsActionGroup, own: &str) -> MomentSyncWrite {
    if group.current.action_kind() == Some(SnsActionKind::DeleteComment) {
        return MomentSyncWrite::RetractComment {
            feed_id: group.id,
            comment_id: group.current.comment_id,
            comment64_id: group.current.comment_id2,
        };
    }
    MomentSyncWrite::Notice(wechat_profile::stage_moment_notice(
        &action_input(group),
        own,
    ))
}

/// Copy a notice field for field into the profile's input.
fn action_input(group: &SnsActionGroup) -> MomentActionGroupInput {
    let a = &group.current;
    MomentActionGroupInput {
        id: group.id,
        client_id: group.client_id.clone(),
        current: MomentActionInput {
            from_username: a.from_username.clone(),
            to_username: a.to_username.clone(),
            from_nickname: a.from_nickname.clone(),
            to_nickname: a.to_nickname.clone(),
            kind: a.kind,
            create_time: a.create_time,
            content: a.content.clone(),
            comment_id: a.comment_id,
            comment_id2: a.comment_id2,
            comment_flag: a.comment_flag,
        },
        current_raw: group.current_raw.clone(),
        refer_from_username: group.refer.as_ref().map(|r| r.from_username.clone()),
        refer_raw: group.refer_raw.clone(),
    }
}

#[cfg(test)]
#[path = "moments_sync_catch_up_tests.rs"]
mod catch_up_tests;
#[cfg(test)]
#[path = "moments_sync_tests.rs"]
pub(crate) mod tests;
