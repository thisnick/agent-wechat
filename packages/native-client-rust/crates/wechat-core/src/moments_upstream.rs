//! Moments reads as one upstream operation,
//! [`Upstream::moments`](crate::upstream::Upstream::moments). The native
//! upstream sends them through the account's own client, as the other
//! account requests are sent; a test upstream can answer them itself.
use anyhow::{bail, Result};
use wechat_protocol::moments::{
    SnsObject, SnsPostRequest, TimelinePage, TimelineRequest, UserPage, UserPageRequest,
};
use wechat_protocol::{AccountState, AsyncAccountRequest};

/// One Moments read.
#[derive(Clone)]
pub enum MomentsRequest {
    /// A feed page (CGI 211).
    Timeline(TimelineRequest),
    /// An album page (CGI 212).
    UserPage(UserPageRequest),
    /// One post by its ID (CGI 210).
    ObjectDetail(u64),
    /// Publish one Moments post (CGI 209).
    Post(Box<SnsPostRequest>),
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
    /// The published post returned by the server.
    Post(Box<SnsObject>),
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
            Self::Post(post) => MomentsReply::Post(Box::new(request.moments_post(post).await?)),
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
    pub(crate) fn post(self) -> Result<SnsObject> {
        match self {
            Self::Post(object) => Ok(*object),
            _ => bail!(MISMATCHED),
        }
    }
}

impl crate::Core {
    /// Send one Moments read through the account's upstream.
    pub(crate) fn moments_read(
        &self,
        account: &str,
        state: &mut AccountState,
        request: MomentsRequest,
    ) -> Result<MomentsReply> {
        self.account_upstream(account)?.moments(state, &request)
    }
}
