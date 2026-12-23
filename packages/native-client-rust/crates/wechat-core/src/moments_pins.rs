//! Pinning this account's own posts to the top of its album (CGI 11969) and
//! reading which posts a person pinned, from an album's first page (CGI 212)
//! or the pinned-posts request (CGI 7678).
//!
//! The profile holds a pin where the official client keeps it: `isTop` in the
//! stored post, and the album's list of pinned posts in `sns.db`. The reply to
//! a pin carries no post, so the stored post is changed once WeChat accepted
//! it, as the official client does; nothing is read again.
use super::*;
use crate::SessionFence;

/// Most requests one read of a pinned list sends. A longer list is stored as
/// far as it was read.
const MAX_REQUESTS: usize = 20;

/// A person's pinned posts as WeChat gave them.
pub(super) struct PinnedPosts {
    pub(super) objects: Vec<SnsObject>,
    /// Posts that could not be decoded.
    pub(super) skipped: Vec<SkippedObject>,
    /// Whether these are all of them.
    pub(super) complete: bool,
}

impl Core {
    /// Pin this account's own post by its decimal ID to the top of its album,
    /// or with `pinned` false take its pin away. The request is sent whatever
    /// the stored post holds, as another device may have changed it; repeating
    /// it leaves the same state.
    pub async fn pin_moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        pinned: bool,
    ) -> Result<Moment> {
        let id = parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        async {
            let post = self.live_moment_post(account, id).await?;
            let (own, _) = self.moments_self(account).await?;
            ensure!(post.username == own, codes::MOMENT_NOT_OWN);
            self.moments_exchange(
                account,
                move |core, account, state, _| {
                    core.moments_read(account, state, MomentsRequest::Pin(id, pinned))
                        .and_then(MomentsReply::pinned)
                        .map_err(failed("pin"))
                },
                move |core, account, state, ()| {
                    core.store_pin(account, &state.own_username, id, pinned)
                },
            )
            .await?;
            self.stored_moment_payload(account, id).await
        }
        .await
        .map_err(coded)
    }

    /// Store a pin WeChat accepted, or its removal. The caller holds the
    /// account.
    fn store_pin(&self, account: &str, own: &str, id: u64, pinned: bool) -> Result<()> {
        if pinned {
            // The next read of the own album must not be answered with
            // "unchanged": it brings the pinned list.
            self.remember_moments(account, |m| {
                m.albums.remove(own);
            });
        }
        let row = match self.profile_reader_owned(account)?.moment_content(id)? {
            Some(content) => wechat_profile::stage_moment_pin(&content, pinned)?,
            None => None,
        };
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        let post = (own, id);
        wechat_profile::apply_moment_pin(&location, &keys, post, row.as_ref(), pinned, &options)?;
        Ok(())
    }

    /// Store a person's pinned posts. When one of them could not be read and
    /// has no ID, the list is only added to: that post cannot be told apart
    /// from one no longer pinned. Returns whether every post was stored.
    pub(super) fn store_pinned(
        &self,
        account: &str,
        own: &str,
        author: &str,
        pinned: &PinnedPosts,
    ) -> Result<bool> {
        log_skipped("pinned", &pinned.skipped);
        let (rows, failed) =
            self.stage_moments(account, own, "pinned", &pinned.objects, &pinned.skipped);
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        let list = MomentTimeline::pinned(author);
        if pinned.skipped.iter().any(|post| post.id.is_none()) {
            wechat_profile::apply_moments_page_keeping_window(
                &location, &keys, &list, 0, &rows, &options,
            )?;
            return Ok(false);
        }
        wechat_profile::apply_pinned_moments(
            &location,
            &keys,
            author,
            &rows,
            pinned.complete,
            &options,
        )?;
        Ok(failed == 0 && pinned.skipped.is_empty())
    }

    /// Read every pinned post of `author` from WeChat.
    fn fetch_pinned(
        &self,
        account: &str,
        state: &mut AccountState,
        fence: &SessionFence,
        author: &str,
    ) -> Result<PinnedPosts> {
        let mut pinned = PinnedPosts {
            objects: Vec::new(),
            skipped: Vec::new(),
            complete: false,
        };
        let mut cursor = 0;
        for request in 0..MAX_REQUESTS {
            if request > 0 {
                // A session that ended meanwhile sends nothing more.
                self.session_state(account, fence)?;
            }
            let request = MomentsRequest::PinnedPosts(author.to_owned(), cursor);
            let page = self
                .moments_read(account, state, request)
                .and_then(MomentsReply::pinned_posts)
                .map_err(failed("pinned-posts"))?;
            pinned.objects.extend(page.objects);
            pinned.skipped.extend(page.skipped);
            // A page that goes on is read to its end before the next one.
            let next = if page.continue_id != 0 {
                page.continue_id
            } else {
                page.next
            };
            if next == 0 {
                pinned.complete = true;
                break;
            }
            if next == cursor {
                break;
            }
            cursor = next;
        }
        Ok(pinned)
    }

    /// One page of the posts an album's author pinned, newest first. The first
    /// page, or a refresh, reads the whole list from WeChat and stores it;
    /// later pages come from the profile.
    pub(super) async fn pinned_page(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        let MomentQuery {
            timeline: MomentTimeline::Album(author),
            before,
            limit,
            refresh,
            ..
        } = query
        else {
            bail!(codes::INVALID_MOMENTS_REQUEST);
        };
        if refresh || before.is_none() {
            let (asked, kept) = (author.clone(), author.clone());
            self.moments_exchange(
                account,
                move |core, account, state, fence| core.fetch_pinned(account, state, fence, &asked),
                move |core, account, state, pinned| {
                    core.ensure_moments_database(account, state)?;
                    core.store_pinned(account, &state.own_username, &kept, &pinned)
                },
            )
            .await?;
        }
        let list = MomentTimeline::pinned(&author);
        let a = account.to_owned();
        self.read(account, move |core| {
            // Only a first page asks WeChat, and for the whole list, so what is
            // stored below a gap is the list as far as it is known.
            let mut page = page::stored_page(core, &a, &list, before, limit, None, true)?;
            for post in &mut page.items {
                post.pinned = true;
            }
            if let Some(next) = &page.next {
                let below = Some(parse_id(next)?);
                let rest = core
                    .profile_reader_owned(&a)?
                    .stored_moments(&list, below, 1)?;
                page.next = page.next.filter(|_| !rest.is_empty());
            }
            Ok(page)
        })
        .await
    }
}
