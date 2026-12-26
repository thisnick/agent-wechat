//! Favorites sync: WeChat's Favorites and tags are stored in the official
//! `favorite/favorite.db` the way the official client stores them, and read
//! back from there for the API. Deleting favorites and changing tags is in
//! `favorites_writes.rs`, adding a chat message in `favorites_add.rs`, and
//! editing a note's text in `favorites_note_edit.rs`.
//!
//! One run does what the official client does after a change: read the storage
//! usage (CGI 438), page the tag stream and then the item stream (CGI 400),
//! storing each page with its cursor, then read the details of every item that
//! needs them in batches of 50 (CGI 402). It starts after the push connection
//! has caught up (scene `login`), after every Favorites notice (push command
//! 192, scene `notified`, whatever stream it names), and when the first page
//! of the Favorites list is read (scene `opened`, in the background). One run
//! per account at a time; a request made during a run starts one more run
//! after it, and so does a run that stopped at a page or batch cap after
//! making progress. Commands this build skips keep their raw bytes, sealed in
//! the sidecar. A failed usage read is reported and the run goes on. A failed
//! detail read leaves its items pending and is reported with its own code; it
//! is not retried within the run. After the server asks for a security check
//! on the phone, `opened` runs read no details until a `login` or `notified`
//! run reads them again, as the official client stops reading after it.
use super::*;
use anyhow::ensure;
use std::collections::BTreeSet;
use wechat_protocol::favorites::{
    FavoriteSkippedCommand, FavoriteSyncPage, FavoriteSyncScene, FavoriteSyncSelector,
    BATCH_GET_LIMIT, BATCH_GET_SECURITY_CHECK,
};

#[path = "favorites_runs.rs"]
mod runs;
pub(crate) use runs::FavoritesMemory;
#[path = "favorites_view.rs"]
mod view;
pub use view::*;
#[path = "favorites_search.rs"]
mod search;
#[path = "favorites_writes.rs"]
mod writes;
pub use writes::*;

#[path = "favorites_add.rs"]
mod add;
pub use add::*;

#[path = "favorites_note_media.rs"]
mod note_media;
pub use note_media::{FavoriteNoteBlock, FavoriteNoteInput};

#[path = "favorites_note_edit.rs"]
mod note_edit;
pub use note_edit::*;

/// Most pages read from one stream in one run.
const MAX_PAGES: usize = 64;
/// Most detail reads in one pass over the pending items.
const MAX_DETAIL_BATCHES: usize = 40;
/// Most pending items read from the profile at once when choosing the next
/// detail read.
const MAX_PENDING_SCAN: usize = 1_000;
/// Durable intent of every profile write a run makes.
const INTENT: &str = "favorites-sync";
/// Runtime key prefix of a skipped command's sealed raw bytes.
const SKIPPED_PREFIX: &str = "favorite-skipped:";

/// What one run did, reported in its `favorites.sync` event.
#[derive(Default, Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoritesReport {
    /// Tags saved.
    #[ts(type = "number")]
    tags_saved: usize,
    /// Tags deleted.
    #[ts(type = "number")]
    tags_deleted: usize,
    /// Favorites added.
    #[ts(type = "number")]
    items_added: usize,
    /// Favorites changed.
    #[ts(type = "number")]
    items_updated: usize,
    /// Favorites deleted.
    #[ts(type = "number")]
    items_deleted: usize,
    /// Sync commands this build does not apply; their bytes are kept.
    #[ts(type = "number")]
    skipped_commands: usize,
    /// Sync pages saved.
    #[ts(type = "number")]
    pages_stored: usize,
    /// Favorites whose full details were saved.
    #[ts(type = "number")]
    details_applied: usize,
    /// Favorites still waiting for their details.
    #[ts(type = "number")]
    details_pending: usize,
    /// True when the run stopped at its page limit; another run continues.
    page_limit_reached: bool,
    /// True when the run stopped at its detail limit; another run continues.
    detail_limit_reached: bool,
    /// How the Favorites search index was rebuilt, when it was. Null otherwise.
    search_reindex: Option<&'static str>,
    /// Error code from reading the Favorites storage usage, when that failed. Null otherwise.
    usage_error: Option<&'static str>,
    /// Error code from fetching details, when that failed. Null otherwise.
    details_error: Option<&'static str>,
    /// Favorite IDs whose details were saved in this pass, for background
    /// note-body prefetch after sync. Not part of the wire report.
    #[serde(skip)]
    #[ts(skip)]
    #[schemars(skip)]
    pub(super) detail_applied_ids: Vec<u32>,
}

impl FavoritesReport {
    /// True when the run stopped at a cap after making progress, so one more
    /// run should continue where it stopped.
    fn wants_another_run(&self) -> bool {
        (self.page_limit_reached || self.detail_limit_reached)
            && (self.pages_stored > 0 || self.details_applied > 0)
    }
}

/// One page's changes, counted.
#[derive(Default)]
struct PageCounts {
    tags_saved: usize,
    tags_deleted: usize,
    items_added: usize,
    items_updated: usize,
    items_deleted: usize,
    skipped: usize,
}

/// Where one pass of detail reads is: the items already asked for, the row
/// the pending scan continues after, and the only items to read, if limited.
#[derive(Default)]
struct DetailCursor {
    tried: BTreeSet<u32>,
    after: i64,
    only: Option<BTreeSet<u32>>,
}

impl DetailCursor {
    /// Add the items of `rows` not asked for yet to `ids`, up to one batch,
    /// moving past each row looked at. One item can have two rows; it is
    /// asked for once. Returns true when the batch is full.
    fn take(&mut self, rows: Vec<wechat_profile::FavoritePending>, ids: &mut Vec<u32>) -> bool {
        for row in rows {
            self.after = row.local_id;
            let wanted = self.only.as_ref().is_none_or(|only| only.contains(&row.id));
            if wanted && self.tried.insert(row.id) {
                ids.push(row.id);
                if ids.len() == BATCH_GET_LIMIT {
                    return true;
                }
            }
        }
        false
    }
}

/// What one pass of detail reads did.
#[derive(Default)]
struct DetailPass {
    /// Stored content was replaced with different content.
    replaced: bool,
    /// Items stored with a tag that is not stored yet; they stay pending.
    unknown_tags: BTreeSet<u32>,
    /// Favorite IDs whose details were saved in this pass (bounded for post-402
    /// note-body prefetch).
    applied_ids: Vec<u32>,
    /// A read failed and the pass stopped.
    failed: bool,
}

enum DetailStep {
    /// Nothing is left to read in this pass.
    Done,
    /// One batch was read and stored.
    Batch {
        applied: usize,
        applied_ids: Vec<u32>,
        replaced: bool,
        unknown_tags: Vec<u32>,
    },
    /// The read failed; its items stay pending.
    Failed(anyhow::Error),
}

/// The list filters of [`Core::favorites`].
#[derive(Clone, Debug, Default)]
pub struct FavoriteFilter {
    /// Only favorites of this type. [`FavoriteType::Other`] is refused.
    pub favorite_type: Option<FavoriteType>,
    /// Only favorites with this tag ID.
    pub tag: Option<u32>,
    /// Only starred favorites (`Some(true)`) or unstarred favorites (`Some(false)`).
    /// Items whose star state is unknown (`None`) are excluded when set.
    pub starred: Option<bool>,
    /// Strictly local text search over saved favorites (never starts WeChat sync).
    pub search: Option<String>,
    /// Page size, 1 to 200; 50 when unset.
    pub limit: Option<usize>,
    /// `nextCursor` of the previous page of the same filters.
    pub cursor: Option<String>,
}

fn profile_key(selector: FavoriteSyncSelector) -> Result<wechat_profile::FavoriteSyncKey> {
    Ok(match selector {
        FavoriteSyncSelector::Items => wechat_profile::FavoriteSyncKey::Items,
        FavoriteSyncSelector::Tags => wechat_profile::FavoriteSyncKey::Tags,
        _ => bail!("Favorites stream not supported"),
    })
}

/// One step's credentials and session fence, held with the account lock.
/// Network work goes through [`FavoritesCall::fetch`].
struct FavoritesCall {
    permit: crate::account_network::AccountNetworkPermit,
    state: AccountState,
    /// The sealed credentials last read or saved, for the next save.
    expected: Vec<u8>,
    fence: SessionFence,
}

impl FavoritesCall {
    /// Run `request` with the account lock released, then take the lock
    /// again and validate the session fence before returning, as
    /// [`crate::account_network::AccountNetworkPermit::transfer`] requires.
    /// A logout or a new login during the request fails the outer result,
    /// so the step stops before it writes anything. Credentials returned by
    /// a successful request are saved. The inner result is the request's.
    #[track_caller]
    fn fetch<R>(
        &mut self,
        core: &Core,
        account: &str,
        request: impl FnOnce(&mut AccountState) -> Result<R>,
    ) -> Result<Result<R>> {
        let state = &mut self.state;
        let result = self.permit.transfer(core, account, || Ok(request(state)))?;
        if result.is_err() {
            core.push_state(account, &self.fence)?;
            return Ok(result);
        }
        core.save_push_state(account, &self.state, &self.expected, &self.fence)?;
        self.expected = core
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        Ok(result)
    }
}

/// The code an upstream failure is reported with: its own, or `fallback`.
fn failure_code(error: &anyhow::Error, fallback: wechat_error::ErrorCode) -> &'static str {
    wechat_error::ErrorCode::of(error)
        .unwrap_or(fallback)
        .as_str()
}

impl Core {
    /// Run one blocking step with the account lock and the push session's
    /// credentials, after validating the session fence. `action` does its
    /// network work through [`FavoritesCall::fetch`], which validates the
    /// fence again before the step writes what it read.
    async fn favorites_step<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        action: impl FnOnce(&Core, &str, &mut FavoritesCall) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let owned = account.to_owned();
        let active = fence.clone();
        blocking(move || {
            let mut call = FavoritesCall {
                permit: crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                },
                state: core.push_state(&owned, &active)?,
                expected: core
                    .store
                    .runtime(&owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?,
                fence: active,
            };
            let value = action(&core, &owned, &mut call)?;
            core.save_push_state(&owned, &call.state, &call.expected, &call.fence)?;
            Ok(value)
        })
        .await
    }

    pub(crate) async fn sync_favorites(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        scene: FavoriteSyncScene,
    ) -> Result<FavoritesReport> {
        let mut report = FavoritesReport::default();
        self.read_favorites_usage(account, &fence, &mut report)
            .await?;
        // The official client syncs tags, then items, after every trigger.
        for selector in [FavoriteSyncSelector::Tags, FavoriteSyncSelector::Items] {
            self.sync_favorite_stream(account, &fence, selector, scene, &mut report)
                .await?;
        }
        let mut replaced = false;
        let mut applied_ids = Vec::new();
        if scene == FavoriteSyncScene::Opened && self.favorites_security_check(account) {
            report.details_error = Some(codes::FAVORITES_SECURITY_CHECK_REQUIRED.as_str());
        } else {
            let first = self
                .read_favorite_details(account, &fence, DetailCursor::default(), &mut report)
                .await?;
            replaced = first.replaced;
            applied_ids.extend(first.applied_ids);
            if !first.unknown_tags.is_empty() {
                // The official client syncs tags again when an item names a
                // tag it does not have; those items are then read once more.
                self.sync_favorite_stream(
                    account,
                    &fence,
                    FavoriteSyncSelector::Tags,
                    scene,
                    &mut report,
                )
                .await?;
                if !first.failed {
                    let only = DetailCursor {
                        only: Some(first.unknown_tags),
                        ..DetailCursor::default()
                    };
                    let second = self
                        .read_favorite_details(account, &fence, only, &mut report)
                        .await?;
                    replaced |= second.replaced;
                    applied_ids.extend(second.applied_ids);
                }
            }
        }
        let (reindex, pending) = self
            .favorites_step(account, &fence, move |core, account, _| {
                let reindex = if replaced {
                    Some(core.reindex_favorite_search(account)?)
                } else {
                    None
                };
                let pending = core
                    .profile_reader(account)?
                    .favorite_pending_ids(0, MAX_PENDING_SCAN)?
                    .len();
                core.finish_favorite_conflict_sync(account)?;
                Ok((reindex, pending))
            })
            .await?;
        report.detail_applied_ids = applied_ids;
        report.search_reindex = reindex;
        report.details_pending = pending;
        Ok(report)
    }

    /// Make sure `favorite.db` exists and read the storage usage. A failed
    /// usage read is reported and does not stop the run.
    async fn read_favorites_usage(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        report: &mut FavoritesReport,
    ) -> Result<()> {
        report.usage_error = self
            .favorites_step(account, fence, |core, account, call| {
                core.ensure_profile_database(
                    account,
                    INTENT,
                    wechat_profile::FAVORITE_DATABASE,
                    wechat_profile::apply_initialize_favorites,
                )?;
                match call.fetch(core, account, |state| {
                    core.account_upstream(account)?.favorites_info(state)
                })? {
                    Ok(info) => {
                        core.update_favorites_memory(account, |entry| {
                            entry.usage = Some(FavoriteUsage {
                                used_bytes: info.used_bytes,
                                total_bytes: info.total_bytes,
                            });
                        });
                        Ok(None)
                    }
                    Err(error) if authentication_required(&error) => Err(error),
                    Err(error) => Ok(Some(failure_code(&error, codes::FAVORITES_USAGE_FAILED))),
                }
            })
            .await?;
        Ok(())
    }

    /// Page one stream until it ends or [`MAX_PAGES`] is reached.
    async fn sync_favorite_stream(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        selector: FavoriteSyncSelector,
        scene: FavoriteSyncScene,
        report: &mut FavoritesReport,
    ) -> Result<()> {
        for _ in 0..MAX_PAGES {
            let (more, counts) = self
                .favorites_step(account, fence, move |core, account, call| {
                    core.read_favorite_page(account, call, selector, scene)
                })
                .await?;
            if let Some(counts) = counts {
                report.pages_stored += 1;
                report.tags_saved += counts.tags_saved;
                report.tags_deleted += counts.tags_deleted;
                report.items_added += counts.items_added;
                report.items_updated += counts.items_updated;
                report.items_deleted += counts.items_deleted;
                report.skipped_commands += counts.skipped;
            }
            if !more {
                return Ok(());
            }
        }
        report.page_limit_reached = true;
        Ok(())
    }

    /// Read the next page of one stream from its stored cursor and store it
    /// with its cursor, within a step. Returns whether the stream continues
    /// and, when the page was stored, what it changed.
    fn read_favorite_page(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        selector: FavoriteSyncSelector,
        scene: FavoriteSyncScene,
    ) -> Result<(bool, Option<PageCounts>)> {
        let key = self
            .profile_reader(account)?
            .favorite_sync_key(profile_key(selector)?)?
            .unwrap_or_default();
        let page = call.fetch(self, account, |state| {
            self.account_upstream(account)?
                .favorites_sync_page(state, selector, &key, scene)
        })??;
        self.retain_favorite_skips(account, selector, &page.skipped)?;
        let counts = if page.stores_key() {
            Some(self.apply_favorite_page(account, selector, &page)?)
        } else {
            None
        };
        ensure!(
            !page.continues() || page.next_key != key,
            codes::FAVORITES_SYNC_CURSOR_DID_NOT_PROGRESS
        );
        Ok((page.continues(), counts))
    }

    /// Store one page and its cursor in `favorite.db`.
    fn apply_favorite_page(
        &self,
        account: &str,
        selector: FavoriteSyncSelector,
        page: &FavoriteSyncPage,
    ) -> Result<PageCounts> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        let mut counts = PageCounts {
            skipped: page.skipped.len(),
            ..PageCounts::default()
        };
        match profile_key(selector)? {
            wechat_profile::FavoriteSyncKey::Tags => {
                let changes: Vec<_> = page
                    .tags
                    .iter()
                    .map(|tag| wechat_profile::FavoriteTagChange {
                        id: tag.id,
                        name: tag.name.clone(),
                        deleted: tag.deleted,
                        seq: tag.seq,
                    })
                    .collect();
                let applied = wechat_profile::apply_favorite_tag_page(
                    &location,
                    &keys,
                    &changes,
                    &page.next_key,
                    &options,
                )?;
                counts.tags_saved = applied.saved.len();
                counts.tags_deleted = applied.deleted.len();
            }
            wechat_profile::FavoriteSyncKey::Items => {
                let changes: Vec<_> = page
                    .items
                    .iter()
                    .map(|item| wechat_profile::FavoriteItemChange {
                        id: item.id,
                        item_type: item.kind,
                        flag: item.flag,
                        update_time: item.update_time,
                        update_seq: item.update_seq,
                    })
                    .collect();
                let applied = wechat_profile::apply_favorite_item_page(
                    &location,
                    &keys,
                    &changes,
                    &page.next_key,
                    &options,
                )?;
                counts.items_added = applied.added.len();
                counts.items_updated = applied.updated.len();
                counts.items_deleted = applied.deleted.len();
            }
        }
        Ok(counts)
    }

    /// Keep the raw bytes of commands this build skipped, sealed, once each.
    fn retain_favorite_skips(
        &self,
        account: &str,
        selector: FavoriteSyncSelector,
        skipped: &[FavoriteSkippedCommand],
    ) -> Result<()> {
        for command in skipped {
            let record = zeroize::Zeroizing::new(serde_json::to_vec(&(selector, command))?);
            let hash = format!("{:x}", Sha256::digest(record.as_slice()));
            let key = format!("{SKIPPED_PREFIX}{hash}");
            if self.store.runtime(account, &key)?.is_none() {
                self.store
                    .put_runtime(account, &key, &self.vault.seal(account, &key, &record)?)?;
            }
            self.enqueue_unsafe_favorite_push(account, &hash, selector, command)?;
        }
        Ok(())
    }

    /// One pass of detail reads over the pending items from `cursor`, 50 at a
    /// time, each item at most once, stopping at the first failed read or
    /// after [`MAX_DETAIL_BATCHES`].
    async fn read_favorite_details(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        mut cursor: DetailCursor,
        report: &mut FavoritesReport,
    ) -> Result<DetailPass> {
        let mut pass = DetailPass::default();
        for _ in 0..MAX_DETAIL_BATCHES {
            let (returned, step) = self
                .favorites_step(account, fence, move |core, account, call| {
                    let step = core.read_favorite_batch(account, call, &mut cursor)?;
                    Ok((cursor, step))
                })
                .await?;
            cursor = returned;
            match step {
                DetailStep::Done => return Ok(pass),
                DetailStep::Batch {
                    applied,
                    applied_ids,
                    replaced,
                    unknown_tags,
                } => {
                    report.details_applied += applied;
                    pass.replaced |= replaced;
                    pass.unknown_tags.extend(unknown_tags);
                    for id in applied_ids {
                        if pass.applied_ids.len()
                            >= crate::media::favorites::MAX_NOTE_BODY_PREFETCH_PER_SYNC * 4
                        {
                            break;
                        }
                        if !pass.applied_ids.contains(&id) {
                            pass.applied_ids.push(id);
                        }
                    }
                }
                DetailStep::Failed(error) => {
                    report.details_error =
                        Some(failure_code(&error, codes::FAVORITE_DETAILS_FAILED));
                    pass.failed = true;
                    return Ok(pass);
                }
            }
        }
        report.detail_limit_reached = true;
        Ok(pass)
    }

    /// Up to one batch of pending item IDs not yet asked for in this pass,
    /// moving `cursor` past every row looked at.
    fn next_favorite_ids(&self, account: &str, cursor: &mut DetailCursor) -> Result<Vec<u32>> {
        let reader = self.profile_reader(account)?;
        let mut ids = Vec::new();
        loop {
            let rows = reader.favorite_pending_ids(cursor.after, MAX_PENDING_SCAN)?;
            if rows.is_empty() || cursor.take(rows, &mut ids) {
                return Ok(ids);
            }
        }
    }

    fn read_favorite_batch(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        cursor: &mut DetailCursor,
    ) -> Result<DetailStep> {
        let ids = self.next_favorite_ids(account, cursor)?;
        if ids.is_empty() {
            return Ok(DetailStep::Done);
        }
        let batch = match call.fetch(self, account, |state| {
            self.account_upstream(account)?
                .favorites_batch_get(state, &ids)
        })? {
            Ok(batch) => {
                self.update_favorites_memory(account, |entry| entry.security_check = false);
                batch
            }
            Err(error) if authentication_required(&error) => return Err(error),
            Err(error) => {
                // The official client sends a client check with this read that
                // this build does not; when the server asks for a security
                // check on the phone instead, reading stops for this run.
                let security_check =
                    wechat_protocol::ServiceRejected::find(&error).is_some_and(|rejected| {
                        rejected.service == wechat_protocol::Service::Favorites
                            && rejected.code == BATCH_GET_SECURITY_CHECK
                    });
                let code = if security_check {
                    self.update_favorites_memory(account, |entry| entry.security_check = true);
                    codes::FAVORITES_SECURITY_CHECK_REQUIRED
                } else {
                    codes::FAVORITE_DETAILS_FAILED
                };
                return Ok(DetailStep::Failed(error.context(code)));
            }
        };
        // A deleted item is left for the item stream to remove.
        let details: Vec<_> = batch
            .objects
            .iter()
            .filter(|object| object.status == 0 && !object.xml.is_empty() && !object.deleted())
            .map(|object| wechat_profile::FavoriteDetail {
                id: object.id,
                flag: object.flag,
                update_time: object.update_time,
                update_seq: object.update_seq,
                edit_count: object.edit_count,
                xml: object.xml.clone(),
            })
            .collect();
        if details.is_empty() {
            return Ok(DetailStep::Batch {
                applied: 0,
                applied_ids: vec![],
                replaced: false,
                unknown_tags: vec![],
            });
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let applied = wechat_profile::apply_favorite_details(
            &location,
            &keys,
            &details,
            &self.write_options(account, INTENT)?,
        )?;
        Ok(DetailStep::Batch {
            applied: applied.applied.len(),
            applied_ids: applied.applied,
            replaced: !applied.replaced.is_empty(),
            unknown_tags: applied.unknown_tags.iter().map(|tag| tag.item).collect(),
        })
    }

    /// Make the official client rebuild its Favorites search index, after
    /// content it had indexed was replaced.
    fn reindex_favorite_search(&self, account: &str) -> Result<&'static str> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        Ok(
            match wechat_profile::apply_favorite_search_reindex(&location, &keys, &options)? {
                wechat_profile::FavoriteSearchReindex::Reset => "reset",
                wechat_profile::FavoriteSearchReindex::NoIndex => "no_index",
                wechat_profile::FavoriteSearchReindex::NoRange => "no_range",
            },
        )
    }

    /// One page of stored favorites, newest change first, including items
    /// whose details are still pending. Reading the first page (no cursor)
    /// also starts reading changes from WeChat in the background, as opening
    /// the Favorites view does; a refused query starts nothing.
    ///
    /// Like every profile read a request makes, it runs in a read view
    /// ([`Core::read`]): on a profile this daemon owns, it reads a pinned
    /// SQLite snapshot that the daemon's own writes don't disturb, instead of
    /// copying the whole profile.
    pub async fn favorites(
        self: &Arc<Self>,
        account: &str,
        filter: &FavoriteFilter,
    ) -> Result<FavoriteList> {
        if filter.search.is_some() {
            // Strictly local-only search: never starts WeChat Favorites sync.
            return self.search_favorites(account, filter).await;
        }
        let (owned, query) = (account.to_owned(), filter.clone());
        let list = self
            .read(account, move |view| view.stored_favorites(&owned, &query))
            .await?;
        if filter.cursor.is_none() {
            self.start_favorites_sync(account, FavoriteSyncScene::Opened);
        }
        Ok(list)
    }

    fn stored_favorites(&self, account: &str, filter: &FavoriteFilter) -> Result<FavoriteList> {
        let item_type = match filter.favorite_type {
            Some(kind) => Some(kind.code().context(codes::INVALID_FAVORITE_TYPE)?),
            None => None,
        };
        let starred_query = match filter.starred {
            Some(want_starred) => Some(favorites_filter::parse_starred_query(
                item_type,
                filter.tag,
                want_starred,
                filter.limit,
                filter.cursor.as_deref(),
            )?),
            None => None,
        };
        let reader = self.profile_reader_owned(account)?;
        let tags = tag_names(&reader)?;
        let (items, next_cursor) = if let Some(query) = starred_query {
            favorites_filter::stored_favorites_by_star(&reader, query, &tags)?
        } else {
            let page = reader.favorite_items(&wechat_profile::FavoriteQuery {
                item_type,
                tag: filter.tag,
                include_without_details: true,
                limit: filter.limit,
                cursor: filter.cursor.clone(),
            })?;
            (
                page.items
                    .iter()
                    .map(|item| view::favorite(item, &tags).summary)
                    .collect(),
                page.next_cursor,
            )
        };
        Ok(FavoriteList {
            items,
            next_cursor,
            usage: self.favorites_usage(account),
            scan_complete: None,
            pending_details_count: None,
            synced: None,
        })
    }

    /// One stored favorite with the fields of its type, read in a read view
    /// like [`Core::favorites`].
    pub async fn favorite(self: &Arc<Self>, account: &str, id: u32) -> Result<Favorite> {
        let owned = account.to_owned();
        self.read(account, move |view| view.stored_favorite(&owned, id))
            .await
    }

    fn stored_favorite(&self, account: &str, id: u32) -> Result<Favorite> {
        let reader = self.profile_reader_owned(account)?;
        let item = reader
            .favorite_item(id)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        Ok(view::favorite(&item, &tag_names(&reader)?))
    }

    /// Every stored Favorites tag with its item count, read in a read view
    /// like [`Core::favorites`].
    pub async fn favorite_tags(self: &Arc<Self>, account: &str) -> Result<FavoriteTags> {
        let owned = account.to_owned();
        self.read(account, move |view| {
            let tags = view.profile_reader_owned(&owned)?.favorite_tags()?;
            Ok(FavoriteTags {
                tags: tags
                    .into_iter()
                    .map(|tag| FavoriteTag {
                        id: tag.id,
                        name: tag.name,
                        item_count: tag.item_count,
                    })
                    .collect(),
            })
        })
        .await
    }
}

fn tag_names(reader: &wechat_profile::ProfileReader) -> Result<BTreeMap<u32, String>> {
    Ok(reader
        .favorite_tags()?
        .into_iter()
        .map(|tag| (tag.id, tag.name))
        .collect())
}

#[path = "favorites_filter.rs"]
mod favorites_filter;

#[cfg(test)]
#[path = "favorites_tests.rs"]
mod tests;
