//! Account-owned Ting (听一听) and BizListen RPC helpers.

use super::*;
use crate::ting;

impl NativeClient {
    /// Resolve playback info for a Ting item (`listenplay`, CGI 9409).
    pub async fn fetch_ting_play_info(&self, listen_id: &str) -> Result<ting::TingPlayInfo> {
        let lid = listen_id.to_owned();
        let lid_dec = lid.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_PLAY_CGI,
                    Cow::Borrowed(ting::TING_PLAY_PATH),
                    ting::encode_ting_play_request(state, &lid)?,
                ))
            },
            move |_, raw| ting::decode_ting_play_response(&raw, &lid_dec),
        )
        .await
    }

    /// Fetch lyrics for a Ting track (`listengetlyric`, CGI 5950).
    pub async fn fetch_ting_lyric(&self, listen_id: &str) -> Result<ting::TingLyricReply> {
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_LYRIC_CGI,
                    Cow::Borrowed(ting::TING_LYRIC_PATH),
                    ting::encode_ting_lyric_request(state, &lid)?,
                ))
            },
            |_, raw| ting::decode_ting_lyric_response(&raw),
        )
        .await
    }

    /// Fetch comments for a Ting item (`listencommentinfo`, CGI 8141).
    pub async fn fetch_ting_comments(&self, listen_id: &str) -> Result<ting::TingCommentsReply> {
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_COMMENT_INFO_CGI,
                    Cow::Borrowed(ting::TING_COMMENT_INFO_PATH),
                    ting::encode_ting_comment_info_request(state, &lid)?,
                ))
            },
            |_, raw| ting::decode_ting_comment_info_response(&raw),
        )
        .await
    }

    /// Fetch Ting search suggestions (`listensearchsug`, CGI 8355).
    pub async fn fetch_ting_search_sug(
        &self,
        query: &str,
        search_type: u32,
        request_id: &str,
    ) -> Result<Vec<String>> {
        let q = query.to_owned();
        let rid = request_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_SEARCH_SUG_CGI,
                    Cow::Borrowed(ting::TING_SEARCH_SUG_PATH),
                    ting::encode_ting_search_sug_request(state, &q, search_type, &rid)?,
                ))
            },
            |_, raw| ting::decode_ting_search_sug_response(&raw),
        )
        .await
    }

    /// Fetch Ting user configuration (`listengetuserconfig`, CGI 7324).
    pub async fn fetch_ting_user_config(&self) -> Result<ting::TingUserConfig> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ting::TING_GET_USER_CONFIG_CGI,
                    Cow::Borrowed(ting::TING_GET_USER_CONFIG_PATH),
                    ting::encode_ting_get_user_config_request(state)?,
                ))
            },
            |_, raw| ting::decode_ting_user_config_response(&raw),
        )
        .await
    }

    /// Save Ting user configuration (`listenreplaceuserconfig`, CGI 7183).
    pub async fn replace_ting_user_config(&self, cfg: &ting::TingUserConfig) -> Result<()> {
        let owned = cfg.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_REPLACE_USER_CONFIG_CGI,
                    Cow::Borrowed(ting::TING_REPLACE_USER_CONFIG_PATH),
                    ting::encode_ting_replace_user_config_request(state, &owned)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Sync Ting state (`listensync`, CGI 10541).
    pub async fn sync_ting(&self, sync_buffer: Option<&[u8]>) -> Result<ting::TingSyncReply> {
        let sb = sync_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_SYNC_CGI,
                    Cow::Borrowed(ting::TING_SYNC_PATH),
                    ting::encode_ting_sync_request(state, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_sync_response(&raw),
        )
        .await
    }

    /// Create a Ting album/playlist (`createalbum`, CGI 10670).
    pub async fn create_ting_album(&self, name: &str) -> Result<Option<String>> {
        let n = name.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_CREATE_ALBUM_CGI,
                    Cow::Borrowed(ting::TING_CREATE_ALBUM_PATH),
                    ting::encode_ting_create_album_request(state, &n)?,
                ))
            },
            |_, raw| ting::decode_ting_create_album_response(&raw),
        )
        .await
    }

    /// Initialize BizListen audio playback for an Official Account article (`bizlistenaudioinit`, CGI 23050).
    pub async fn init_biz_listen_article(&self, url: &str) -> Result<ting::BizListenArticleReply> {
        let u = url.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::BIZ_LISTEN_AUDIO_INIT_CGI,
                    Cow::Borrowed(ting::BIZ_LISTEN_AUDIO_INIT_PATH),
                    ting::encode_biz_listen_audio_init_request(state, &u)?,
                ))
            },
            |_, raw| ting::decode_biz_listen_audio_init_response(&raw),
        )
        .await
    }
}
