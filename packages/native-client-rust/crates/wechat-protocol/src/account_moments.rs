//! Account-owned Moments requests. The reads (CGI 211, 212, 210) and the sync
//! (CGI 214) can be requested again after a lost reply; a like or comment
//! (CGI 213), a post (CGI 209), an unlike or comment deletion and deleting
//! this account's own post (both CGI 218) are sent once, and a lost reply
//! leaves their outcome unknown.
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
        self.user_page_rpc(request, moments::decode_user_page).await
    }

    /// [`Self::moments_user_page`] together with the pinned posts the reply
    /// carries, which the official client reads from an album's first page.
    pub async fn moments_user_page_with_pinned(
        &self,
        request: &moments::UserPageRequest,
    ) -> Result<(moments::UserPage, moments::PinnedPage)> {
        self.user_page_rpc(request, |raw| {
            Ok((
                moments::decode_user_page(raw)?,
                moments::decode_user_page_pinned(raw)?,
            ))
        })
        .await
    }

    async fn user_page_rpc<T: crate::transport::MaybeSend + 'static>(
        &self,
        request: &moments::UserPageRequest,
        decode: impl FnOnce(&[u8]) -> Result<T> + crate::transport::MaybeSend + 'static,
    ) -> Result<T> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::USER_PAGE_CGI,
                    Cow::Borrowed(moments::USER_PAGE_PATH),
                    moments::user_page_request(state, &request)?,
                ))
            },
            move |_, raw| decode(&raw),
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

    /// Post to Moments, once. Returns the post as the server stored it, with
    /// its ID. A lost or unreadable reply leaves the outcome unknown: the
    /// post may have been created, so it is not sent again.
    pub async fn moments_post(&self, request: &moments::PostRequest) -> Result<moments::SnsObject> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                // A request that can't be built was never sent.
                let body = moments::post_request(state, &request)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((moments::POST_CGI, Cow::Borrowed(moments::POST_PATH), body))
            },
            |_, raw| moments::decode_post(&raw),
        )
        .await
    }

    /// Read the Moments upload routes of a `getcdndns` reply (CGI 379), see
    /// [`moments::decode_sns_cdn_routes`].
    pub async fn moments_cdn_routes(&self) -> Result<moments::SnsCdnRoutes> {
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
            |state, reply| moments::decode_sns_cdn_routes(&reply, state),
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

    /// Unlike a Moments post, delete one of its comments or delete this
    /// account's own post (CGI 218), once. The reply carries no post: the
    /// caller removes the like, comment or post from its copy. A lost reply
    /// leaves the outcome unknown.
    pub async fn moments_object_op(&self, id: u64, op: moments::ObjectOp) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                // A request that can't be built was never sent.
                let body = moments::object_op_request(state, id, op)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    moments::OBJECT_OP_CGI,
                    Cow::Borrowed(moments::OBJECT_OP_PATH),
                    body,
                ))
            },
            |_, raw| moments::decode_object_op(&raw),
        )
        .await
    }

    /// Pin this account's own post to the top of its album, or with `pinned`
    /// false take the pin away (CGI 11969). The reply carries no post: the
    /// caller changes the pin in its copy. Sending it again leaves the same state.
    pub async fn moments_pin(&self, id: u64, pinned: bool) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                // A request that can't be built was never sent.
                let body = moments::pin_request(state, id, pinned)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((moments::PIN_CGI, Cow::Borrowed(moments::PIN_PATH), body))
            },
            |_, raw| moments::decode_pin(&raw),
        )
        .await
    }

    /// Read one page of the posts a person pinned to the top of their album,
    /// the account's own included (CGI 7678). `cursor` is 0 for the first page.
    pub async fn moments_pinned(&self, username: &str, cursor: u64) -> Result<moments::PinnedPage> {
        let username = username.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::PINNED_CGI,
                    Cow::Borrowed(moments::PINNED_PATH),
                    moments::pinned_request(state, &username, cursor)?,
                ))
            },
            |_, raw| moments::decode_pinned(&raw),
        )
        .await
    }

    /// Tell other devices of this account that Moments notices up to
    /// `notification.max_create_time` were read (`statusnotify`, opcode 7).
    pub async fn notify_moment_notices_read(
        &self,
        notification: &crate::MomentNoticesReadNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::status_notify::CGI,
                    Cow::Borrowed(super::super::status_notify::PATH),
                    super::super::status_notify::moment_notices_read_request(state, &notification)?,
                ))
            },
            |_, raw| super::super::status_notify::response(&raw),
        )
        .await
    }
}
