//! One post read by ID, and how a read tells that a post was deleted.
//!
//! A deleted post can stay stored. When WeChat accepts the deletion of this
//! account's own post, the official client removes only its feed row
//! (`SnsMainTimeLineBreakFlag`). The `SnsTimeLine` row and the album row stay
//! until a later page whose window spans the post drops them, and the client
//! reads its own album's first page right after deleting to start that. Lists
//! read through the feed and album rows, so they never show the post. A read
//! by ID can still find the `SnsTimeLine` row. Such a read returns the post
//! marked deleted ([`Moment::deleted`]), never as a live post, and decides
//! that from evidence already kept:
//!
//! 1. The `moment-deleted:<id>` receipt, written when WeChat accepted this
//!    account's deletion and removed by retention after 30 days. While it is
//!    kept, the post reads as deleted without asking WeChat, which refuses a
//!    lookup of a deleted post: the stored post, or, once a page window
//!    dropped its row (as the album refresh right after the deletion does for
//!    a post the album lists), its ID, author and creation time, which the
//!    receipt keeps. Its text and media are not kept.
//! 2. After the receipt expires, a plain read of this account's own stored
//!    post that neither the feed nor an album lists asks WeChat once
//!    (CGI 210), as a refresh does. A post WeChat returns is stored as the
//!    official client stores it and read as it is. For such a post only, a
//!    refusal with [`DELETED_OWN_POST_CODE`] returns the stored post marked
//!    deleted. Any other error (signed out, unreachable, another refusal),
//!    or no post in the reply, returns the stored post as stored, so the read
//!    still works offline; the same code for any other read (a friend's
//!    post, a listed post, a post not stored, a refresh) keeps its error.
//!    Not being listed alone is no evidence: a post read only by ID is stored
//!    without a list row too.
//! 3. A post WeChat returns with its own `DeleteFlag` set reads as deleted.
//!    The official client ignores that flag: it stores and lists the post like
//!    any other, and so does the profile here. Only this read's answer uses
//!    it.
//!
//! The media of a post known to be deleted are not served.
use super::*;

/// The `BaseResponse` code with which WeChat refused a single-post read
/// (CGI 210) of this account's own post after accepting its deletion. It was
/// observed live once, for one deleted own post; nothing shows what else the
/// code covers, so it marks a post deleted only on the path in the module
/// comment (an own stored post neither list holds) and is reported as
/// `moments_rejected` everywhere else.
const DELETED_OWN_POST_CODE: i32 = -2;

/// What the deletion receipt keeps, as JSON: when the deletion was
/// recorded and the post's creation time, so a read can still answer once
/// the profile drops the post. An older receipt held only the time.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeletionReceipt {
    pub(super) deleted_at: i64,
    #[serde(default)]
    pub(super) create_time: u32,
}

/// The receipt kept once WeChat accepts the deletion of this account's own
/// post. Retention removes it after 30 days.
pub(super) fn deleted_key(id: u64) -> String {
    format!("moment-deleted:{id}")
}

/// A post read by ID and whether it is known to be deleted.
pub(crate) struct ReadMoment {
    pub(crate) post: MomentPost,
    pub(crate) deleted: bool,
}

/// What the profile holds for one post.
struct Stored {
    post: MomentPost,
    /// Listed in the feed or an album.
    listed: bool,
    /// This account's own post.
    own: bool,
}

/// Whether WeChat refused a read of this account's own post as deleted.
fn refused_as_deleted(error: &anyhow::Error) -> bool {
    super::post::moments_refusal(error) == Some(DELETED_OWN_POST_CODE)
}

impl Core {
    /// Whether WeChat accepted this account's deletion of the post within
    /// the last 30 days. For callers already on a read.
    pub(crate) fn has_deletion_receipt(&self, account: &str, id: u64) -> Result<bool> {
        Ok(self.store.runtime(account, &deleted_key(id))?.is_some())
    }

    /// The post's creation time the deletion receipt keeps, 0 when the
    /// receipt doesn't say.
    fn receipt_create_time(&self, account: &str, id: u64) -> Result<u32> {
        let raw = self.store.runtime(account, &deleted_key(id))?;
        Ok(raw
            .and_then(|raw| serde_json::from_slice::<DeletionReceipt>(&raw).ok())
            .map_or(0, |receipt| receipt.create_time))
    }

    /// Whether WeChat accepted this account's deletion of the post within
    /// the last 30 days.
    pub(crate) async fn moment_deleted(self: &Arc<Self>, account: &str, id: u64) -> Result<bool> {
        let owned = account.to_owned();
        self.read(account, move |core| core.has_deletion_receipt(&owned, id))
            .await
    }

    pub(crate) async fn stored_moment(
        self: &Arc<Self>,
        account: &str,
        id: u64,
    ) -> Result<Option<MomentPost>> {
        let a = account.to_owned();
        self.read(account, move |core| {
            Ok(core.profile_reader_owned(&a)?.moment(id)?)
        })
        .await
    }

    async fn stored_with_listing(
        self: &Arc<Self>,
        account: &str,
        id: u64,
    ) -> Result<Option<Stored>> {
        let a = account.to_owned();
        self.read(account, move |core| {
            let reader = core.profile_reader_owned(&a)?;
            let Some(post) = reader.moment(id)? else {
                return Ok(None);
            };
            let own = core.profile_username(&a)?;
            Ok(Some(Stored {
                listed: reader.moment_listed(id)?,
                own: own.as_deref() == Some(post.username.as_str()),
                post,
            }))
        })
        .await
    }

    /// The post a like, comment or other reaction is about: the stored post,
    /// read from the server only when it is not stored. A post this account
    /// deleted (its deletion record) is not found; no other deletion check is
    /// made, so a reaction costs no extra request.
    pub(crate) async fn live_moment_post(
        self: &Arc<Self>,
        account: &str,
        id: u64,
    ) -> Result<MomentPost> {
        ensure!(
            !self.moment_deleted(account, id).await?,
            codes::MOMENT_NOT_FOUND
        );
        if let Some(post) = self.stored_moment(account, id).await? {
            return Ok(post);
        }
        Ok(self.moment_post(account, id, false).await?.post)
    }

    /// The post by ID, read from the server when it is not stored, when
    /// `refresh` asks for it, or when this account's own post is stored but
    /// unlisted; see the module comment for how a deleted post is told.
    pub(crate) async fn moment_post(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        refresh: bool,
    ) -> Result<ReadMoment> {
        if self.moment_deleted(account, id).await? {
            let a = account.to_owned();
            let post = self
                .read(account, move |core| {
                    if let Some(post) = core.profile_reader_owned(&a)?.moment(id)? {
                        return Ok(post);
                    }
                    // A page window dropped the row: what the receipt keeps.
                    Ok(MomentPost {
                        id,
                        username: core.account_state(&a)?.own_username.clone(),
                        create_time: core.receipt_create_time(&a, id)?,
                        ..MomentPost::default()
                    })
                })
                .await?;
            return Ok(ReadMoment {
                post,
                deleted: true,
            });
        }
        // A refresh asks WeChat first; the profile is read only if WeChat
        // refuses the post as deleted.
        let stored = if refresh {
            None
        } else {
            self.stored_with_listing(account, id).await?
        };
        if let Some(stored) = stored.as_ref().filter(|s| s.listed || !s.own) {
            return Ok(ReadMoment {
                post: stored.post.clone(),
                deleted: false,
            });
        }
        match self
            .refresh_moments(account, MomentTimeline::Feed, 0, Some(id))
            .await
        {
            Ok(refreshed) if refreshed.found => Ok(ReadMoment {
                post: self
                    .stored_moment(account, id)
                    .await?
                    .context(codes::MOMENT_NOT_FOUND)?,
                deleted: refreshed.deleted,
            }),
            // The check of a stored post: WeChat's silence is no deletion.
            Ok(_) if stored.is_some() => Ok(ReadMoment {
                post: stored.map(|s| s.post).context(codes::MOMENT_NOT_FOUND)?,
                deleted: false,
            }),
            Ok(_) => bail!(codes::MOMENT_NOT_FOUND),
            Err(error) if refused_as_deleted(&error) => {
                let stored = match stored {
                    Some(stored) => Some(stored),
                    // The refusal is the answer if the profile can't be read.
                    None => self.stored_with_listing(account, id).await.ok().flatten(),
                };
                match stored {
                    // Only for this account's own post that no list holds.
                    Some(stored) if stored.own && !stored.listed => {
                        eprintln!(
                            "[wechat-moments] own unlisted post read refused with service code \
                             {DELETED_OWN_POST_CODE}: deleted"
                        );
                        Ok(ReadMoment {
                            post: stored.post,
                            deleted: true,
                        })
                    }
                    _ => Err(error),
                }
            }
            // The check of a stored post that could not be made (signed out,
            // unreachable, another refusal) leaves it as stored: the read
            // works offline as before.
            Err(error) if stored.is_some() => {
                eprintln!("[wechat-moments] own unlisted post not checked: {error:#}");
                Ok(ReadMoment {
                    post: stored.map(|s| s.post).context(codes::MOMENT_NOT_FOUND)?,
                    deleted: false,
                })
            }
            Err(error) => Err(error),
        }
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
        let read = self.moment_post(account, id, refresh).await?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            let reader = core.profile_reader_owned(&a)?;
            let cards = moments_view::cards(&reader, [(id, &read.post)])?;
            let channels = moments_view::channels_posts(&reader, [(id, &read.post)])?;
            let places = moments_view::place_ids(&reader, [(id, &read.post)])?;
            let files = moments_view::media_files(&reader, [(id, &read.post)])?;
            let mut moment = moments_view::moment(
                &read.post,
                cards.get(&id),
                channels.get(&id),
                files.get(&id),
                places.get(&id).map(String::as_str),
                own.as_deref(),
            );
            moment.deleted = read.deleted;
            moment.pinned = moments_view::pinned(&reader, own.as_deref(), &[id])?.contains(&id);
            Ok(moment)
        })
        .await
    }
}
