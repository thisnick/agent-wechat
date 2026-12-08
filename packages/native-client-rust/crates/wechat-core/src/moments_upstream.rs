//! Moments requests as one upstream operation,
//! [`Upstream::moments`](crate::upstream::Upstream::moments). The native
//! upstream sends them through the account's own client, as the other
//! account requests are sent; a test upstream can answer them itself.
use anyhow::{bail, Result};
use wechat_protocol::media::CdnConfig;
use wechat_protocol::moments::{
    ObjectOp, PostRequest, SnsObject, TimelinePage, TimelineRequest, UserPage, UserPageRequest,
};
use wechat_protocol::{AccountState, AsyncAccountRequest};

/// One Moments request. The reads can be sent again; a post and a post
/// operation are sent once.
#[derive(Clone)]
pub enum MomentsRequest {
    /// A feed page (CGI 211).
    Timeline(TimelineRequest),
    /// An album page (CGI 212).
    UserPage(UserPageRequest),
    /// One post by its ID (CGI 210).
    ObjectDetail(u64),
    /// Publish a post (CGI 209). Boxed: it carries the post.
    Post(Box<PostRequest>),
    /// A post operation such as deleting this account's own post (CGI 218).
    ObjectOp(u64, ObjectOp),
    /// The Moments CDN route of `getcdndns` (CGI 379), a read.
    CdnConfig,
}

/// The reply to a [`MomentsRequest`], of the same kind.
pub enum MomentsReply {
    /// A feed page.
    Timeline(TimelinePage),
    /// An album page.
    UserPage(UserPage),
    /// The post, or `None` when the server has none with that ID. Boxed:
    /// a post is much larger than a page reply.
    ObjectDetail(Option<Box<SnsObject>>),
    /// The published post as the server stored it.
    Posted(Box<SnsObject>),
    /// The post operation was accepted.
    ObjectOpDone,
    /// The Moments CDN route.
    CdnConfig(Box<CdnConfig>),
}

const MISMATCHED: &str = "Moments upstream answered a different request";

impl MomentsRequest {
    /// Send the read on an account request.
    pub(crate) async fn send(&self, request: &mut AsyncAccountRequest) -> Result<MomentsReply> {
        Ok(match self {
            Self::Timeline(read) => MomentsReply::Timeline(request.moments_timeline(read).await?),
            Self::UserPage(read) => MomentsReply::UserPage(request.moments_user_page(read).await?),
            Self::ObjectDetail(id) => {
                MomentsReply::ObjectDetail(request.moments_object_detail(*id).await?.map(Box::new))
            }
            Self::Post(post) => MomentsReply::Posted(Box::new(request.moments_post(post).await?)),
            Self::ObjectOp(id, op) => {
                request.moments_object_op(*id, *op).await?;
                MomentsReply::ObjectOpDone
            }
            Self::CdnConfig => {
                MomentsReply::CdnConfig(Box::new(request.moments_cdn_config().await?))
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
    pub(crate) fn user_page(self) -> Result<UserPage> {
        match self {
            Self::UserPage(page) => Ok(page),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn object_detail(self) -> Result<Option<SnsObject>> {
        match self {
            Self::ObjectDetail(object) => Ok(object.map(|object| *object)),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn posted(self) -> Result<SnsObject> {
        match self {
            Self::Posted(object) => Ok(*object),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn object_op_done(self) -> Result<()> {
        match self {
            Self::ObjectOpDone => Ok(()),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn cdn_config(self) -> Result<CdnConfig> {
        match self {
            Self::CdnConfig(config) => Ok(*config),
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
