//! Account-owned Official Account (Biz) RPC helpers.

use super::*;
use crate::biz_ext as biz;

impl NativeClient {
    /// Fetch an Official Account's profile, menu buttons, and article list (`bizprofilev2`, CGI 2899).
    pub async fn fetch_biz_profile_v2(
        &self,
        biz_username: &str,
        offset: &[u8],
        page_size: u32,
        session_id: u32,
    ) -> Result<biz::BizProfileReply> {
        let user = biz_username.trim().to_owned();
        let user_out = user.clone();
        let off = offset.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    biz::BIZ_PROFILE_V2_CGI,
                    Cow::Borrowed(biz::BIZ_PROFILE_V2_PATH),
                    biz::encode_biz_profile_v2_request(state, &user, &off, page_size, session_id)?,
                ))
            },
            move |_, raw| biz::decode_biz_profile_v2_response(&raw, &user_out),
        )
        .await
    }

    /// Report a custom menu click on an Official Account (`clickcommand`, CGI 359).
    pub async fn click_biz_menu(
        &self,
        biz_username: &str,
        button_id: u32,
        key: &str,
        click_type: u32,
    ) -> Result<()> {
        let user = biz_username.trim().to_owned();
        let key = key.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    biz::CLICK_COMMAND_CGI,
                    Cow::Borrowed(biz::CLICK_COMMAND_PATH),
                    biz::encode_click_command_request(state, &user, button_id, &key, click_type)?,
                ))
            },
            |_, raw| biz::decode_click_command_response(&raw),
        )
        .await
    }

    /// Query template subscription message settings (`subscribemsg`, CGI 2920).
    pub async fn get_biz_subscribe_msg(
        &self,
        biz_username: &str,
    ) -> Result<biz::SubscribeMsgReply> {
        let user = biz_username.trim().to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    biz::SUBSCRIBE_MSG_CGI,
                    Cow::Borrowed(biz::SUBSCRIBE_MSG_PATH),
                    biz::encode_get_subscribe_msg_request(state, &user)?,
                ))
            },
            |_, raw| biz::decode_subscribe_msg_response(&raw),
        )
        .await
    }

    /// Toggle template subscription message notifications (`subscribemsg`, CGI 2920).
    pub async fn set_biz_subscribe_msg(
        &self,
        biz_username: &str,
        is_open: bool,
    ) -> Result<biz::SubscribeMsgReply> {
        let user = biz_username.trim().to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    biz::SUBSCRIBE_MSG_CGI,
                    Cow::Borrowed(biz::SUBSCRIBE_MSG_PATH),
                    biz::encode_set_subscribe_msg_request(state, &user, is_open)?,
                ))
            },
            move |_, raw| {
                let mut reply = biz::decode_subscribe_msg_response(&raw)?;
                reply.is_open = is_open;
                Ok(reply)
            },
        )
        .await
    }

    /// Fetch recommended Official Account feed cards (`getrecommendfeedsv2`, CGI 4326).
    pub async fn fetch_biz_recommend_feeds_v2(
        &self,
        scene: u32,
        buffer: Option<&[u8]>,
    ) -> Result<biz::BizRecommendFeedPage> {
        let buf = buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    biz::TIMELINE_RECOMMEND_FEEDS_V2_CGI,
                    Cow::Borrowed(biz::TIMELINE_RECOMMEND_FEEDS_V2_PATH),
                    biz::encode_recommend_feeds_v2_request(state, scene, buf.as_deref())?,
                ))
            },
            |_, raw| biz::decode_recommend_feeds_v2_response(&raw),
        )
        .await
    }
}
