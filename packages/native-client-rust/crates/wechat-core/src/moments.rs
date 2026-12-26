//! Moments: the account's feed, one person's album, one post and their photos
//! and videos. Pages and posts are read from the server into the official
//! `sns/sns.db`, and media into the profile's Moments cache, then served from
//! there, as the official Linux client does.
//!
//! A page request without `before` reads the first page from the server. With
//! `before`, rows are served from the profile while they continue (break flag
//! 0); the server is asked for the posts below `before` when that row is not
//! stored or marks a gap, or when the request asks for a refresh. Each read is
//! one request and safe to repeat; a write
//! is one `sns.db` transaction derived wholly from the reply, so an
//! interrupted write is recovered by reading again and no sidecar journal is
//! kept.
use crate::account_network::AccountNetworkPermit;
use crate::moments_types::{Moment, MomentPage};
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments_album, moments_view, Core};
use anyhow::{bail, ensure, Context, Result};
use pins::PinnedPosts;
use std::collections::BTreeMap;
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentPost, MomentTimeline, ProfileError, StagedMoment};
use wechat_protocol::moments::{SkippedObject, SnsObject, TimelineRequest, UserPageRequest};
use wechat_protocol::AccountState;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const MAX_REMEMBERED_ALBUMS: usize = 256;
/// The durable intent named for Moments profile writes: each is one
/// transaction derived from a server reply, repeated by reading again.
pub(crate) const INTENT: &str = "moments-read";
/// Field 8 of the feed request. The official client sets it from its network
/// state; this value is to be confirmed against the live service.
const NETWORK_TYPE: u32 = 1;

/// What the official client keeps in memory between Moments requests: the
/// first-page hashes, and the feed's session buffer. The client also keeps
/// the session in its account settings; here it lives only as long as the
/// daemon. It is cleared when the account signs out or its profile is bound
/// again.
#[derive(Default)]
pub(crate) struct MomentsMemory {
    accounts: BTreeMap<String, AccountMoments>,
    /// Per account: the Moments sync run and what it was asked for.
    pub(crate) sync_runs: BTreeMap<String, crate::moments_sync::SyncRun>,
}

#[derive(Default, Clone)]
pub(crate) struct AccountMoments {
    feed_md5: String,
    session: Vec<u8>,
    albums: BTreeMap<String, String>,
    /// Per album author: where the server said the album ends. The stored
    /// break flag stays set, as the official client leaves it; this only stops
    /// the walk there. The feed has none: the official client asks the server
    /// again at the end of the feed.
    ends: BTreeMap<String, ListEnd>,
    /// The Moments CDN routes video downloads use, for the session they
    /// were read in.
    download_routes: Option<DownloadRoutes>,
}

/// `getcdndns` routes kept for downloads: reused for [`ROUTES_FOR`] within
/// one session, read again after a sign-out or a credential change (another
/// fence) or a stale route.
#[derive(Clone)]
struct DownloadRoutes {
    fence: crate::runtime::SessionFence,
    read_at: std::time::Instant,
    routes: wechat_protocol::moments::SnsCdnRoutes,
}

/// How long video downloads reuse the routes of one `getcdndns` read.
const ROUTES_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// The post an album ends at (inclusive) and its footer text.
#[derive(Clone)]
struct ListEnd {
    below: u64,
    notice: Option<String>,
}

/// One page reply: its posts, or `None` when the server says the first page
/// is unchanged, the first-page hash and feed session buffer to remember once
/// the page is stored, and for an album how its code ends it.
pub(crate) struct FetchedPage {
    pub(crate) objects: Option<Vec<SnsObject>>,
    pub(crate) first_page_md5: Option<String>,
    pub(crate) session: Option<Vec<u8>>,
    album: Option<AlbumReply>,
    /// Posts the reply carried that could not be decoded.
    pub(crate) skipped: Vec<SkippedObject>,
}

impl FetchedPage {
    /// One post read on its own.
    pub(crate) fn post(object: Option<SnsObject>) -> Self {
        Self {
            objects: Some(object.into_iter().collect()),
            first_page_md5: None,
            session: None,
            album: None,
            skipped: Vec::new(),
        }
    }
}

/// How an album reply ends the album.
struct AlbumReply {
    ends: bool,
    prunes_older: bool,
    notice: Option<String>,
    /// The album's pinned posts, which only a first page gives.
    pinned: Option<PinnedPosts>,
}

/// What reading from the server found: whether the reply held posts, and
/// the album's footer text when the reply ended the album.
pub(crate) struct Refreshed {
    pub(crate) found: bool,
    notice: Option<String>,
    /// For one post read by ID: WeChat returned it with its own
    /// `DeleteFlag` set. See `moments_read.rs`.
    deleted: bool,
}

/// A row that keeps whatever is stored for this post.
fn kept(tid: u64) -> StagedMoment {
    StagedMoment {
        tid,
        user_name: String::new(),
        content: None,
    }
}

/// One page request, checked.
pub struct MomentQuery {
    timeline: MomentTimeline,
    before: Option<u64>,
    limit: usize,
    refresh: bool,
    pinned: bool,
    search: Option<Vec<String>>,
}

impl MomentQuery {
    /// Check a page request: `author` a WeChat ID (the album), `before` a
    /// decimal post ID and `limit` from 1 to 100 (20 when absent).
    pub fn new(author: Option<&str>, before: Option<&str>, limit: Option<usize>) -> Result<Self> {
        let timeline = match author {
            None => MomentTimeline::Feed,
            Some(author) => {
                wechat_protocol::ordinary_identity(author)
                    .map_err(|_| anyhow::anyhow!(codes::INVALID_MOMENTS_REQUEST))?;
                MomentTimeline::Album(author.to_owned())
            }
        };
        let before = before.map(parse_id).transpose()?;
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        ensure!(
            (1..=MAX_LIMIT).contains(&limit),
            codes::INVALID_MOMENTS_REQUEST
        );
        Ok(Self {
            timeline,
            before,
            limit,
            refresh: false,
            pinned: false,
            search: None,
        })
    }

    /// Read the page from WeChat even when its posts are stored, as the
    /// first page always is.
    pub fn with_refresh(self, refresh: bool) -> Self {
        Self { refresh, ..self }
    }

    /// List only the posts the album's author pinned. The feed has none.
    pub fn with_pinned(self, pinned: bool) -> Result<Self> {
        ensure!(
            !pinned || (matches!(self.timeline, MomentTimeline::Album(_)) && self.search.is_none()),
            codes::INVALID_MOMENTS_REQUEST
        );
        Ok(Self { pinned, ..self })
    }

    /// Strictly local text search over saved posts in `sns.db`. Rejects
    /// empty/whitespace-only queries, control characters (other than space/tab),
    /// queries over 256 bytes, and combinations with `refresh` or `pinned`.
    pub fn with_search(self, search: Option<&str>) -> Result<Self> {
        let Some(raw) = search else {
            return Ok(self);
        };
        ensure!(
            !self.refresh && !self.pinned,
            codes::INVALID_MOMENTS_REQUEST
        );
        let terms = crate::search_text::parse_search_terms(raw, codes::INVALID_MOMENTS_REQUEST)?;
        Ok(Self {
            search: Some(terms),
            ..self
        })
    }
}

/// A post ID: a nonzero unsigned 64-bit number written in decimal.
pub(crate) fn parse_id(value: &str) -> Result<u64> {
    let id = (value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse::<u64>().ok())
        .flatten()
        .filter(|id| *id != 0);
    id.context(codes::INVALID_MOMENTS_REQUEST)
}

/// Give a failed Moments request a declared code: a rejection from the
/// Moments service is `moments_rejected` (its service code is logged with the
/// request's name, without account data), an error that already has a code
/// keeps it, and any other is `moments_request_failed`.
pub(crate) fn failed(request: &'static str) -> impl Fn(anyhow::Error) -> anyhow::Error {
    move |error| match error.downcast_ref::<wechat_protocol::ServiceRejected>() {
        Some(rejection) if matches!(rejection.service, wechat_protocol::Service::Moments) => {
            eprintln!(
                "[wechat-moments] {request} request rejected with service code {}",
                rejection.code
            );
            error.context(codes::MOMENTS_REJECTED)
        }
        _ if wechat_error::ErrorCode::of(&error).is_some() => error,
        _ => error.context(codes::MOMENTS_REQUEST_FAILED),
    }
}

/// Give an error that reaches the API without a declared code (and is not a
/// profile error, which the API maps by type) the code
/// `moments_request_failed`.
pub(crate) fn coded(error: anyhow::Error) -> anyhow::Error {
    if wechat_error::ErrorCode::of(&error).is_some()
        || error.downcast_ref::<ProfileError>().is_some()
    {
        error
    } else {
        error.context(codes::MOMENTS_REQUEST_FAILED)
    }
}

/// Log the posts a reply carried that could not be read. Only positions and
/// decoder messages are logged, never post content or account data.
fn log_skipped(request: &str, skipped: &[SkippedObject]) {
    for post in skipped {
        eprintln!(
            "[wechat-moments] skipped post {} of a {request} reply: {}",
            post.index, post.error
        );
    }
}

impl Core {
    fn moments_memory(&self, account: &str) -> AccountMoments {
        self.moments
            .lock()
            .ok()
            .and_then(|m| m.accounts.get(account).cloned())
            .unwrap_or_default()
    }

    /// The Moments CDN routes for a video download: those kept for this
    /// session, or with `fresh` (or none kept, or kept too long) read from
    /// WeChat again and kept.
    pub(crate) async fn download_routes(
        self: &Arc<Self>,
        account: &str,
        fresh: bool,
    ) -> Result<wechat_protocol::moments::SnsCdnRoutes> {
        let a = account.to_owned();
        let fence = self
            .read(account, move |core| core.session_fence(&a))
            .await?;
        if !fresh {
            let kept = self
                .moments_memory(account)
                .download_routes
                .filter(|kept| kept.fence == fence && kept.read_at.elapsed() < ROUTES_FOR);
            if let Some(kept) = kept {
                return Ok(kept.routes);
            }
        }
        let routes = self.moments_cdn_routes(account).await?;
        let kept = DownloadRoutes {
            fence,
            read_at: std::time::Instant::now(),
            routes: routes.clone(),
        };
        self.remember_moments(account, move |memory| memory.download_routes = Some(kept));
        Ok(routes)
    }

    fn remember_moments(&self, account: &str, update: impl FnOnce(&mut AccountMoments)) {
        if let Ok(mut memory) = self.moments.lock() {
            let entry = memory.accounts.entry(account.to_owned()).or_default();
            update(entry);
            if entry.albums.len() > MAX_REMEMBERED_ALBUMS {
                entry.albums.clear();
            }
            if entry.ends.len() > MAX_REMEMBERED_ALBUMS {
                entry.ends.clear();
            }
        }
    }

    /// Forget the account's Moments hashes, session and list ends.
    pub(crate) fn forget_moments(&self, account: &str) {
        if let Ok(mut memory) = self.moments.lock() {
            memory.accounts.remove(account);
        }
        self.forget_channels_sources(account);
    }

    /// Where the server said an album ends; never for the feed.
    fn album_end(&self, account: &str, timeline: &MomentTimeline) -> Option<ListEnd> {
        match timeline {
            MomentTimeline::Album(author) => self.moments_memory(account).ends.get(author).cloned(),
            MomentTimeline::Feed => None,
        }
    }

    /// Remember where an album reply ended the album; a reply that does not
    /// end it clears an earlier end. Returns the reply's footer text.
    fn remember_album_end(
        &self,
        account: &str,
        author: &str,
        album: AlbumReply,
        oldest: Option<u64>,
        anchor: u64,
    ) -> Option<String> {
        let end = oldest.or((anchor != 0).then_some(anchor));
        self.remember_moments(account, |m| match (album.ends, end) {
            (true, Some(below)) => {
                let notice = album.notice.clone();
                m.ends.insert(author.to_owned(), ListEnd { below, notice });
            }
            (false, _) => {
                m.ends.remove(author);
            }
            (true, None) => {}
        });
        album.notice
    }

    /// Remember the feed session buffer a stored reply returned.
    fn remember_session(&self, account: &str, session: Option<Vec<u8>>) {
        if let Some(session) = session {
            self.remember_moments(account, |m| m.session = session);
        }
    }

    /// Remember a first-page hash once its page is stored.
    fn remember_first_page(&self, account: &str, timeline: &MomentTimeline, md5: String) {
        self.remember_moments(account, |m| match timeline {
            MomentTimeline::Feed => m.feed_md5 = md5,
            MomentTimeline::Album(author) => {
                m.albums.insert(author.clone(), md5);
            }
        });
    }

    /// Make sure the profile has `sns/sns.db`, creating it with the official
    /// layout and publishing its key when absent.
    pub(crate) fn ensure_moments_database(
        &self,
        account: &str,
        state: &AccountState,
    ) -> Result<()> {
        let (location, mut keys) = self.profile_location_keys(account)?;
        let relative = "sns/sns.db";
        let exists = location.root().join("db_storage").join(relative).exists();
        if exists && keys.databases.contains_key(relative) {
            return Ok(());
        }
        let options = self.write_options(account, INTENT)?;
        if exists {
            // Admit a database created before its key was published.
            let mut derived = wechat_profile::keys_from_password(
                location,
                &state.database_password,
                wechat_profile::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )?;
            derived.image_dat = keys.image_dat;
            keys = derived;
        } else {
            let key = wechat_profile::apply_initialize_moments(
                &location,
                &keys,
                &state.database_password,
                &options,
            )?;
            keys.databases.insert(relative.into(), key);
        }
        let path = self
            .store
            .root
            .join("accounts")
            .join(account)
            .join("agent")
            .join(format!(
                "profile-keys-derived-{}.json",
                uuid::Uuid::new_v4()
            ));
        keys.write_new(&path)?;
        self.store.set_keys_file(account, &path)?;
        Ok(())
    }

    /// Request one page. The session buffer and first-page hash are returned
    /// for the caller to keep after the page is stored.
    fn fetch_moments_page(
        &self,
        account: &str,
        state: &mut AccountState,
        timeline: &MomentTimeline,
        anchor: u64,
    ) -> Result<FetchedPage> {
        let memory = self.moments_memory(account);
        match timeline {
            MomentTimeline::Feed => {
                let request = TimelineRequest {
                    max_id: anchor,
                    first_page_md5: if anchor == 0 {
                        memory.feed_md5.clone()
                    } else {
                        String::new()
                    },
                    session: memory.session.clone(),
                    network_type: NETWORK_TYPE,
                    ..Default::default()
                };
                let page = self
                    .moments_read(account, state, MomentsRequest::Timeline(request.clone()))
                    .and_then(MomentsReply::timeline)
                    .map_err(failed("feed"))?;
                let unchanged = anchor == 0
                    && page.objects.is_empty()
                    && !request.first_page_md5.is_empty()
                    && page.first_page_md5 == request.first_page_md5;
                log_skipped("feed", &page.skipped);
                Ok(FetchedPage {
                    first_page_md5: (anchor == 0).then(|| page.first_page_md5.clone()),
                    session: page.session,
                    objects: (!unchanged).then_some(page.objects),
                    album: None,
                    skipped: page.skipped,
                })
            }
            MomentTimeline::Album(author) => {
                let sent = if anchor == 0 {
                    memory.albums.get(author).cloned().unwrap_or_default()
                } else {
                    String::new()
                };
                let request = UserPageRequest {
                    username: author.clone(),
                    max_id: anchor,
                    first_page_md5: sent.clone(),
                    ..Default::default()
                };
                let (first, mut pinned) = self
                    .moments_read(account, state, MomentsRequest::UserPage(request.clone()))
                    .and_then(MomentsReply::user_page)
                    .map_err(failed("album"))?;
                let page = moments_album::collect(first, |max_id| {
                    // As the official client's continuation loop, which
                    // changes only MaxId on the first request: the first-page
                    // hash, when one was sent, is sent again.
                    let request = UserPageRequest {
                        max_id,
                        ..request.clone()
                    };
                    let (page, pins) = self
                        .moments_read(account, state, MomentsRequest::UserPage(request))
                        .and_then(MomentsReply::user_page)
                        .map_err(failed("album"))?;
                    // The official client takes the last reply's pinned posts.
                    pinned = pins;
                    Ok(page)
                })?;
                let unchanged = anchor == 0
                    && page.objects.is_empty()
                    && !sent.is_empty()
                    && page.first_page_md5 == sent;
                let album = AlbumReply {
                    ends: page.status.ends(),
                    prunes_older: page.prunes_older(),
                    notice: page.notice().map(str::to_owned),
                    pinned: (anchor == 0).then_some(PinnedPosts {
                        objects: pinned.objects,
                        skipped: pinned.skipped,
                        complete: pinned.next == 0,
                    }),
                };
                log_skipped("album", &page.skipped);
                Ok(FetchedPage {
                    first_page_md5: (anchor == 0).then(|| page.first_page_md5.clone()),
                    session: None,
                    objects: (!unchanged).then_some(page.objects),
                    album: Some(album),
                    skipped: page.skipped,
                })
            }
        }
    }

    /// Prepare rows for server objects, and how many failed to be prepared. A
    /// post whose XML cannot be read, or that could not be decoded but has an
    /// ID, keeps its stored row as if unchanged (its failure is logged), so the
    /// page's window write does not drop it as deleted on the server.
    fn stage_moments(
        &self,
        account: &str,
        own: &str,
        request: &str,
        objects: &[SnsObject],
        skipped: &[SkippedObject],
    ) -> (Vec<StagedMoment>, usize) {
        let reader = self.profile_reader_owned(account).ok();
        let mut friends: BTreeMap<String, bool> = BTreeMap::new();
        let mut rows = Vec::with_capacity(objects.len());
        let mut failed = 0;
        for object in objects {
            let author = &object.username;
            // The official client fills this from its contacts; a saved contact
            // is taken as a mutual friend.
            let fan = author == own
                || *friends.entry(author.clone()).or_insert_with(|| {
                    reader
                        .as_ref()
                        .and_then(|r| r.contact(author).ok())
                        .is_some_and(|c| !c.is_group)
                });
            match wechat_profile::stage_moment(&moments_view::object_input(object), fan) {
                Ok(row) => rows.push(row),
                Err(error) => {
                    eprintln!(
                        "[wechat-moments] could not store a post of a {request} reply: {error:#}"
                    );
                    failed += 1;
                    rows.push(kept(object.id));
                }
            }
        }
        rows.extend(skipped.iter().filter_map(|s| s.id).map(kept));
        (rows, failed)
    }

    /// Store what a request returned: one post's row, or a page with the
    /// window rules (and, for an album, its extra delete and where it ends).
    pub(crate) fn store_moments(
        &self,
        account: &str,
        own: &str,
        timeline: &MomentTimeline,
        anchor: u64,
        detail: bool,
        fetched: FetchedPage,
    ) -> Result<Refreshed> {
        let FetchedPage {
            objects,
            first_page_md5,
            session,
            album,
            skipped,
        } = fetched;
        let Some(objects) = objects else {
            // The first page is unchanged: nothing needs writing.
            self.remember_session(account, session);
            return Ok(Refreshed {
                found: true,
                notice: None,
                deleted: false,
            });
        };
        let request = match (detail, timeline) {
            (true, _) => "post",
            (false, MomentTimeline::Feed) => "feed",
            (false, MomentTimeline::Album(_)) => "album",
        };
        // Posts none of which could be read are not an empty page: writing
        // none would remove the stored rows below the anchor.
        if objects.is_empty() && !skipped.is_empty() {
            bail!(codes::MOMENTS_REPLY_INVALID);
        }
        let (rows, failed) = self.stage_moments(account, own, request, &objects, &skipped);
        // Nor are posts every one of which failed to store; a post the server
        // marked unchanged is no failure.
        if failed != 0 && failed == objects.len() {
            bail!(codes::MOMENTS_REPLY_INVALID);
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        // An accepted reply without posts, whatever its code (an album's 2002
        // included), removes the stored rows below the anchor and ends the
        // page with `next` null: the official client's handler does the same
        // for every empty accepted reply.
        let found = !objects.is_empty();
        if detail {
            let Some(row) = rows.first() else {
                return Ok(Refreshed {
                    found: false,
                    notice: None,
                    deleted: false,
                });
            };
            wechat_profile::apply_moment(&location, &keys, row, &options)?;
            let deleted = objects
                .iter()
                .any(|o| o.id == row.tid && o.delete_flag != 0);
            if found && !deleted {
                if let Err(error) = self.clear_deleted_listed_if_live(account, row.tid) {
                    eprintln!("[wechat-moments] stale-list deletion clear skipped: {error:#}");
                }
            }
            return Ok(Refreshed {
                found,
                notice: None,
                deleted,
            });
        }
        // A post that could not be read and has no ID cannot be told apart
        // from one deleted on the server: this page removes nothing.
        let unknown = skipped.iter().any(|s| s.id.is_none());
        let oldest = rows.iter().map(|r| r.tid).min();
        let extra = match &album {
            Some(album) if !unknown => {
                let below = (anchor != 0).then_some(anchor);
                let stored_below = album.prunes_older
                    && oldest.is_none()
                    && !self
                        .profile_reader_owned(account)?
                        .moments(timeline, below, 1)?
                        .is_empty();
                moments_album::extra_delete(album.prunes_older, oldest, anchor, stored_below)
            }
            _ => None,
        };
        // Before the page, as the official client writes them: a post no longer
        // pinned that the page lists is stored again with it.
        let mut pins_stored = true;
        if let (Some(album), MomentTimeline::Album(author)) = (&album, timeline) {
            if let Some(pinned) = &album.pinned {
                pins_stored = self.store_pinned(account, own, author, pinned)?;
            }
        }
        if unknown {
            eprintln!(
                "[wechat-moments] a {request} reply held a post without a readable ID; \
                 no stored post is removed for this page"
            );
            wechat_profile::apply_moments_page_keeping_window(
                &location, &keys, timeline, anchor, &rows, &options,
            )?;
        } else {
            wechat_profile::apply_moments_page(
                &location, &keys, timeline, anchor, &rows, &options,
            )?;
        }
        if let Some(below) = extra {
            wechat_profile::apply_moments_page(&location, &keys, timeline, below, &[], &options)?;
        }
        let live_tids: Vec<u64> = rows
            .iter()
            .map(|r| r.tid)
            .filter(|tid| !objects.iter().any(|o| o.id == *tid && o.delete_flag != 0))
            .collect();
        if let Err(error) = self.prune_cleared_deleted_listed(account, &live_tids) {
            eprintln!("[wechat-moments] stale-list deletion cleanup skipped: {error:#}");
        }
        // Only a page whose every post, pinned ones included, was stored may be answered with
        // "unchanged" later: a post kept instead (one that failed to store or
        // could not be decoded) may be the newest, and no "unchanged" reply
        // would bring it. Only a stored reply's session is sent again.
        if let Some(md5) =
            first_page_md5.filter(|_| failed == 0 && skipped.is_empty() && pins_stored)
        {
            self.remember_first_page(account, timeline, md5);
        }
        self.remember_session(account, session);
        let notice = match (album, timeline) {
            (Some(album), MomentTimeline::Album(author)) => {
                self.remember_album_end(account, author, album, oldest, anchor)
            }
            _ => None,
        };
        Ok(Refreshed {
            found,
            notice,
            deleted: false,
        })
    }

    /// Read one page (or one post, with `detail`) from the server and store it.
    pub(crate) async fn refresh_moments(
        self: &Arc<Self>,
        account: &str,
        timeline: MomentTimeline,
        anchor: u64,
        detail: Option<u64>,
    ) -> Result<Refreshed> {
        // A session the server rejects is renewed once, as for other session
        // requests: this call then gives `session_superseded` and can be
        // repeated. If the renewal is refused the account is signed out and
        // the call gives `auth_required`.
        self.session_request(account, "moments", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<Refreshed> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                crate::upstream::require_moments(&*core.upstream)?;
                // Refuse a profile this daemon may not write before asking WeChat.
                core.write_options(&account, INTENT)?;
                let mut state = core.session_state(&account, &fence)?;
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account, "desired")?;
                core.ensure_moments_database(&account, &state)?;
                let own = state.own_username.clone();
                let fetched = permit.transfer(&core, &account, || match detail {
                    Some(id) => core
                        .moments_read(&account, &mut state, MomentsRequest::ObjectDetail(id))
                        .and_then(MomentsReply::object_detail)
                        .map_err(failed("post"))
                        .map(FetchedPage::post),
                    None => core.fetch_moments_page(&account, &mut state, &timeline, anchor),
                })?;
                // Keep what the request changed in the account state (such as
                // its cookie), as other requests do. This fails, and nothing
                // is written, for a session that signed out or changed while
                // the request was out.
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                core.store_moments(&account, &own, &timeline, anchor, detail.is_some(), fetched)
            })
            .await
            .context("account worker stopped")?
        })
        .await
    }

    /// One page of the feed (no author) or an album, newest first, or a
    /// strictly local search over stored posts when `search` is set.
    pub async fn moments_page(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        ensure!(
            query.search.is_none() || (!query.refresh && !query.pinned),
            codes::INVALID_MOMENTS_REQUEST
        );
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        if query.search.is_some() {
            return self.search_moments(account, query).await.map_err(coded);
        }
        if query.pinned {
            return self.pinned_page(account, query).await.map_err(coded);
        }
        self.moments_page_uncoded(account, query)
            .await
            .map_err(coded)
    }

    async fn moments_page_uncoded(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        let MomentQuery {
            timeline,
            before,
            limit,
            refresh,
            pinned: _,
            search: _,
        } = query;
        // A refresh asks WeChat again, also where the album was said to end.
        let end = self.album_end(account, &timeline).filter(|_| !refresh);
        if let Some(end) = end.filter(|end| before == Some(end.below)) {
            return Ok(MomentPage {
                items: vec![],
                next: None,
                notice: end.notice,
                scan_complete: None,
                saved_count: None,
                partial: None,
            });
        }
        let fetch = match before {
            _ if refresh => true,
            None => true,
            Some(before) => {
                let a = account.to_owned();
                let t = timeline.clone();
                let flag = self
                    .read(account, move |core| {
                        Ok(core
                            .profile_reader_owned(&a)?
                            .moment_break_flag(&t, before)?)
                    })
                    .await?;
                flag != Some(0)
            }
        };
        if fetch {
            let refreshed = self
                .refresh_moments(account, timeline.clone(), before.unwrap_or(0), None)
                .await?;
            if !refreshed.found {
                return Ok(MomentPage {
                    items: vec![],
                    next: None,
                    notice: refreshed.notice,
                    scan_complete: None,
                    saved_count: None,
                    partial: None,
                });
            }
        }
        // The reply may have set where the album ends.
        let end = self.album_end(account, &timeline);
        let a = account.to_owned();
        self.read(account, move |core| {
            page::stored_page(core, &a, &timeline, before, limit, end, false)
        })
        .await
    }
}

#[path = "moments_page.rs"]
mod page;
#[path = "moments_pins.rs"]
mod pins;
#[cfg(test)]
#[path = "moments_pins_tests.rs"]
mod pins_tests;
#[path = "moments_post.rs"]
mod post;
#[path = "moments_search.rs"]
mod search;
// Crate-visible: `moment_post` returns its `ReadMoment` to other modules.
#[path = "moments_read.rs"]
pub(crate) mod read;
#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
