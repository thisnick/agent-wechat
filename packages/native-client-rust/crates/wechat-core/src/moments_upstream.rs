//! Moments requests as one upstream operation,
//! [`Upstream::moments`](crate::upstream::Upstream::moments): the reads, the
//! Moments sync, liking, commenting, unliking and deleting a comment, and
//! posting, pinning and deleting this account's own post. The native upstream sends
//! them through the account's own client, as the other account requests are
//! sent; a test upstream can answer them itself.
use anyhow::{bail, Result};
use wechat_protocol::moments::{
    CommentRequest, ObjectOp, PinnedPage, PostRequest, SnsObject, SyncReply, TimelinePage,
    TimelineRequest, UserPage, UserPageRequest,
};
use wechat_protocol::{AccountState, AsyncAccountRequest};

/// One Moments request. The reads and the sync can be sent again; the others
/// are sent once.
#[derive(Clone)]
pub enum MomentsRequest {
    /// A feed page (CGI 211).
    Timeline(TimelineRequest),
    /// An album page (CGI 212).
    UserPage(UserPageRequest),
    /// One post by its ID (CGI 210).
    ObjectDetail(u64),
    /// One Moments sync with the account's sync key (CGI 214).
    Sync(Vec<u8>),
    /// A like or comment, sent once (CGI 213).
    Comment(CommentRequest),
    /// An unlike, a comment deletion, or deleting this account's own post,
    /// on the post with this ID, sent once (CGI 218).
    ObjectOp(u64, ObjectOp),
    /// Pin this account's own post with this ID, or with `false` take its pin
    /// away (CGI 11969).
    Pin(u64, bool),
    /// One page of the posts this WeChat ID pinned, from this cursor (CGI
    /// 7678).
    PinnedPosts(String, u64),
    /// Publish a post, once (CGI 209). Boxed: it carries the post.
    Post(Box<PostRequest>),
    /// The Moments upload routes of `getcdndns` (CGI 379), a read.
    CdnRoutes,
}

/// The reply to a [`MomentsRequest`], of the same kind.
pub enum MomentsReply {
    /// A feed page.
    Timeline(TimelinePage),
    /// An album page,
    /// with the pinned posts it carried.
    UserPage(UserPage, PinnedPage),
    /// The post, or `None` when the server has none with that ID. Boxed:
    /// a post is much larger than a page reply.
    ObjectDetail(Option<Box<SnsObject>>),
    /// The sync reply.
    Sync(SyncReply),
    /// The post as the server now has it, or `None` when the reply has none.
    Comment(Option<Box<SnsObject>>),
    /// The post operation (an unlike, a comment deletion or a post deletion)
    /// was accepted.
    ObjectOp,
    /// The pin was set or taken away.
    Pinned,
    /// A page of pinned posts.
    PinnedPosts(PinnedPage),
    /// The published post as the server stored it.
    Posted(Box<SnsObject>),
    /// The Moments upload routes.
    CdnRoutes(Box<wechat_protocol::moments::SnsCdnRoutes>),
}

const MISMATCHED: &str = "Moments upstream answered a different request";

impl MomentsRequest {
    /// Send the read on an account request.
    pub(crate) async fn send(&self, request: &mut AsyncAccountRequest) -> Result<MomentsReply> {
        Ok(match self {
            Self::Timeline(read) => MomentsReply::Timeline(request.moments_timeline(read).await?),
            Self::UserPage(read) => {
                let (page, pinned) = request.moments_user_page_with_pinned(read).await?;
                MomentsReply::UserPage(page, pinned)
            }
            Self::ObjectDetail(id) => {
                MomentsReply::ObjectDetail(request.moments_object_detail(*id).await?.map(Box::new))
            }
            Self::Sync(key) => MomentsReply::Sync(request.moments_sync(key).await?),
            Self::Comment(comment) => {
                MomentsReply::Comment(request.moments_comment(comment).await?.map(Box::new))
            }
            Self::ObjectOp(id, op) => {
                request.moments_object_op(*id, *op).await?;
                MomentsReply::ObjectOp
            }
            Self::Pin(id, pinned) => {
                request.moments_pin(*id, *pinned).await?;
                MomentsReply::Pinned
            }
            Self::PinnedPosts(username, cursor) => {
                MomentsReply::PinnedPosts(request.moments_pinned(username, *cursor).await?)
            }
            Self::Post(post) => MomentsReply::Posted(Box::new(request.moments_post(post).await?)),
            Self::CdnRoutes => {
                MomentsReply::CdnRoutes(Box::new(request.moments_cdn_routes().await?))
            }
        })
    }
}

impl MomentsReply {
    pub(crate) fn timeline(self) -> Result<TimelinePage> {
        match self {
            Self::Timeline(page) => Ok(page),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn user_page(self) -> Result<(UserPage, PinnedPage)> {
        match self {
            Self::UserPage(page, pinned) => Ok((page, pinned)),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn object_detail(self) -> Result<Option<SnsObject>> {
        match self {
            Self::ObjectDetail(object) => Ok(object.map(|object| *object)),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn sync(self) -> Result<SyncReply> {
        match self {
            Self::Sync(reply) => Ok(reply),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn comment(self) -> Result<Option<SnsObject>> {
        match self {
            Self::Comment(object) => Ok(object.map(|object| *object)),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn object_op(self) -> Result<()> {
        match self {
            Self::ObjectOp => Ok(()),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn pinned(self) -> Result<()> {
        match self {
            Self::Pinned => Ok(()),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn pinned_posts(self) -> Result<PinnedPage> {
        match self {
            Self::PinnedPosts(page) => Ok(page),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn posted(self) -> Result<SnsObject> {
        match self {
            Self::Posted(object) => Ok(*object),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn cdn_routes(self) -> Result<wechat_protocol::moments::SnsCdnRoutes> {
        match self {
            Self::CdnRoutes(routes) => Ok(*routes),
            _ => bail!(MISMATCHED),
        }
    }
}

impl crate::Core {
    /// Send one Moments request through the account's upstream.
    pub(crate) fn moments_read(
        &self,
        account: &str,
        state: &mut AccountState,
        request: MomentsRequest,
    ) -> Result<MomentsReply> {
        self.account_upstream(account)?.moments(state, &request)
    }
}
