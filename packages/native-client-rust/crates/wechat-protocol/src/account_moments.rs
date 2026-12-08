//! Account-owned Moments reads (CGI 211, 212 and 210). Each is a read; a lost
//! reply can be requested again.
use super::*;
use crate::moments;

impl NativeClient {
    /// Read one page of the account's Moments feed.
    pub async fn moments_timeline(
        &self,
        request: &moments::TimelineRequest,
    ) -> Result<moments::TimelinePage> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::TIMELINE_CGI,
                    Cow::Borrowed(moments::TIMELINE_PATH),
                    moments::timeline_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_timeline(&raw),
        )
        .await
    }

    /// Read one page of one person's Moments album, the account's own included.
    pub async fn moments_user_page(
        &self,
        request: &moments::UserPageRequest,
    ) -> Result<moments::UserPage> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::USER_PAGE_CGI,
                    Cow::Borrowed(moments::USER_PAGE_PATH),
                    moments::user_page_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_user_page(&raw),
        )
        .await
    }

    /// Read one Moments post. `None` when the server returns no post for the ID.
    pub async fn moments_object_detail(&self, id: u64) -> Result<Option<moments::SnsObject>> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::OBJECT_DETAIL_CGI,
                    Cow::Borrowed(moments::OBJECT_DETAIL_PATH),
                    moments::object_detail_request(state, id)?,
                ))
            },
            move |_, raw| moments::decode_object_detail(&raw, id),
        )
        .await
    }

    /// Submit one like, comment, or reply on a Moments post (`mmsnscomment`).
    pub async fn moments_action(
        &self,
        request: &moments::MomentActionRequest,
    ) -> Result<Option<moments::SnsObject>> {
        let request = request.clone();
        let id = request.object_id;
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::COMMENT_CGI,
                    Cow::Borrowed(moments::COMMENT_PATH),
                    moments::action_request(state, &request.as_action())?,
                ))
            },
            move |_, raw| moments::decode_comment_response(&raw, id),
        )
        .await
    }

    /// Delete one own Moments post (`mmsnsobjectop` type 1).
    pub async fn moments_delete_own_post(&self, selected: &moments::SnsObject) -> Result<()> {
        let selected = selected.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::OBJECT_OP_CGI,
                    Cow::Borrowed(moments::OBJECT_OP_PATH),
                    moments::delete_own_post_request(state, &selected)?,
                ))
            },
            |_, raw| moments::decode_operation(&raw),
        )
        .await
    }

    /// Unlike (`comment_id: None`) or delete own comment (`comment_id: Some(id)`) on a Moments post.
    pub async fn moments_operation(&self, id: u64, comment_id: Option<i32>) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::OBJECT_OP_CGI,
                    Cow::Borrowed(moments::OBJECT_OP_PATH),
                    moments::operation_request(state, id, comment_id)?,
                ))
            },
            |_, raw| moments::decode_operation(&raw),
        )
        .await
    }

    /// Read one batch of Moments sync notifications and object updates (`mmsnssync`).
    pub async fn moments_sync(&self, key: &[u8]) -> Result<moments::MomentsSyncBatch> {
        self.moments_sync_with_mode(key, moments::MomentsSyncWireMode::default())
            .await
    }

    /// Read one batch of Moments sync notifications with an explicit wire layout.
    pub async fn moments_sync_with_mode(
        &self,
        key: &[u8],
        mode: moments::MomentsSyncWireMode,
    ) -> Result<moments::MomentsSyncBatch> {
        let prior = key.to_vec();
        let request_key = prior.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::SYNC_CGI,
                    Cow::Borrowed(moments::SYNC_PATH),
                    moments::moments_sync_request_with_mode(state, &request_key, mode)?,
                ))
            },
            move |_, raw| moments::decode_moments_sync(&raw, &prior),
        )
        .await
    }
}
