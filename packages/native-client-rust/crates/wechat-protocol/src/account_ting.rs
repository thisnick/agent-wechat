//! Account-owned Ting (听一听) and BizListen RPC helpers covering all 35 allowlisted CGIs.

use super::*;
use crate::ting;

impl NativeClient {
    /// Fetch the Ting music discovery feed (`discover`, CGI 11780).
    pub async fn fetch_ting_discover(
        &self,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_DISCOVER_CGI,
                    Cow::Borrowed(ting::TING_DISCOVER_PATH),
                    ting::encode_ting_discover_request(state, false, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_discover_response(&raw),
        )
        .await
    }

    /// Fetch the Ting audio discovery feed (`listenaudiodiscover`, CGI 4369).
    pub async fn fetch_ting_audio_discover(
        &self,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_AUDIO_DISCOVER_CGI,
                    Cow::Borrowed(ting::TING_AUDIO_DISCOVER_PATH),
                    ting::encode_ting_discover_request(state, true, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_discover_response(&raw),
        )
        .await
    }

    /// Fetch the Ting tag discovery feed (`listentagdiscover`, CGI 10197).
    pub async fn fetch_ting_tag_discover(
        &self,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_TAG_DISCOVER_CGI,
                    Cow::Borrowed(ting::TING_TAG_DISCOVER_PATH),
                    ting::encode_ting_discover_request(state, false, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_discover_response(&raw),
        )
        .await
    }

    /// Fetch the Ting Official Account discovery feed (`listenmpdiscover`, CGI 4577).
    pub async fn fetch_ting_mp_discover(
        &self,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_MP_DISCOVER_CGI,
                    Cow::Borrowed(ting::TING_MP_DISCOVER_PATH),
                    ting::encode_ting_discover_request(state, true, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_discover_response(&raw),
        )
        .await
    }

    /// Refresh one Ting discovery card item (`listendiscoveritem`, CGI 8541).
    pub async fn fetch_ting_discover_item(
        &self,
        discover_line_id: &str,
        discover_id: &str,
        recommend_info: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let dlid = discover_line_id.to_owned();
        let did = discover_id.to_owned();
        let rec = recommend_info.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_DISCOVER_ITEM_CGI,
                    Cow::Borrowed(ting::TING_DISCOVER_ITEM_PATH),
                    ting::encode_ting_discover_item_request(state, &dlid, &did, rec.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_discover_item_response(&raw),
        )
        .await
    }

    /// Fetch the user's Ting music page (`listenuserpage`, CGI 11775).
    pub async fn fetch_ting_user_page(&self) -> Result<ting::TingFeedReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ting::TING_USER_PAGE_CGI,
                    Cow::Borrowed(ting::TING_USER_PAGE_PATH),
                    ting::encode_ting_user_page_request(state)?,
                ))
            },
            |_, raw| ting::decode_ting_user_page_response(&raw),
        )
        .await
    }

    /// Fetch the user's Ting audio page (`listenaudiouserpage`, CGI 8166).
    pub async fn fetch_ting_audio_user_page(&self) -> Result<ting::TingFeedReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ting::TING_AUDIO_USER_PAGE_CGI,
                    Cow::Borrowed(ting::TING_AUDIO_USER_PAGE_PATH),
                    ting::encode_ting_user_page_request(state)?,
                ))
            },
            |_, raw| ting::decode_ting_user_page_response(&raw),
        )
        .await
    }

    /// Fetch Ting sub-categories (`listencategories`, CGI 6264).
    pub async fn fetch_ting_categories(
        &self,
        category_id: &str,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let cid_dec = cid.clone();
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_CATEGORIES_CGI,
                    Cow::Borrowed(ting::TING_CATEGORIES_PATH),
                    ting::encode_ting_categories_request(state, &cid, sb.as_deref())?,
                ))
            },
            move |_, raw| ting::decode_ting_categories_response(&raw, &cid_dec),
        )
        .await
    }

    /// Fetch a Ting category list (`listencategorylist`, CGI 22787).
    pub async fn fetch_ting_category_list(
        &self,
        category_id: &str,
        list_type: u32,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let cid_dec = cid.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_CATEGORY_LIST_CGI,
                    Cow::Borrowed(ting::TING_CATEGORY_LIST_PATH),
                    ting::encode_ting_category_list_request(state, &cid, list_type)?,
                ))
            },
            move |_, raw| ting::decode_ting_category_list_response(&raw, &cid_dec),
        )
        .await
    }

    /// Fetch a Ting feed (`listenfeed`, CGI 6493).
    pub async fn fetch_ting_feed(
        &self,
        category_id: &str,
        count: u32,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_FEED_CGI,
                    Cow::Borrowed(ting::TING_FEED_PATH),
                    ting::encode_ting_feed_request(state, &cid, count, 1, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_feed_response(&raw),
        )
        .await
    }

    /// Fetch tracks inside a Ting category (`listencategoryfeed`, CGI 10345).
    pub async fn fetch_ting_category_feed(
        &self,
        category_id: &str,
        count: u32,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_CATEGORY_FEED_CGI,
                    Cow::Borrowed(ting::TING_CATEGORY_FEED_PATH),
                    ting::encode_ting_category_feed_request(state, &cid, count, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_category_feed_response(&raw),
        )
        .await
    }

    /// Fetch a Ting feed ID list (`listenfeedidlist`, CGI 8657).
    pub async fn fetch_ting_feed_id_list(
        &self,
        category_id: &str,
        count: u32,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_FEED_ID_LIST_CGI,
                    Cow::Borrowed(ting::TING_FEED_ID_LIST_PATH),
                    ting::encode_ting_feed_id_list_request(state, &cid, count, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_feed_id_list_response(&raw),
        )
        .await
    }

    /// Fetch a mixed Ting feed list (`listenfeedmixedlist`, CGI 10812).
    pub async fn fetch_ting_feed_mixed_list(
        &self,
        category_id: &str,
        count: u32,
        session_buffer: Option<&[u8]>,
    ) -> Result<ting::TingFeedReply> {
        let cid = category_id.to_owned();
        let sb = session_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_FEED_MIXED_LIST_CGI,
                    Cow::Borrowed(ting::TING_FEED_MIXED_LIST_PATH),
                    ting::encode_ting_feed_mixed_list_request(state, &cid, count, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_feed_mixed_list_response(&raw),
        )
        .await
    }

    /// Fetch details for a single Ting item (`listenitem`, CGI 8167).
    pub async fn fetch_ting_listen_item(
        &self,
        listen_id: &str,
    ) -> Result<Vec<ting::TingTrackItem>> {
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_LISTEN_ITEM_CGI,
                    Cow::Borrowed(ting::TING_LISTEN_ITEM_PATH),
                    ting::encode_ting_listen_item_request(state, &lid)?,
                ))
            },
            |_, raw| ting::decode_ting_listen_item_response(&raw),
        )
        .await
    }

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

    /// Fetch TTS metadata for a Ting item (`listenaudiogetttsinfo`, CGI 20406).
    pub async fn fetch_ting_tts_info(&self, listen_id: &str) -> Result<ting::TingPlayInfo> {
        let lid = listen_id.to_owned();
        let lid_dec = lid.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_TTS_INFO_CGI,
                    Cow::Borrowed(ting::TING_TTS_INFO_PATH),
                    ting::encode_ting_tts_info_request(state, &lid)?,
                ))
            },
            move |_, raw| ting::decode_ting_tts_info_response(&raw, &lid_dec),
        )
        .await
    }

    /// Resolve TTS playback segments for a Ting item (`listenaudiottsplay`, CGI 10120).
    pub async fn fetch_ting_tts_play(
        &self,
        listen_id: &str,
        item_type: u32,
        title: Option<&str>,
        author: Option<&str>,
        web_url: Option<&str>,
    ) -> Result<ting::TingPlayInfo> {
        let lid = listen_id.to_owned();
        let lid_dec = lid.clone();
        let t = title.map(str::to_owned);
        let a = author.map(str::to_owned);
        let u = web_url.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_TTS_PLAY_CGI,
                    Cow::Borrowed(ting::TING_TTS_PLAY_PATH),
                    ting::encode_ting_tts_play_request(
                        state,
                        &lid,
                        item_type,
                        t.as_deref(),
                        a.as_deref(),
                        u.as_deref(),
                    )?,
                ))
            },
            move |_, raw| ting::decode_ting_tts_play_response(&raw, &lid_dec),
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

    /// Search Ting tracks, singers, playlists, albums, and accounts (`listensearch`, CGI 7253).
    pub async fn search_ting(
        &self,
        query: &str,
        search_type: u32,
        session_buffer: Option<&[u8]>,
        request_id: &str,
    ) -> Result<ting::TingFeedReply> {
        let q = query.to_owned();
        let sb = session_buffer.map(<[u8]>::to_vec);
        let rid = request_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_SEARCH_CGI,
                    Cow::Borrowed(ting::TING_SEARCH_PATH),
                    ting::encode_ting_search_request(state, &q, search_type, sb.as_deref(), &rid)?,
                ))
            },
            |_, raw| ting::decode_ting_search_response(&raw),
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

    /// Like or unlike a Ting item or category (`like`, CGI 7310).
    pub async fn set_ting_like(
        &self,
        listen_id: Option<&str>,
        category_id: Option<&str>,
        cancel: bool,
    ) -> Result<()> {
        let lid = listen_id.map(str::to_owned);
        let cid = category_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_LIKE_CGI,
                    Cow::Borrowed(ting::TING_LIKE_PATH),
                    ting::encode_ting_like_request(state, lid.as_deref(), cid.as_deref(), cancel)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Star or unstar a Ting item or category (`listenstar`, CGI 11910).
    pub async fn set_ting_star(
        &self,
        listen_id: Option<&str>,
        category_id: Option<&str>,
        cancel: bool,
    ) -> Result<()> {
        let lid = listen_id.map(str::to_owned);
        let cid = category_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_STAR_CGI,
                    Cow::Borrowed(ting::TING_STAR_PATH),
                    ting::encode_ting_star_request(state, lid.as_deref(), cid.as_deref(), cancel)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Subscribe or unsubscribe from a Ting category (`listensubscribe`, CGI 9876).
    pub async fn set_ting_subscribe(&self, category_id: &str, cancel: bool) -> Result<()> {
        let cid = category_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_SUBSCRIBE_CGI,
                    Cow::Borrowed(ting::TING_SUBSCRIBE_PATH),
                    ting::encode_ting_subscribe_request(state, &cid, cancel)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Add or remove a track from a Ting playlist (`listenaddtoplaylist`, CGI 10585).
    pub async fn add_ting_to_playlist(
        &self,
        listen_id: &str,
        category_id: Option<&str>,
        cancel: bool,
    ) -> Result<()> {
        let lid = listen_id.to_owned();
        let cid = category_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_ADD_TO_PLAYLIST_CGI,
                    Cow::Borrowed(ting::TING_ADD_TO_PLAYLIST_PATH),
                    ting::encode_ting_add_to_playlist_request(state, &lid, cid.as_deref(), cancel)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Modify a Ting audio feed list such as Listen Later (`listenaudiomodifyfeedlist`, CGI 26473).
    pub async fn modify_ting_feed_list(
        &self,
        category_id: &str,
        listen_id: &str,
        cancel: bool,
    ) -> Result<()> {
        let cid = category_id.to_owned();
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_AUDIO_MODIFY_FEED_LIST_CGI,
                    Cow::Borrowed(ting::TING_AUDIO_MODIFY_FEED_LIST_PATH),
                    ting::encode_ting_modify_feed_list_request(state, &cid, &lid, cancel)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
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

    /// Add or remove an item inside a Ting album (`updatealbum`, CGI 11035).
    pub async fn update_ting_album(
        &self,
        category_id: &str,
        listen_id: &str,
        remove: bool,
    ) -> Result<()> {
        let cid = category_id.to_owned();
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_UPDATE_ALBUM_CGI,
                    Cow::Borrowed(ting::TING_UPDATE_ALBUM_PATH),
                    ting::encode_ting_update_album_request(state, &cid, &lid, remove)?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
        )
        .await
    }

    /// Post or delete a Ting comment (`listencomment`, CGI 11268).
    pub async fn post_ting_comment(
        &self,
        listen_id: &str,
        op_type: u32,
        content: Option<&str>,
        comment_id: Option<&str>,
    ) -> Result<()> {
        let lid = listen_id.to_owned();
        let c = content.map(str::to_owned);
        let cid = comment_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_COMMENT_POST_CGI,
                    Cow::Borrowed(ting::TING_COMMENT_POST_PATH),
                    ting::encode_ting_comment_request(
                        state,
                        &lid,
                        op_type,
                        c.as_deref(),
                        cid.as_deref(),
                    )?,
                ))
            },
            |_, raw| ting::decode_ting_ok_response(&raw),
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

    /// Sync Ting state via the newer endpoint (`listennewsync`, CGI 23111).
    pub async fn new_sync_ting(&self, sync_buffer: Option<&[u8]>) -> Result<ting::TingSyncReply> {
        let sb = sync_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::TING_NEW_SYNC_CGI,
                    Cow::Borrowed(ting::TING_NEW_SYNC_PATH),
                    ting::encode_ting_sync_request(state, sb.as_deref())?,
                ))
            },
            |_, raw| ting::decode_ting_sync_response(&raw),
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

    /// Fetch ASR paragraph summary for a BizListen article (`bizlistengetasrparagraph`, CGI 27343).
    pub async fn fetch_biz_listen_asr(&self, listen_id: &str) -> Result<Option<String>> {
        let lid = listen_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ting::BIZ_LISTEN_ASR_CGI,
                    Cow::Borrowed(ting::BIZ_LISTEN_ASR_PATH),
                    ting::encode_biz_listen_asr_request(state, &lid)?,
                ))
            },
            |_, raw| ting::decode_biz_listen_asr_response(&raw),
        )
        .await
    }
}
