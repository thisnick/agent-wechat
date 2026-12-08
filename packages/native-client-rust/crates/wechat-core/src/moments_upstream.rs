//! How `wechat-core` talks to WeChat for Moments reads and interactions.
use anyhow::{bail, Result};
use wechat_protocol::moments::{
    self, SnsObject, TimelinePage, TimelineRequest, UserPage, UserPageRequest,
};
use wechat_protocol::AccountState;
use wechat_protocol::AsyncAccountRequest;

/// One Moments read or interaction request.
#[derive(Clone)]
pub enum MomentsRequest {
    /// A feed page (CGI 211).
    Timeline(TimelineRequest),
    /// An album page (CGI 212).
    UserPage(UserPageRequest),
    /// One post by its ID (CGI 210).
    ObjectDetail(u64),
    /// One like, comment, or reply (CGI 213).
    Action(moments::MomentActionRequest),
    /// Delete one own post (CGI 218 type 1).
    DeleteOwnPost(Box<SnsObject>),
    /// Unlike (`comment_id: None`) or delete own comment (`comment_id: Some(id)`) (CGI 218).
    Operation {
        /// Target post ID.
        id: u64,
        /// Comment ID to delete, or `None` to unlike.
        comment_id: Option<i32>,
    },
    /// Read one batch of Moments sync notifications and updates (CGI 214).
    Sync(Vec<u8>),
}

/// The reply to a [`MomentsRequest`], of the same kind.
pub enum MomentsReply {
    /// A feed page.
    Timeline(TimelinePage),
    /// One person's album page.
    UserPage(UserPage),
    /// The post, or `None` when the server has none with that ID. Boxed:
    /// a post is much larger than a page reply.
    ObjectDetail(Option<Box<SnsObject>>),
    /// Updated post returned by `mmsnscomment`, if present.
    Action(Option<Box<SnsObject>>),
    /// Acknowledgement of `mmsnsobjectop`.
    Operation,
    /// One batch of Moments sync commands and cursor delta.
    Sync(Box<moments::MomentsSyncBatch>),
}

const MISMATCHED: &str = "Moments upstream answered a different request";

impl MomentsRequest {
    /// Send the request on an account request.
    pub(crate) async fn send(&self, request: &mut AsyncAccountRequest) -> Result<MomentsReply> {
        Ok(match self {
            Self::Timeline(read) => MomentsReply::Timeline(request.moments_timeline(read).await?),
            Self::UserPage(read) => MomentsReply::UserPage(request.moments_user_page(read).await?),
            Self::ObjectDetail(id) => {
                MomentsReply::ObjectDetail(request.moments_object_detail(*id).await?.map(Box::new))
            }
            Self::Action(action) => {
                MomentsReply::Action(request.moments_action(action).await?.map(Box::new))
            }
            Self::DeleteOwnPost(selected) => {
                request.moments_delete_own_post(selected).await?;
                MomentsReply::Operation
            }
            Self::Operation { id, comment_id } => {
                request.moments_operation(*id, *comment_id).await?;
                MomentsReply::Operation
            }
            Self::Sync(cursor) => MomentsReply::Sync(Box::new(request.moments_sync(cursor).await?)),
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
    pub(crate) fn action_object(self) -> Result<Option<SnsObject>> {
        match self {
            Self::Action(object) => Ok(object.map(|object| *object)),
            _ => bail!(MISMATCHED),
        }
    }
    pub(crate) fn sync_batch(self) -> Result<moments::MomentsSyncBatch> {
        match self {
            Self::Sync(batch) => Ok(*batch),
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
