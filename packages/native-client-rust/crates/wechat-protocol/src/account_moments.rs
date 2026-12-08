//! Account-owned Moments requests: the reads (CGI 211, 212 and 210), which
//! can be requested again after a lost reply, and posting (CGI 209) and
//! deleting a post (CGI 218), which are sent once.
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

    /// Post to Moments, once. Returns the post as the server stored it, with
    /// its ID. A lost or unreadable reply leaves the outcome unknown: the
    /// post may have been created, so it is not sent again.
    pub async fn moments_post(&self, request: &moments::PostRequest) -> Result<moments::SnsObject> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::POST_CGI,
                    Cow::Borrowed(moments::POST_PATH),
                    moments::post_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_post(&raw),
        )
        .await
    }

    /// Read the Moments CDN route: the `SnsDnsInfo` group (field 3) of a
    /// `getcdndns` reply (CGI 379), which photo and video uploads use.
    pub async fn moments_cdn_config(&self) -> Result<crate::media::CdnConfig> {
        self.account_single_rpc(
            |state| {
                Ok((
                    379,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getcdndns"),
                    crate::protobuf::bytes(
                        1,
                        &crate::wire::base_request(&state.device, state.uin, 0)?,
                    ),
                ))
            },
            |state, reply| moments::decode_sns_cdn_config(&reply, state),
        )
        .await
    }

    /// Run one post operation, such as deleting this account's own post,
    /// once.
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
