//! Account-owned Moments requests. The reads (CGI 211, 212, 210) and the sync
//! (CGI 214) can be requested again after a lost reply; a like or comment
//! (CGI 213) and an unlike or comment deletion (CGI 218) are sent once, and a
//! lost reply leaves their outcome unknown.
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

    /// Run one Moments sync with the account's sync key `key` (the key NewSync
    /// uses). The reply's key is returned for the caller to merge into its
    /// stored key; nothing is stored here.
    pub async fn moments_sync(&self, key: &[u8]) -> Result<moments::SyncReply> {
        let key = key.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::SYNC_CGI,
                    Cow::Borrowed(moments::SYNC_PATH),
                    moments::sync_request(state, &key)?,
                ))
            },
            |_, raw| moments::decode_sync(&raw),
        )
        .await
    }

    /// Like or comment on a Moments post, once. Returns the post as the server
    /// now has it, or `None` when the reply carries none.
    pub async fn moments_comment(
        &self,
        request: &moments::CommentRequest,
    ) -> Result<Option<moments::SnsObject>> {
        let request = request.clone();
        let id = request.id;
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::COMMENT_CGI,
                    Cow::Borrowed(moments::COMMENT_PATH),
                    moments::comment_request(state, &request)?,
                ))
            },
            move |_, raw| moments::decode_comment(&raw, id),
        )
        .await
    }

    /// Unlike a Moments post or delete one of its comments, once. The reply
    /// carries no post: the caller removes the like or comment from its copy.
    pub async fn moments_object_op(&self, id: u64, op: moments::ObjectOp) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::OBJECT_OP_CGI,
                    Cow::Borrowed(moments::OBJECT_OP_PATH),
                    moments::object_op_request(state, id, op)?,
                ))
            },
            |_, raw| moments::decode_object_op(&raw),
        )
        .await
    }
}
