//! Favorites sync, read-only: WeChat's Favorites and tags are stored in the
//! official `favorite/favorite.db` the way the official client stores them, and
//! read back from there for the API.
//!
//! One run does what the official client does after a change: read the storage
//! usage (CGI 438), page the tag stream and then the item stream (CGI 400),
//! storing each page with its cursor, then read the details of every item that
//! needs them in batches of 50 (CGI 402). It starts after the push connection
//! has caught up (scene `login`), when WeChat announces a Favorites change with
//! push command 192 (scene `notified`, tag stream only when the push names it),
//! and when the Favorites list is read (scene `opened`, in the background). One
//! run per account at a time; a request made during a run starts one more run
//! after it. Commands this build skips keep their raw bytes, sealed in the
//! sidecar. A failed detail read leaves its items pending and is reported with
//! its own code; it is not retried within the run.
use super::*;
use anyhow::ensure;
use std::collections::BTreeSet;
use wechat_protocol::favorites::{
    FavoriteSkippedCommand, FavoriteSyncPage, FavoriteSyncScene, FavoriteSyncSelector,
    BATCH_GET_LIMIT, BATCH_GET_SECURITY_CHECK,
};

#[path = "favorites_view.rs"]
mod view;
pub use view::*;

/// Most pages read from one stream in one run.
const MAX_PAGES: usize = 64;
/// Most detail reads in one run.
const MAX_DETAIL_BATCHES: usize = 40;
/// Most pending items looked at when choosing the next detail read.
const MAX_PENDING_SCAN: usize = 1_000;
/// Durable intent of every profile write a run makes.
const INTENT: &str = "favorites-sync";
/// Runtime key prefix of a skipped command's sealed raw bytes.
const SKIPPED_PREFIX: &str = "favorite-skipped:";

/// What Favorites sync keeps in memory per account: whether a run is going,
/// the run asked for meanwhile, and the latest usage (not persisted).
#[derive(Default)]
pub(crate) struct FavoritesMemory {
    accounts: BTreeMap<String, AccountFavorites>,
}

#[derive(Default)]
struct AccountFavorites {
    running: bool,
    queued: Option<FavoritesRun>,
    usage: Option<FavoriteUsage>,
}

/// One requested run: why it runs, and whether it reads the tag stream before
/// the item stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FavoritesRun {
    pub(crate) scene: FavoriteSyncScene,
    pub(crate) tags: bool,
}

impl FavoritesRun {
    fn merge(self, later: Self) -> Self {
        Self {
            scene: later.scene,
            tags: self.tags || later.tags,
        }
    }
}

/// What one run did, reported in its `favorites.sync` event.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FavoritesReport {
    tags_saved: usize,
    tags_deleted: usize,
    items_added: usize,
    items_updated: usize,
    items_deleted: usize,
    skipped_commands: usize,
    details_applied: usize,
    details_pending: usize,
    page_limit_reached: bool,
    search_reindex: Option<&'static str>,
    details_error: Option<&'static str>,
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

enum DetailStep {
    /// Nothing is left to read in this run.
    Done,
    /// One batch was read and stored.
    Batch {
        applied: usize,
        replaced: bool,
        unknown_tags: bool,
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

impl Core {
    /// Start a Favorites sync of `account` in the background, unless the
    /// account is not connected or the upstream is the simulator. A request
    /// made while a run is going is merged into one more run after it.
    pub(crate) fn start_favorites_sync(self: &Arc<Self>, account: &str, run: FavoritesRun) {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator
            || !self.push_connected(account)
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let Ok(mut memory) = self.favorite_runs.lock() else {
                return;
            };
            let entry = memory.accounts.entry(account.to_owned()).or_default();
            if entry.running {
                entry.queued = Some(entry.queued.map_or(run, |queued| queued.merge(run)));
                return;
            }
            entry.running = true;
        }
        let core = self.clone();
        let account = account.to_owned();
        runtime.spawn(async move {
            let mut next = Some(run);
            while let Some(run) = next {
                let result = core
                    .session_request(&account, "favorites", |fence| {
                        core.sync_favorites(&account, fence, run)
                    })
                    .await;
                core.report_favorites(&account, run, result);
                next = core.next_favorites_run(&account);
            }
        });
    }

    /// Read the Favorites list again from WeChat in the background, as opening
    /// the Favorites view does.
    pub fn refresh_favorites(self: &Arc<Self>, account: &str) {
        self.start_favorites_sync(
            account,
            FavoritesRun {
                scene: FavoriteSyncScene::Opened,
                tags: true,
            },
        );
    }

    fn next_favorites_run(&self, account: &str) -> Option<FavoritesRun> {
        let mut memory = self.favorite_runs.lock().ok()?;
        let entry = memory.accounts.get_mut(account)?;
        let next = entry.queued.take();
        entry.running = next.is_some();
        next
    }

    /// Forget the usage remembered for `account`.
    pub(crate) fn forget_favorites(&self, account: &str) {
        if let Ok(mut memory) = self.favorite_runs.lock() {
            if let Some(entry) = memory.accounts.get_mut(account) {
                entry.usage = None;
            }
        }
    }

    fn favorites_usage(&self, account: &str) -> Option<FavoriteUsage> {
        self.favorite_runs
            .lock()
            .ok()?
            .accounts
            .get(account)
            .and_then(|entry| entry.usage)
    }

    fn report_favorites(&self, account: &str, run: FavoritesRun, result: Result<FavoritesReport>) {
        let data = match result {
            Ok(report) => json!({"state":"complete","scene":run.scene,"report":report}),
            Err(error) => json!({
                "state": "failed",
                "scene": run.scene,
                "errorCode": wechat_error::ErrorCode::of(&error).map(wechat_error::ErrorCode::as_str),
            }),
        };
        let _ = self.store.append_event(account, "favorites.sync", &data);
    }

    /// Run one blocking step with the account lock and the push session's
    /// credentials; `action` releases the lock around network work through
    /// its permit.
    async fn favorites_step<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        action: impl FnOnce(
                &Core,
                &str,
                &mut crate::account_network::AccountNetworkPermit,
                &mut AccountState,
            ) -> Result<T>
            + Send
            + 'static,
    ) -> Result<T> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let owned = account.to_owned();
        let active = fence.clone();
        blocking(move || {
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let mut state = core.push_state(&owned, &active)?;
            let expected = core
                .store
                .runtime(&owned, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let value = action(&core, &owned, &mut permit, &mut state)?;
            core.save_push_state(&owned, &state, &expected, &active)?;
            Ok(value)
        })
        .await
    }

    pub(crate) async fn sync_favorites(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        run: FavoritesRun,
    ) -> Result<FavoritesReport> {
        let mut report = FavoritesReport::default();
        let info = self
            .favorites_step(account, &fence, |core, account, permit, state| {
                core.ensure_profile_database(
                    account,
                    INTENT,
                    wechat_profile::FAVORITE_DATABASE,
                    wechat_profile::apply_initialize_favorites,
                )?;
                permit.transfer(core, account, || {
                    core.account_upstream(account)?.favorites_info(state)
                })
            })
            .await?;
        if let Ok(mut memory) = self.favorite_runs.lock() {
            memory.accounts.entry(account.to_owned()).or_default().usage = Some(FavoriteUsage {
                used_bytes: info.used_bytes,
                total_bytes: info.total_bytes,
            });
        }
        if run.tags {
            self.sync_favorite_stream(
                account,
                &fence,
                FavoriteSyncSelector::Tags,
                run.scene,
                &mut report,
            )
            .await?;
        }
        self.sync_favorite_stream(
            account,
            &fence,
            FavoriteSyncSelector::Items,
            run.scene,
            &mut report,
        )
        .await?;
        let (replaced, unknown_tags) = self
            .read_favorite_details(account, &fence, &mut report)
            .await?;
        if unknown_tags {
            // The official client syncs tags again when an item names a tag it
            // does not have.
            self.sync_favorite_stream(
                account,
                &fence,
                FavoriteSyncSelector::Tags,
                run.scene,
                &mut report,
            )
            .await?;
        }
        let (reindex, pending) = self
            .favorites_step(account, &fence, move |core, account, _, _| {
                let reindex = if replaced {
                    Some(core.reindex_favorite_search(account)?)
                } else {
                    None
                };
                let pending = core
                    .profile_reader(account)?
                    .favorite_pending_ids(MAX_PENDING_SCAN)?
                    .len();
                Ok((reindex, pending))
            })
            .await?;
        report.search_reindex = reindex;
        report.details_pending = pending;
        Ok(report)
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
                .favorites_step(account, fence, move |core, account, permit, state| {
                    let key = core
                        .profile_reader(account)?
                        .favorite_sync_key(profile_key(selector)?)?
                        .unwrap_or_default();
                    let page = permit.transfer(core, account, || {
                        core.account_upstream(account)?
                            .favorites_sync_page(state, selector, &key, scene)
                    })?;
                    core.retain_favorite_skips(account, selector, &page.skipped)?;
                    let counts = if page.stores_key() {
                        core.apply_favorite_page(account, selector, &page)?
                    } else {
                        PageCounts::default()
                    };
                    ensure!(
                        !page.continues() || page.next_key != key,
                        codes::FAVORITES_SYNC_CURSOR_DID_NOT_PROGRESS
                    );
                    Ok((page.continues(), counts))
                })
                .await?;
            report.tags_saved += counts.tags_saved;
            report.tags_deleted += counts.tags_deleted;
            report.items_added += counts.items_added;
            report.items_updated += counts.items_updated;
            report.items_deleted += counts.items_deleted;
            report.skipped_commands += counts.skipped;
            if !more {
                return Ok(());
            }
        }
        report.page_limit_reached = true;
        Ok(())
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
            let key = format!("{SKIPPED_PREFIX}{:x}", Sha256::digest(record.as_slice()));
            if self.store.runtime(account, &key)?.is_none() {
                self.store
                    .put_runtime(account, &key, &self.vault.seal(account, &key, &record)?)?;
            }
        }
        Ok(())
    }

    /// Read details for pending items, 50 at a time, each item at most once
    /// per run. Returns whether stored details were replaced and whether an
    /// item named a tag that is not stored.
    async fn read_favorite_details(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        report: &mut FavoritesReport,
    ) -> Result<(bool, bool)> {
        let (mut replaced, mut unknown_tags) = (false, false);
        let attempted = Arc::new(Mutex::new(BTreeSet::new()));
        for _ in 0..MAX_DETAIL_BATCHES {
            let tried = attempted.clone();
            let step = self
                .favorites_step(account, fence, move |core, account, permit, state| {
                    core.read_favorite_batch(account, permit, state, &tried)
                })
                .await?;
            match step {
                DetailStep::Done => break,
                DetailStep::Batch {
                    applied,
                    replaced: changed,
                    unknown_tags: unknown,
                } => {
                    report.details_applied += applied;
                    replaced |= changed;
                    unknown_tags |= unknown;
                }
                DetailStep::Failed(error) => {
                    report.details_error = Some(
                        wechat_error::ErrorCode::of(&error)
                            .unwrap_or(codes::FAVORITE_DETAILS_FAILED)
                            .as_str(),
                    );
                    break;
                }
            }
        }
        Ok((replaced, unknown_tags))
    }

    fn read_favorite_batch(
        &self,
        account: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
        state: &mut AccountState,
        attempted: &Mutex<BTreeSet<u32>>,
    ) -> Result<DetailStep> {
        let mut tried = attempted
            .lock()
            .map_err(|_| anyhow::anyhow!("Favorites detail state unavailable"))?;
        let ids: Vec<u32> = self
            .profile_reader(account)?
            .favorite_pending_ids(MAX_PENDING_SCAN)?
            .into_iter()
            .filter(|id| !tried.contains(id))
            .take(BATCH_GET_LIMIT)
            .collect();
        if ids.is_empty() {
            return Ok(DetailStep::Done);
        }
        tried.extend(ids.iter().copied());
        drop(tried);
        let batch = match permit.transfer(self, account, || {
            self.account_upstream(account)?
                .favorites_batch_get(state, &ids)
        }) {
            Ok(batch) => batch,
            Err(error) if authentication_required(&error) => return Err(error),
            Err(error) => {
                // The official client sends a client check with this read that
                // this build does not; when the server asks for a security
                // check on the phone instead, reading stops for this run.
                let code =
                    if wechat_protocol::ServiceRejected::find(&error).is_some_and(|rejected| {
                        rejected.service == wechat_protocol::Service::Favorites
                            && rejected.code == BATCH_GET_SECURITY_CHECK
                    }) {
                        codes::FAVORITES_SECURITY_CHECK_REQUIRED
                    } else {
                        codes::FAVORITE_DETAILS_FAILED
                    };
                return Ok(DetailStep::Failed(error.context(code)));
            }
        };
        let details: Vec<_> = batch
            .objects
            .iter()
            .filter(|object| object.status == 0 && !object.xml.is_empty())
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
                replaced: false,
                unknown_tags: false,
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
            replaced: !applied.replaced.is_empty(),
            unknown_tags: !applied.unknown_tags.is_empty(),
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
    /// whose details are still pending.
    pub fn favorites(&self, account: &str, filter: &FavoriteFilter) -> Result<FavoriteList> {
        let item_type = match filter.favorite_type {
            Some(kind) => Some(kind.code().context(codes::INVALID_FAVORITE_TYPE)?),
            None => None,
        };
        let reader = self.profile_reader(account)?;
        let page = reader.favorite_items(&wechat_profile::FavoriteQuery {
            item_type,
            tag: filter.tag,
            include_without_details: true,
            limit: filter.limit,
            cursor: filter.cursor.clone(),
        })?;
        let tags = tag_names(&reader)?;
        Ok(FavoriteList {
            items: page
                .items
                .iter()
                .map(|item| view::favorite(item, &tags).summary)
                .collect(),
            next_cursor: page.next_cursor,
            usage: self.favorites_usage(account),
        })
    }

    /// One stored favorite with the fields of its type.
    pub fn favorite(&self, account: &str, id: u32) -> Result<Favorite> {
        let reader = self.profile_reader(account)?;
        let item = reader
            .favorite_item(id)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        Ok(view::favorite(&item, &tag_names(&reader)?))
    }

    /// Every stored Favorites tag with its item count.
    pub fn favorite_tags(&self, account: &str) -> Result<FavoriteTags> {
        let tags = self.profile_reader(account)?.favorite_tags()?;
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
    }
}

fn tag_names(reader: &wechat_profile::ProfileReader) -> Result<BTreeMap<u32, String>> {
    Ok(reader
        .favorite_tags()?
        .into_iter()
        .map(|tag| (tag.id, tag.name))
        .collect())
}

#[cfg(test)]
#[path = "favorites_tests.rs"]
mod tests;
