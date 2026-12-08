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
use crate::moments_types::{
    Moment, MomentPage, MomentPostContent, MomentPostLocation, MomentPostRequest,
    MomentPostVisibility,
};
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments_album, moments_view, Core};
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentPost, MomentTimeline, ProfileError, StagedMoment};
use wechat_protocol::moments::{
    build_timeline_xml, SkippedObject, SnsChatbotHistory, SnsFinderFeed, SnsFinderLive,
    SnsFinderLiveMedia, SnsFinderMedia, SnsFinderMegaVideo, SnsLiteAppInfo, SnsMusicInfo,
    SnsMusicShareItem, SnsNoteInfo, SnsObject, SnsPostContent, SnsPostLocation, SnsPostMediaItem,
    SnsPostRequest, SnsPostVisibility, SnsReaderShare, SnsTingCategoryItem, SnsTingListenItem,
    SnsWeappInfo, TimelineRequest, UserPageRequest,
};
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
}

#[derive(Default, Clone)]
struct AccountMoments {
    feed_md5: String,
    session: Vec<u8>,
    albums: BTreeMap<String, String>,
    /// Per album author: where the server said the album ends. The stored
    /// break flag stays set, as the official client leaves it; this only stops
    /// the walk there. The feed has none: the official client asks the server
    /// again at the end of the feed.
    ends: BTreeMap<String, ListEnd>,
}

/// The post an album ends at (inclusive) and its footer text.
#[derive(Clone)]
struct ListEnd {
    below: u64,
    notice: Option<String>,
}

/// One page reply: its posts, or `None` when the server says the first page
/// is unchanged, the first-page hash and feed session buffer to remember once
/// the page is stored, and for an album how its code ends it.
struct FetchedPage {
    objects: Option<Vec<SnsObject>>,
    first_page_md5: Option<String>,
    session: Option<Vec<u8>>,
    album: Option<AlbumReply>,
    /// Posts the reply carried that could not be decoded.
    skipped: Vec<SkippedObject>,
}

/// How an album reply ends the album.
struct AlbumReply {
    ends: bool,
    prunes_older: bool,
    notice: Option<String>,
}

/// What reading from the server found: whether the reply held posts, and
/// the album's footer text when the reply ended the album.
struct Refreshed {
    found: bool,
    notice: Option<String>,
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
        })
    }

    /// Read the page from WeChat even when its posts are stored, as the
    /// first page always is.
    pub fn with_refresh(self, refresh: bool) -> Self {
        Self { refresh, ..self }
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
fn failed(request: &'static str) -> impl Fn(anyhow::Error) -> anyhow::Error {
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
    fn ensure_moments_database(&self, account: &str, state: &AccountState) -> Result<()> {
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
                let first = self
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
                    self.moments_read(account, state, MomentsRequest::UserPage(request))
                        .and_then(MomentsReply::user_page)
                        .map_err(failed("album"))
                })?;
                let unchanged = anchor == 0
                    && page.objects.is_empty()
                    && !sent.is_empty()
                    && page.first_page_md5 == sent;
                let album = AlbumReply {
                    ends: page.status.ends(),
                    prunes_older: page.prunes_older(),
                    notice: page.notice().map(str::to_owned),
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
    fn store_moments(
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
                });
            };
            wechat_profile::apply_moment(&location, &keys, row, &options)?;
            return Ok(Refreshed {
                found,
                notice: None,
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
        // Only a page whose every post was stored may be answered with
        // "unchanged" later: a post kept instead (one that failed to store or
        // could not be decoded) may be the newest, and no "unchanged" reply
        // would bring it. Only a stored reply's session is sent again.
        if let Some(md5) = first_page_md5.filter(|_| failed == 0 && skipped.is_empty()) {
            self.remember_first_page(account, timeline, md5);
        }
        self.remember_session(account, session);
        let notice = match (album, timeline) {
            (Some(album), MomentTimeline::Album(author)) => {
                self.remember_album_end(account, author, album, oldest, anchor)
            }
            _ => None,
        };
        Ok(Refreshed { found, notice })
    }

    /// Read one page (or one post, with `detail`) from the server and store it.
    async fn refresh_moments(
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
                crate::upstream::require_native(core.upstream.kind())?;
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
                        .map(|object| FetchedPage {
                            objects: Some(object.into_iter().collect()),
                            first_page_md5: None,
                            session: None,
                            album: None,
                            skipped: Vec::new(),
                        }),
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

    /// One page of the feed (no author) or an album, newest first.
    pub async fn moments_page(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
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
        } = query;
        // A refresh asks WeChat again, also where the album was said to end.
        let end = self.album_end(account, &timeline).filter(|_| !refresh);
        if let Some(end) = end.filter(|end| before == Some(end.below)) {
            return Ok(MomentPage {
                items: vec![],
                next: None,
                notice: end.notice,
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
                });
            }
        }
        // The reply may have set where the album ends.
        let end = self.album_end(account, &timeline);
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            let rows = core
                .profile_reader_owned(&a)?
                .moments(&timeline, before, limit)?;
            let full = rows.len() == limit;
            let mut items = Vec::new();
            let mut last = None;
            let mut ended = false;
            for row in rows {
                if let Some(post) = &row.post {
                    items.push(moments_view::moment(post, own.as_deref()));
                }
                let gap = row.break_flag != 0;
                last = Some((row.tid, gap));
                // The server said the list ends at this post.
                ended = end.as_ref().is_some_and(|end| end.below == row.tid);
                if gap || ended {
                    break;
                }
            }
            let next = match last {
                _ if ended => None,
                Some((tid, gap)) if gap || full => Some(tid.to_string()),
                _ => None,
            };
            let notice = end.filter(|_| ended).and_then(|end| end.notice);
            Ok(MomentPage {
                items,
                next,
                notice,
            })
        })
        .await
    }

    async fn stored_moment(self: &Arc<Self>, account: &str, id: u64) -> Result<Option<MomentPost>> {
        let a = account.to_owned();
        self.read(account, move |core| {
            Ok(core.profile_reader_owned(&a)?.moment(id)?)
        })
        .await
    }

    /// The stored post, read from the server first when it is not stored or
    /// `refresh` asks for it.
    pub(crate) async fn moment_post(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        refresh: bool,
    ) -> Result<MomentPost> {
        if !refresh {
            if let Some(post) = self.stored_moment(account, id).await? {
                return Ok(post);
            }
        }
        if !self
            .refresh_moments(account, MomentTimeline::Feed, 0, Some(id))
            .await?
            .found
        {
            bail!(codes::MOMENT_NOT_FOUND);
        }
        self.stored_moment(account, id)
            .await?
            .context(codes::MOMENT_NOT_FOUND)
    }

    /// One post by its decimal ID.
    pub async fn moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        refresh: bool,
    ) -> Result<Moment> {
        parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        self.moment_uncoded(account, id, refresh)
            .await
            .map_err(coded)
    }

    async fn moment_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        refresh: bool,
    ) -> Result<Moment> {
        let id = parse_id(id)?;
        let post = self.moment_post(account, id, refresh).await?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            Ok(moments_view::moment(&post, own.as_deref()))
        })
        .await
    }

    /// Publish a Moments post (links, articles, Channels, music, and other
    /// official content styles).
    pub async fn post_moment(
        self: &Arc<Self>,
        account: &str,
        request: MomentPostRequest,
    ) -> Result<Moment> {
        self.store.account(account)?;
        self.post_moment_uncoded(account, request)
            .await
            .map_err(coded)
    }

    async fn post_moment_uncoded(
        self: &Arc<Self>,
        account: &str,
        request: MomentPostRequest,
    ) -> Result<Moment> {
        let mut proto = build_post_request(request)
            .map_err(|error| error.context(codes::INVALID_MOMENTS_REQUEST))?;
        build_timeline_xml(&proto)
            .map_err(|error| error.context(codes::INVALID_MOMENTS_REQUEST))?;

        let posted = self
            .session_request(account, "moments-post", |fence| async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                let runtime = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || -> Result<(SnsObject, String)> {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime,
                    };
                    crate::upstream::require_native(core.upstream.kind())?;
                    let options = core.write_options(&account, "moments-post")?;
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    core.ensure_moments_database(&account, &state)?;
                    let own = state.own_username.clone();
                    proto.username = own.clone();
                    let object = permit
                        .transfer(&core, &account, || {
                            core.moments_read(
                                &account,
                                &mut state,
                                MomentsRequest::Post(Box::new(proto)),
                            )
                            .and_then(MomentsReply::post)
                        })
                        .map_err(failed("post"))?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    let (rows, failed_count) = core.stage_moments(
                        &account,
                        &own,
                        "post",
                        std::slice::from_ref(&object),
                        &[],
                    );
                    if failed_count == 0 {
                        if let Some(row) = rows.first() {
                            let (location, keys) = core.profile_location_keys(&account)?;
                            wechat_profile::apply_moment(&location, &keys, row, &options)?;
                        }
                    }
                    core.remember_moments(&account, |m| {
                        m.feed_md5.clear();
                        m.albums.remove(&own);
                        m.ends.remove(&own);
                    });
                    Ok((object, own))
                })
                .await
                .context("account worker stopped")?
            })
            .await?;

        let (object, own) = posted;
        if let Some(stored) = self.stored_moment(account, object.id).await? {
            return Ok(moments_view::moment(&stored, Some(&own)));
        }
        let xml = std::str::from_utf8(&object.object_desc).context(codes::MOMENTS_REPLY_INVALID)?;
        let parsed = MomentPost::parse(xml).context(codes::MOMENTS_REPLY_INVALID)?;
        Ok(moments_view::moment(&parsed, Some(&own)))
    }
}

fn check_users(users: &[String]) -> Result<Vec<String>> {
    users
        .iter()
        .map(|u| {
            wechat_protocol::ordinary_identity(u)?;
            Ok(u.clone())
        })
        .collect()
}

fn thumb_media(url: Option<String>) -> Vec<SnsPostMediaItem> {
    url.filter(|u| !u.is_empty())
        .map(|thumb_url| {
            vec![SnsPostMediaItem {
                media_type: 2,
                thumb_url,
                thumb_type: 1,
                ..Default::default()
            }]
        })
        .unwrap_or_default()
}

fn opt_str(v: Option<String>) -> String {
    v.unwrap_or_default()
}

fn build_channels_content(content: MomentPostContent) -> Result<SnsPostContent> {
    Ok(match content {
        MomentPostContent::ChannelsVideo {
            object_id,
            object_nonce_id,
            nickname,
            username,
            avatar,
            desc,
            cover_url,
            media_url,
            width,
            height,
            duration,
        } => {
            let has_media = cover_url.as_deref().is_some_and(|u| !u.is_empty())
                || media_url.as_deref().is_some_and(|u| !u.is_empty());
            let media = if has_media {
                vec![SnsFinderMedia {
                    media_type: "4".to_owned(),
                    url: opt_str(media_url),
                    cover_url: opt_str(cover_url),
                    width: width.map(|v| v.to_string()).unwrap_or_default(),
                    height: height.map(|v| v.to_string()).unwrap_or_default(),
                    video_play_duration: duration.map(|v| v.to_string()).unwrap_or_default(),
                    ..Default::default()
                }]
            } else {
                Vec::new()
            };
            let title = desc.clone().unwrap_or_default();
            SnsPostContent::ChannelsVideo {
                title,
                description: String::new(),
                url: String::new(),
                feed: SnsFinderFeed {
                    object_id,
                    object_nonce_id,
                    feed_type: "4".to_owned(),
                    nickname: opt_str(nickname),
                    username: opt_str(username),
                    avatar: opt_str(avatar),
                    desc: opt_str(desc),
                    media_count: media.len().to_string(),
                    media,
                    ..Default::default()
                },
            }
        }
        MomentPostContent::ChannelsMegaVideo {
            object_id,
            object_nonce_id,
            nickname,
            username,
            avatar,
            desc,
            cover_url,
            media_url,
        } => {
            let has_media = cover_url.as_deref().is_some_and(|u| !u.is_empty())
                || media_url.as_deref().is_some_and(|u| !u.is_empty());
            let media = if has_media {
                vec![SnsFinderMedia {
                    url: opt_str(media_url),
                    cover_url: opt_str(cover_url),
                    ..Default::default()
                }]
            } else {
                Vec::new()
            };
            let title = desc.clone().unwrap_or_default();
            SnsPostContent::ChannelsMegaVideo {
                title,
                description: String::new(),
                url: String::new(),
                mega_video: SnsFinderMegaVideo {
                    object_id,
                    object_nonce_id,
                    nickname: opt_str(nickname),
                    username: opt_str(username),
                    avatar: opt_str(avatar),
                    desc: opt_str(desc),
                    media_count: media.len().to_string(),
                    media,
                    finder_info: None,
                },
            }
        }
        MomentPostContent::ChannelsLive {
            live_id,
            object_id,
            nonce_id,
            finder_username,
            nickname,
            head_url,
            desc,
            cover_url,
            as_invite,
        } => {
            let cover = opt_str(cover_url);
            let title = desc.clone().unwrap_or_default();
            SnsPostContent::ChannelsLive {
                title,
                description: String::new(),
                url: String::new(),
                live: SnsFinderLive {
                    as_invite,
                    finder_live_id: live_id,
                    finder_username,
                    finder_object_id: object_id,
                    finder_nonce_id: nonce_id,
                    cover_url: cover.clone(),
                    nickname: opt_str(nickname),
                    head_url: opt_str(head_url),
                    desc: opt_str(desc),
                    media: if cover.is_empty() {
                        None
                    } else {
                        Some(SnsFinderLiveMedia {
                            cover_url: cover,
                            width: 0,
                            height: 0,
                        })
                    },
                    ..Default::default()
                },
            }
        }

        _ => unreachable!(),
    })
}

fn build_music_content(content: MomentPostContent) -> Result<SnsPostContent> {
    Ok(match content {
        MomentPostContent::Music {
            title,
            singer,
            web_url,
            data_url,
            low_band_url,
            cover_url,
            app_id,
        } => {
            ensure!(!title.trim().is_empty(), "Missing music title");
            let web = opt_str(web_url);
            let data = opt_str(data_url);
            let low = opt_str(low_band_url);
            let cover = opt_str(cover_url);
            let media = if !data.is_empty() || !cover.is_empty() {
                vec![SnsPostMediaItem {
                    media_type: 3,
                    title: title.clone(),
                    description: opt_str(singer.clone()),
                    url: data.clone(),
                    url_type: 1,
                    low_band_url: low.clone(),
                    low_band_url_type: 1,
                    thumb_url: cover.clone(),
                    thumb_type: 1,
                    ..Default::default()
                }]
            } else {
                Vec::new()
            };
            SnsPostContent::Music {
                title: title.clone(),
                description: opt_str(singer.clone()),
                url: web.clone(),
                music_info: SnsMusicInfo {
                    title,
                    singer: opt_str(singer),
                    web_url: web,
                    data_url: data,
                    low_band_url: low,
                    app_id: opt_str(app_id),
                    cover_img: cover.clone(),
                    cover_img_hd: cover,
                },
                media,
                app_info: None,
            }
        }
        MomentPostContent::MusicShare {
            title,
            singer,
            album,
            web_url,
            data_url,
            cover_url,
            mid,
            mv_object_id,
            mv_nonce_id,
            duration,
            app_id,
        } => {
            ensure!(!title.trim().is_empty(), "Missing music share title");
            let cover = opt_str(cover_url);
            let data = opt_str(data_url);
            let media = if !data.is_empty() || !cover.is_empty() {
                vec![SnsPostMediaItem {
                    media_type: 3,
                    title: title.clone(),
                    description: opt_str(singer.clone()),
                    url: data,
                    url_type: 1,
                    thumb_url: cover.clone(),
                    thumb_type: 1,
                    ..Default::default()
                }]
            } else {
                Vec::new()
            };
            SnsPostContent::MusicShare {
                title,
                description: opt_str(singer.clone()),
                url: opt_str(web_url),
                share: SnsMusicShareItem {
                    mv_object_id: opt_str(mv_object_id),
                    mv_nonce_id: opt_str(mv_nonce_id),
                    mv_cover_url: cover,
                    mv_singer_name: opt_str(singer),
                    mv_album_name: opt_str(album),
                    music_duration: duration.unwrap_or(0),
                    mid: opt_str(mid),
                    app_id_for_source_display: opt_str(app_id),
                    ..Default::default()
                },
                media,
                app_info: None,
            }
        }
        MomentPostContent::TingListen {
            listen_id,
            listen_item,
            item_type,
            title,
            url,
        } => SnsPostContent::TingListen {
            title: opt_str(title),
            description: String::new(),
            url: opt_str(url),
            listen: SnsTingListenItem {
                item_type: item_type.unwrap_or(0),
                listen_id,
                listen_item: opt_str(listen_item),
            },
            media: Vec::new(),
            app_info: None,
        },
        MomentPostContent::TingCategory {
            category_id,
            category_item,
            item_type,
            title,
            url,
        } => SnsPostContent::TingCategory {
            title: opt_str(title),
            description: String::new(),
            url: opt_str(url),
            category: SnsTingCategoryItem {
                item_type: item_type.unwrap_or(0),
                category_id,
                category_item: opt_str(category_item),
            },
            media: Vec::new(),
            app_info: None,
        },

        _ => unreachable!(),
    })
}

fn build_other_content(content: MomentPostContent) -> Result<SnsPostContent> {
    Ok(match content {
        MomentPostContent::Note {
            title,
            description,
            author,
            data_items_xml,
            item_count,
        } => {
            ensure!(!title.trim().is_empty(), "Missing note title");
            SnsPostContent::Note {
                title,
                description: opt_str(description),
                url: String::new(),
                note: SnsNoteInfo {
                    note_author: opt_str(author),
                    data_list_count: item_count.unwrap_or(0),
                    raw_data_items_xml: opt_str(data_items_xml),
                    ..Default::default()
                },
            }
        }
        MomentPostContent::MiniProgram {
            title,
            description,
            url,
            app_username,
            page_path,
            version,
            thumb_url,
        } => {
            ensure!(!title.trim().is_empty(), "Missing Mini Program title");
            SnsPostContent::MiniProgram {
                title,
                description: opt_str(description),
                url: opt_str(url),
                weapp: SnsWeappInfo {
                    app_username,
                    page_path: opt_str(page_path),
                    version: version.unwrap_or(0),
                    ..Default::default()
                },
                media: thumb_media(thumb_url),
                app_info: None,
            }
        }
        MomentPostContent::LiteApp {
            title,
            description,
            url,
            app_id,
            path,
            query,
            thumb_url,
        } => {
            ensure!(!title.trim().is_empty(), "Missing LiteApp title");
            SnsPostContent::LiteApp {
                title,
                description: opt_str(description),
                url: opt_str(url),
                lite_app: SnsLiteAppInfo {
                    app_id,
                    path: opt_str(path),
                    query: opt_str(query),
                    thumb_url: opt_str(thumb_url.clone()),
                    ..Default::default()
                },
                media: thumb_media(thumb_url),
                app_info: None,
            }
        }
        MomentPostContent::ChatbotHistory {
            title,
            summary,
            file_id,
            aes_key,
            md5,
        } => {
            ensure!(!title.trim().is_empty(), "Missing chatbot history title");
            SnsPostContent::ChatbotHistory {
                title,
                description: opt_str(summary.clone()),
                history: SnsChatbotHistory {
                    file_id,
                    aes_key: opt_str(aes_key),
                    md5: opt_str(md5),
                    summary: opt_str(summary),
                    ..Default::default()
                },
            }
        }
        _ => unreachable!(),
    })
}

fn build_post_content(content: MomentPostContent) -> Result<(SnsPostContent, u32)> {
    let mut content_sub_style = 0;
    let built = match content {
        MomentPostContent::Link {
            title,
            description,
            url,
            thumb_url,
            source_name,
        } => {
            ensure!(!title.trim().is_empty(), "Missing link title");
            SnsPostContent::Link {
                title,
                description: opt_str(description),
                url,
                media: thumb_media(thumb_url),
                reader_share: None,
                source_username: String::new(),
                source_nickname: opt_str(source_name),
                public_brand_contact_type: 0,
                app_info: None,
            }
        }
        MomentPostContent::Article {
            title,
            digest,
            url,
            cover_url,
            source_username,
            source_name,
        } => {
            ensure!(!title.trim().is_empty(), "Missing article title");
            let cover = opt_str(cover_url);
            content_sub_style = 1;
            SnsPostContent::Link {
                title,
                description: opt_str(digest.clone()),
                url,
                media: thumb_media((!cover.is_empty()).then(|| cover.clone())),
                reader_share: Some(SnsReaderShare {
                    digest: opt_str(digest),
                    cover: cover.clone(),
                    cover_pic_image_url: cover,
                    ..Default::default()
                }),
                source_username: opt_str(source_username),
                source_nickname: opt_str(source_name),
                public_brand_contact_type: 0,
                app_info: None,
            }
        }
        MomentPostContent::VideoLink {
            title,
            description,
            url,
            thumb_url,
        } => {
            ensure!(!title.trim().is_empty(), "Missing video link title");
            SnsPostContent::VideoLink {
                title,
                description: opt_str(description),
                url,
                media: thumb_media(thumb_url),
                app_info: None,
            }
        }

        MomentPostContent::ChannelsVideo { .. }
        | MomentPostContent::ChannelsMegaVideo { .. }
        | MomentPostContent::ChannelsLive { .. } => build_channels_content(content)?,
        MomentPostContent::Music { .. }
        | MomentPostContent::MusicShare { .. }
        | MomentPostContent::TingListen { .. }
        | MomentPostContent::TingCategory { .. } => build_music_content(content)?,
        MomentPostContent::Note { .. }
        | MomentPostContent::MiniProgram { .. }
        | MomentPostContent::LiteApp { .. }
        | MomentPostContent::ChatbotHistory { .. } => build_other_content(content)?,
    };
    Ok((built, content_sub_style))
}

fn build_post_request(request: MomentPostRequest) -> Result<SnsPostRequest> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    let client_id = match request.client_id {
        Some(id) if !id.trim().is_empty() => id,
        _ => {
            static NEXT_CLIENT_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let seq = NEXT_CLIENT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            format!("sns_{now}_{seq:08x}")
        }
    };
    let with_users = check_users(&request.mentions.unwrap_or_default())?;
    let visibility = match request.visibility.unwrap_or(MomentPostVisibility::Public) {
        MomentPostVisibility::Public => SnsPostVisibility::Public,
        MomentPostVisibility::Private => SnsPostVisibility::Private,
        MomentPostVisibility::Include { users, tag_ids } => SnsPostVisibility::Include {
            users: check_users(&users)?,
            tag_ids,
        },
        MomentPostVisibility::Exclude { users, tag_ids } => SnsPostVisibility::Exclude {
            users: check_users(&users)?,
            tag_ids,
        },
    };
    let location = request
        .location
        .map(|l: MomentPostLocation| SnsPostLocation {
            city: opt_str(l.city),
            poi_name: opt_str(l.name),
            poi_address: opt_str(l.address),
            latitude: l.latitude.unwrap_or(0.0),
            longitude: l.longitude.unwrap_or(0.0),
            country: opt_str(l.country),
            ..Default::default()
        });
    let (content, content_sub_style) = build_post_content(request.content)?;
    Ok(SnsPostRequest {
        username: String::new(),
        caption: opt_str(request.caption),
        content,
        location,
        visibility,
        with_users,
        client_id,
        create_time: now,
        content_sub_style,
        content_desc_scene: 0,
        client_check_data: Vec::new(),
    })
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
