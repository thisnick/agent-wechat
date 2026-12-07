//! Moments: the account's feed, one person's album, one post and their photos
//! and videos. Pages and posts are read from the server into the official
//! `sns/sns.db`, and media into the profile's Moments cache, then served from
//! there, as the official Linux client does.
//!
//! A page request without `before` reads the first page from the server. With
//! `before`, rows are served from the profile while they continue (break flag
//! 0); the server is asked for the posts below `before` when that row is not
//! stored or marks a gap. Each read is one request and safe to repeat; a write
//! is one `sns.db` transaction derived wholly from the reply, so an
//! interrupted write is recovered by reading again and no sidecar journal is
//! kept.
use crate::account_network::AccountNetworkPermit;
use crate::moments_types::{Moment, MomentPage};
use crate::{moments_view, Core};
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentMediaVariant, MomentPost, MomentTimeline, ProfileError, StagedMoment};
use wechat_protocol::moments::{
    SnsMediaKind, SnsMediaSource, SnsObject, TimelineRequest, UserPageRequest,
};
use wechat_protocol::AccountState;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const MAX_REMEMBERED_ALBUMS: usize = 256;
/// The durable intent named for Moments profile writes: each is one
/// transaction derived from a server reply, repeated by reading again.
const INTENT: &str = "moments-read";
/// Field 8 of the feed request. The official client sets it from its network
/// state; this value is to be confirmed against the live service.
const NETWORK_TYPE: u32 = 1;

/// What the official client keeps in memory between Moments requests: the
/// first-page hashes, and the feed's session buffer. The client also keeps
/// the session in its account settings; here it lives only as long as the
/// daemon.
#[derive(Default)]
pub(crate) struct MomentsMemory {
    accounts: BTreeMap<String, AccountMoments>,
}

#[derive(Default, Clone)]
struct AccountMoments {
    feed_md5: String,
    session: Vec<u8>,
    albums: BTreeMap<String, String>,
}

/// One page request, checked.
pub struct MomentQuery {
    timeline: MomentTimeline,
    before: Option<u64>,
    limit: usize,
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
        })
    }
}

/// A post ID: a nonzero unsigned 64-bit number written in decimal.
fn parse_id(value: &str) -> Result<u64> {
    let id = (value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse::<u64>().ok())
        .flatten()
        .filter(|id| *id != 0);
    id.context(codes::INVALID_MOMENTS_REQUEST)
}

/// A rejection from the Moments service, raised with its own code.
fn rejected(error: anyhow::Error) -> anyhow::Error {
    if error
        .downcast_ref::<wechat_protocol::ServiceRejected>()
        .is_some_and(|e| matches!(e.service, wechat_protocol::Service::Moments))
    {
        error.context(codes::MOMENTS_REJECTED)
    } else {
        error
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
        }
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

    /// Request one page; `None` when the server says the first page has not
    /// changed since the hash sent with it.
    fn fetch_moments_page(
        &self,
        account: &str,
        state: &mut AccountState,
        timeline: &MomentTimeline,
        anchor: u64,
    ) -> Result<Option<Vec<SnsObject>>> {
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
                    .native_request(account, state, async |r| r.moments_timeline(&request).await)
                    .map_err(rejected)?;
                let unchanged = anchor == 0
                    && page.objects.is_empty()
                    && !request.first_page_md5.is_empty()
                    && page.first_page_md5 == request.first_page_md5;
                self.remember_moments(account, |m| {
                    if anchor == 0 {
                        m.feed_md5 = page.first_page_md5.clone();
                    }
                    if let Some(session) = &page.session {
                        m.session = session.clone();
                    }
                });
                Ok((!unchanged).then_some(page.objects))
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
                let page = self
                    .native_request(account, state, async |r| {
                        r.moments_user_page(&request).await
                    })
                    .map_err(rejected)?;
                let unchanged = anchor == 0
                    && page.objects.is_empty()
                    && !sent.is_empty()
                    && page.first_page_md5 == sent;
                if anchor == 0 {
                    self.remember_moments(account, |m| {
                        m.albums.insert(author.clone(), page.first_page_md5.clone());
                    });
                }
                Ok((!unchanged).then_some(page.objects))
            }
        }
    }

    /// Prepare rows for server objects. An object whose post XML cannot be
    /// read is left out of the page.
    fn stage_moments(&self, account: &str, own: &str, objects: &[SnsObject]) -> Vec<StagedMoment> {
        let reader = self.profile_reader_owned(account).ok();
        let mut friends: BTreeMap<String, bool> = BTreeMap::new();
        let mut rows = Vec::with_capacity(objects.len());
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
            if let Ok(row) = wechat_profile::stage_moment(&moments_view::object_input(object), fan)
            {
                rows.push(row);
            }
        }
        rows
    }

    /// Read one page (or one post, with `detail`) from the server and store it.
    async fn refresh_moments(
        self: &Arc<Self>,
        account: &str,
        timeline: MomentTimeline,
        anchor: u64,
        detail: Option<u64>,
    ) -> Result<bool> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || -> Result<bool> {
            let mut permit = AccountNetworkPermit {
                guard: Some(guard),
                runtime,
            };
            let mut state = core.account_state(&account)?;
            ensure!(
                core.upstream.uses_account_owner(),
                codes::UNSUPPORTED_SIMULATOR_OPERATION
            );
            // Refuse a profile this daemon may not write before asking WeChat.
            core.write_options(&account, INTENT)?;
            core.ensure_moments_database(&account, &state)?;
            let own = state.own_username.clone();
            let fetched = permit.transfer(&core, &account, || match detail {
                Some(id) => core
                    .native_request(&account, &mut state, async |r| {
                        r.moments_object_detail(id).await
                    })
                    .map_err(rejected)
                    .map(|object| Some(object.into_iter().collect::<Vec<_>>())),
                None => core.fetch_moments_page(&account, &mut state, &timeline, anchor),
            })?;
            // The account may have signed out while the request was out.
            core.account_state(&account)?;
            let Some(objects) = fetched else {
                return Ok(true);
            };
            let rows = core.stage_moments(&account, &own, &objects);
            let (location, keys) = core.profile_location_keys(&account)?;
            let options = core.write_options(&account, INTENT)?;
            match detail {
                Some(_) => {
                    let Some(row) = rows.first() else {
                        return Ok(false);
                    };
                    wechat_profile::apply_moment(&location, &keys, row, &options)?;
                }
                // Posts none of which could be read are not an empty page:
                // writing none would remove the stored rows below the anchor.
                None if rows.is_empty() && !objects.is_empty() => {}
                None => wechat_profile::apply_moments_page(
                    &location, &keys, &timeline, anchor, &rows, &options,
                )?,
            }
            Ok(!objects.is_empty())
        })
        .await
        .context("account worker stopped")?
    }

    /// One page of the feed (no author) or an album, newest first.
    pub async fn moments_page(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        let MomentQuery {
            timeline,
            before,
            limit,
        } = query;
        let fetch = match before {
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
            let found = self
                .refresh_moments(account, timeline.clone(), before.unwrap_or(0), None)
                .await?;
            if before.is_some() && !found {
                return Ok(MomentPage {
                    items: vec![],
                    next: None,
                });
            }
        }
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            let rows = core
                .profile_reader_owned(&a)?
                .moments(&timeline, before, limit)?;
            let full = rows.len() == limit;
            let mut items = Vec::new();
            let mut last = None;
            for row in rows {
                if let Some(post) = &row.post {
                    items.push(moments_view::moment(post, own.as_deref()));
                }
                let gap = row.break_flag != 0;
                last = Some((row.tid, gap));
                if gap {
                    break;
                }
            }
            let next = match last {
                Some((tid, gap)) if gap || full => Some(tid.to_string()),
                _ => None,
            };
            Ok(MomentPage { items, next })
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
    async fn moment_post(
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
        let id = parse_id(id)?;
        let post = self.moment_post(account, id, refresh).await?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            Ok(moments_view::moment(&post, own.as_deref()))
        })
        .await
    }

    /// The content of one photo or video of a post, or its thumbnail with
    /// `thumb`: from the profile's cache when present, otherwise downloaded,
    /// decrypted and cached first. Never starts an upload.
    pub async fn moment_media(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        thumb: bool,
    ) -> Result<wechat_profile::CachedBytes> {
        let id = parse_id(id)?;
        let post = self.moment_post(account, id, false).await?;
        let media = post
            .media
            .get(index)
            .cloned()
            .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        let video = media.kind == 6;
        let variant = match (thumb, video) {
            (true, _) => MomentMediaVariant::Thumb,
            (false, true) => MomentMediaVariant::Video,
            (false, false) => MomentMediaVariant::Full,
        };
        let a = account.to_owned();
        let cached_post = post.clone();
        let cached = self
            .read(account, move |core| {
                match core
                    .profile_reader_owned(&a)?
                    .moment_media(&cached_post, index, variant)
                {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(ProfileError::NotCached | ProfileError::ImageKeyUnavailable) => Ok(None),
                    Err(error) => Err(error.into()),
                }
            })
            .await?;
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let address = if thumb {
            media.thumbs.first()
        } else {
            media.url.as_ref()
        }
        .filter(|u| !u.url.is_empty())
        .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        let source = SnsMediaSource {
            kind: if variant == MomentMediaVariant::Video {
                SnsMediaKind::Video
            } else {
                SnsMediaKind::Image
            },
            url: address.url.clone(),
            key: address.key,
            enc_idx: address.enc_idx,
            token: address.token.clone(),
            enc_key: (media.enc == 1).then_some(media.enc_key),
            // The address MD5 is the plain file's for videos; for photos it
            // is not established, so it is not checked.
            md5: (variant == MomentMediaVariant::Video && !address.md5.is_empty())
                .then(|| address.md5.clone()),
        };
        crate::upstream::require_native(self.upstream.kind())?;
        let _permit = self.download_permit(account).await?;
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let bytes = wechat_protocol::moments::download_sns_media_async(&source, &*http).await?;
        let media_type = if variant == MomentMediaVariant::Video {
            "video/mp4".to_owned()
        } else {
            wechat_media::inspect_image(&bytes)
                .map(|i| i.content_type)
                .unwrap_or_else(|_| "application/octet-stream".into())
        };
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let a = account.to_owned();
        let plain = bytes.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _guard = guard;
            let (location, keys) = core.profile_location_keys(&a)?;
            if keys.image_dat.is_none() && variant != MomentMediaVariant::Video {
                // Without the image key a photo cannot be cached in the
                // official format; it is served without caching.
                return Ok(());
            }
            let options = core.write_options(&a, INTENT)?;
            wechat_profile::apply_moment_media(
                &location, &keys, &post, index, variant, &plain, &options,
            )?;
            Ok(())
        })
        .await
        .context("account worker stopped")??;
        use sha2::Digest;
        Ok(wechat_profile::CachedBytes {
            media_type,
            sha256: format!("{:x}", sha2::Sha256::digest(&bytes)),
            bytes,
            source_database: "download".into(),
            source_table: "moments".into(),
        })
    }
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
