use super::*;
use crate::moments::{
    self, MomentPost, MomentsPage, MomentsUserPage, TimelineCursor, UserPageCursor,
};

impl NativeClient {
    /// Fetch one Moments notification batch without committing any sync key.
    /// The host must bind `key` to this account/generation, retain the returned
    /// raw receipt and handle or retain all commands before committing its merged
    /// key. This is separate from chat sync and never automatically drains/retries.
    pub async fn moments_sync_guarded<F>(
        &self,
        key: Vec<u8>,
        before_submit: F,
    ) -> Result<moments::MomentsSyncBatch>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.moments_sync_with_mode_guarded(
            key,
            moments::MomentsSyncWireMode::StandardEmptyKey,
            before_submit,
        )
        .await
    }

    /// Fetch one Moments notification batch with an explicit wire layout.
    pub async fn moments_sync_with_mode_guarded<F>(
        &self,
        key: Vec<u8>,
        mode: moments::MomentsSyncWireMode,
        before_submit: F,
    ) -> Result<moments::MomentsSyncBatch>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        let prior = key.clone();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    214,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnssync"),
                    moments::moments_sync_request_with_mode(state, &key, mode)?,
                ))
            },
            move |_, reply| moments::decode_moments_sync(&reply, &prior),
            before_submit,
        )
        .await
    }
    /// Read one account-owned Moments page through the authenticated async actor.
    pub async fn moments_timeline_guarded<F>(
        &self,
        cursor: TimelineCursor,
        ad_json: String,
        before_submit: F,
    ) -> Result<MomentsPage>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        let prior = cursor.clone();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    211,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnstimeline"),
                    moments::timeline_request(state, &cursor, &ad_json)?,
                ))
            },
            move |state, reply| moments::decode_timeline(&reply, &prior, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Read one account-owned or friend Moments album page (`mmsnsuserpage`, CGI 212).
    pub async fn moments_user_page_guarded<F>(
        &self,
        username: String,
        cursor: UserPageCursor,
        before_submit: F,
    ) -> Result<MomentsUserPage>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        let prior = cursor.clone();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    212,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnsuserpage"),
                    moments::user_page_request(state, &username, &cursor)?,
                ))
            },
            move |state, reply| moments::decode_user_page(&reply, &prior, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Read one exact Moments object; returns `Ok(None)` when the server
    /// reports `Ret == 0` with an absent or zero-ID deleted object.
    pub async fn moments_detail_or_deleted_guarded<F>(
        &self,
        id: u64,
        before_submit: F,
    ) -> Result<Option<MomentPost>>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    210,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnsobjectdetail"),
                    moments::detail_request(state, id)?,
                ))
            },
            move |state, reply| moments::decode_detail_or_deleted(&reply, id, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Read one exact Moments object; validates response target and account scope.
    pub async fn moments_detail_guarded<F>(&self, id: u64, before_submit: F) -> Result<MomentPost>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    210,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnsobjectdetail"),
                    moments::detail_request(state, id)?,
                ))
            },
            move |state, reply| moments::decode_detail(&reply, id, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Submit one frozen ordinary like/comment intent. Transport failures are never replayed.
    #[allow(clippy::too_many_arguments)]
    pub async fn moments_action_guarded<F>(
        &self,
        id: u64,
        publisher: String,
        display: String,
        content: String,
        action_type: u32,
        created_at: u32,
        sequence: u64,
        before_submit: F,
    ) -> Result<MomentPost>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    213,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnscomment"),
                    moments::action_request(
                        state,
                        &moments::MomentAction {
                            object_id: id,
                            publisher: &publisher,
                            own_display_name: &display,
                            content: &content,
                            action_type,
                            created_at,
                            sequence,
                            reply_to: None,
                        },
                    )?,
                ))
            },
            move |state, reply| moments::decode_detail(&reply, id, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Submit one frozen reply to an existing Moments comment. Transport failures are never replayed.
    #[allow(clippy::too_many_arguments)]
    pub async fn moments_reply_comment_guarded<F>(
        &self,
        id: u64,
        publisher: String,
        display: String,
        content: String,
        reply_username: String,
        reply_display_name: String,
        reply_comment_id: i32,
        created_at: u32,
        sequence: u64,
        before_submit: F,
    ) -> Result<MomentPost>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    213,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnscomment"),
                    moments::action_request(
                        state,
                        &moments::MomentAction {
                            object_id: id,
                            publisher: &publisher,
                            own_display_name: &display,
                            content: &content,
                            action_type: 2,
                            created_at,
                            sequence,
                            reply_to: Some(moments::MomentReplyTarget {
                                username: &reply_username,
                                display_name: &reply_display_name,
                                comment_id: reply_comment_id,
                            }),
                        },
                    )?,
                ))
            },
            move |state, reply| moments::decode_detail(&reply, id, &state.own_username),
            before_submit,
        )
        .await
    }
    /// Submit one confirmed deletion of an owned post through the async actor.
    /// The selected object must come from a fresh authenticated detail read;
    /// the encoder rechecks its raw and displayed identities against the actor's
    /// account. The guard runs immediately before the one-shot submission.
    /// A validated operation acknowledgement does not prove a later readback or
    /// authorize local history removal; uncertain transport outcomes are not retried.
    pub async fn moments_delete_own_post_guarded<F>(
        &self,
        selected: MomentPost,
        before_submit: F,
    ) -> Result<()>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    218,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnsobjectop"),
                    moments::delete_own_post_request(state, &selected)?,
                ))
            },
            move |_, reply| moments::decode_operation(&reply),
            before_submit,
        )
        .await
    }

    /// Fetch one normal-domain Moments CDN upload route through CGI 379
    /// (`/cgi-bin/micromsg-bin/getcdndns`), bound to this account's normal CDN
    /// group. Does not fall back to safe field 6 or legacy endpoints.
    pub async fn moments_sns_cdn_config_guarded<F>(
        &self,
        route: crate::media::SnsNormalCdnRoute,
        before_submit: F,
    ) -> Result<crate::media::CdnConfig>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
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
            move |state, reply| crate::media::decode_sns_normal_cdn_config(&reply, state, route),
            before_submit,
        )
        .await
    }

    /// Fetch a fresh normal-domain Moments CDN route (CGI 379 field 5) and
    /// upload one prepared media asset over the client's async `StreamTransport`.
    /// Calls `before_config` before CGI 379 and `before_chunk` before each CDN chunk.
    pub async fn moments_upload_media_guarded<F, G>(
        &self,
        route: crate::media::SnsNormalCdnRoute,
        request: moments::SnsUploadRequest,
        before_config: F,
        before_chunk: G,
    ) -> Result<moments::SnsUploadReceipt>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
        G: FnMut(u64, u64) -> Result<()>,
    {
        let transport = self.require_transport()?.clone();
        let config = self
            .moments_sns_cdn_config_guarded(route, before_config)
            .await?;
        moments::upload_sns_media_async(
            &config,
            &request,
            transport.streams.as_ref(),
            transport.clock.as_ref(),
            before_chunk,
        )
        .await
    }

    /// Submit one frozen Moments post intent through CGI 209
    /// (`/cgi-bin/micromsg-bin/mmsnspost`). Requires a fresh host-supplied
    /// platform report and never replays uncertain transport failures.
    pub async fn moments_post_guarded<F>(
        &self,
        intent: moments::MomentPostIntent,
        before_submit: F,
    ) -> Result<MomentPost>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    209,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnspost"),
                    moments::post_request(state, &intent)?,
                ))
            },
            move |state, reply| moments::decode_post_response(&reply, &state.own_username),
            before_submit,
        )
        .await
    }

    /// Submit unlike or deletion of one caller-authorized own comment; no retries.
    /// The host must recheck the comment author against an authenticated object.
    pub async fn moments_operation_guarded<F>(
        &self,
        id: u64,
        comment: Option<i32>,
        before_submit: F,
    ) -> Result<()>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    218,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/mmsnsobjectop"),
                    moments::operation_request(state, id, comment)?,
                ))
            },
            move |_, reply| moments::decode_operation(&reply),
            before_submit,
        )
        .await
    }
}
