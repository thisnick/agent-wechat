//! Account-owned WebSearch and TopStory RPC helpers.

use super::*;
use crate::websearch as ws;

impl NativeClient {
    /// Query global WebSearch (`mmwebsearch`, CGI 719).
    #[allow(clippy::too_many_arguments)]
    pub async fn web_search(
        &self,
        keyword: &str,
        category: &str,
        scene: u32,
        offset: u32,
        search_id: &str,
        session_id: &str,
    ) -> Result<ws::WebSearchReply> {
        let kw = keyword.to_owned();
        let cat = category.to_owned();
        let sid = search_id.to_owned();
        let sess = session_id.to_owned();
        let btype = ws::search_business_type_for_category(category);
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::MM_WEB_SEARCH_CGI,
                    Cow::Borrowed(ws::MM_WEB_SEARCH_PATH),
                    ws::encode_web_search_request(&kw, btype, scene, offset, &sid, &sess, &[])?,
                ))
            },
            move |_, raw| ws::decode_web_search_response(&raw, &cat),
        )
        .await
    }

    /// Query Finder web search (`mmwebfindersearch`, CGI 11451).
    pub async fn web_finder_search(
        &self,
        keyword: &str,
        offset: u32,
        search_id: &str,
        session_id: &str,
    ) -> Result<ws::WebSearchReply> {
        let kw = keyword.to_owned();
        let sid = search_id.to_owned();
        let sess = session_id.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::WEB_FINDER_SEARCH_CGI,
                    Cow::Borrowed(ws::WEB_FINDER_SEARCH_PATH),
                    ws::encode_web_search_request(&kw, 4_194_304, 20, offset, &sid, &sess, &[])?,
                ))
            },
            |_, raw| ws::decode_web_search_response(&raw, "channels"),
        )
        .await
    }

    /// Query Pardus blended search (`pardussearch`, CGI 1076).
    pub async fn pardus_search(
        &self,
        query: &str,
        category: &str,
        scene: u32,
        session_id: &str,
        request_id: &str,
    ) -> Result<ws::WebSearchReply> {
        let q = query.to_owned();
        let cat = category.to_owned();
        let sess = session_id.to_owned();
        let rid = request_id.to_owned();
        let btype = ws::search_business_type_for_category(category);
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::PARDUS_SEARCH_CGI,
                    Cow::Borrowed(ws::PARDUS_SEARCH_PATH),
                    ws::encode_pardus_search_request(&q, btype, scene, &sess, &rid)?,
                ))
            },
            move |_, raw| ws::decode_pardus_search_response(&raw, &cat),
        )
        .await
    }

    /// Fetch search guide suggestions (`searchguide`, CGI 1048).
    pub async fn fetch_search_guide(
        &self,
        business_type: u64,
        scene: u32,
        req_type: u32,
        session_id: &str,
        request_id: &str,
    ) -> Result<ws::WebSearchReply> {
        let sess = session_id.to_owned();
        let rid = request_id.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::SEARCH_GUIDE_CGI,
                    Cow::Borrowed(ws::SEARCH_GUIDE_PATH),
                    ws::encode_search_guide_request(business_type, scene, req_type, &sess, &rid)?,
                ))
            },
            |_, raw| ws::decode_web_search_response(&raw, "guide"),
        )
        .await
    }

    /// Fetch WebSearch configuration (`websearchconfig`, CGI 1948).
    pub async fn fetch_web_search_config(
        &self,
        scene: u32,
        business_type: u64,
    ) -> Result<ws::WebSearchReply> {
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::WEB_SEARCH_CONFIG_CGI,
                    Cow::Borrowed(ws::WEB_SEARCH_CONFIG_PATH),
                    ws::encode_web_search_config_request(scene, business_type)?,
                ))
            },
            |_, raw| ws::decode_web_search_response(&raw, "config"),
        )
        .await
    }

    /// Execute a generic `searchwebquery` RPC (CGI 2975).
    pub async fn search_web_query(
        &self,
        comm_req_json: &str,
        request_id: &str,
        category: &str,
    ) -> Result<ws::WebSearchReply> {
        let req_json = comm_req_json.to_owned();
        let rid = request_id.to_owned();
        let cat = category.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::SEARCH_WEB_QUERY_CGI,
                    Cow::Borrowed(ws::SEARCH_WEB_QUERY_PATH),
                    ws::encode_search_web_query_request(&req_json, &rid)?,
                ))
            },
            move |_, raw| ws::decode_web_search_response(&raw, &cat),
        )
        .await
    }

    /// Fetch TopStory recommendation feed (`mmwebrecommend`, CGI 1943).
    pub async fn fetch_topstory_recommend(
        &self,
        offset: u32,
        channel_id: u32,
        scene: u32,
        count: u32,
        search_id: &str,
        session_id: &str,
    ) -> Result<ws::TopStoryReply> {
        let sid = search_id.to_owned();
        let sess = session_id.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_WEB_RECOMMEND_CGI,
                    Cow::Borrowed(ws::TOPSTORY_WEB_RECOMMEND_PATH),
                    ws::encode_web_recommend_request(
                        offset, channel_id, scene, count, &sid, &sess,
                    )?,
                ))
            },
            |_, raw| ws::decode_web_recommend_response(&raw),
        )
        .await
    }

    /// Fetch TopStory mixed recommendation flow (`searchrecommendflow`, CGI 8325).
    pub async fn fetch_topstory_flow(
        &self,
        scene: u32,
        last_buffer: Option<&[u8]>,
        direction: u32,
    ) -> Result<ws::TopStoryReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::TOPSTORY_RECOMMEND_FLOW_CGI,
                    Cow::Borrowed(ws::TOPSTORY_RECOMMEND_FLOW_PATH),
                    ws::encode_search_recommend_flow_request(
                        state,
                        scene,
                        lb.as_deref(),
                        direction,
                    )?,
                ))
            },
            |_, raw| ws::decode_search_recommend_flow_response(&raw),
        )
        .await
    }

    /// Fetch TopStory Finder video flow (`findertopstoryflow`, CGI 7017).
    pub async fn fetch_finder_topstory_flow(
        &self,
        last_buffer: Option<&[u8]>,
        pull_type: u32,
        tab_type: u32,
    ) -> Result<ws::TopStoryReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::TOPSTORY_FINDER_FLOW_CGI,
                    Cow::Borrowed(ws::TOPSTORY_FINDER_FLOW_PATH),
                    ws::encode_finder_topstory_flow_request(
                        state,
                        lb.as_deref(),
                        pull_type,
                        tab_type,
                    )?,
                ))
            },
            |_, raw| ws::decode_finder_topstory_flow_response(&raw),
        )
        .await
    }

    /// Fetch TopStory privacy block list (`getcolikeblocklist`, CGI 2748).
    pub async fn fetch_colike_block_list(
        &self,
        block_type: u32,
        offset: u32,
        version: u64,
    ) -> Result<ws::TopStoryReply> {
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_GET_COLIKE_BLOCK_LIST_CGI,
                    Cow::Borrowed(ws::TOPSTORY_GET_COLIKE_BLOCK_LIST_PATH),
                    ws::encode_get_colike_block_list_request(block_type, offset, version)?,
                ))
            },
            |_, raw| ws::decode_get_colike_block_list_response(&raw),
        )
        .await
    }

    /// Update TopStory privacy block list (`colikeblock`, CGI 2859).
    pub async fn update_colike_block(&self, action: u32, usernames: &[String]) -> Result<()> {
        let users = usernames.to_vec();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_COLIKE_BLOCK_CGI,
                    Cow::Borrowed(ws::TOPSTORY_COLIKE_BLOCK_PATH),
                    ws::encode_colike_block_request(action, &users)?,
                ))
            },
            |_, raw| ws::decode_topstory_ok_response(&raw),
        )
        .await
    }

    /// Fetch WebSearch TTS metadata (`getttsinfo`, CGI 24997).
    pub async fn fetch_search_tts_info(
        &self,
        query: &str,
        web_url: &str,
    ) -> Result<ws::SearchTtsInfo> {
        let q = query.to_owned();
        let u = web_url.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::SEARCH_GET_TTS_INFO_CGI,
                    Cow::Borrowed(ws::SEARCH_GET_TTS_INFO_PATH),
                    ws::encode_search_tts_request(state, &q, &u)?,
                ))
            },
            |_, raw| ws::decode_search_tts_response(&raw),
        )
        .await
    }

    /// Fetch Baike TTS metadata (`searchbaike/baike_tts_info`, CGI 27451).
    pub async fn fetch_baike_tts_info(
        &self,
        query: &str,
        web_url: &str,
    ) -> Result<ws::SearchTtsInfo> {
        let q = query.to_owned();
        let u = web_url.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::SEARCH_BAIKE_TTS_INFO_CGI,
                    Cow::Borrowed(ws::SEARCH_BAIKE_TTS_INFO_PATH),
                    ws::encode_search_tts_request(state, &q, &u)?,
                ))
            },
            |_, raw| ws::decode_search_tts_response(&raw),
        )
        .await
    }

    /// Resolve Baike TTS playback URL (`searchbaike/baike_tts_play`, CGI 29764).
    pub async fn fetch_baike_tts_play(
        &self,
        query: &str,
        web_url: &str,
    ) -> Result<ws::SearchTtsInfo> {
        let q = query.to_owned();
        let u = web_url.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::SEARCH_BAIKE_TTS_PLAY_CGI,
                    Cow::Borrowed(ws::SEARCH_BAIKE_TTS_PLAY_PATH),
                    ws::encode_search_tts_request(state, &q, &u)?,
                ))
            },
            |_, raw| ws::decode_search_tts_response(&raw),
        )
        .await
    }

    /// Mark a TopStory item as Wow ("在看") (`colikepost`, CGI 2534).
    pub async fn post_topstory_wow(
        &self,
        timestamp: u32,
        object_buffer: &str,
        comment: &str,
        request_id: &str,
    ) -> Result<()> {
        let ob = object_buffer.to_owned();
        let c = comment.to_owned();
        let rid = request_id.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_COLIKE_POST_CGI,
                    Cow::Borrowed(ws::TOPSTORY_COLIKE_POST_PATH),
                    ws::encode_colike_post_request(timestamp, &ob, &c, &rid)?,
                ))
            },
            |_, raw| ws::decode_topstory_ok_response(&raw),
        )
        .await
    }

    /// Post a comment or reply on a TopStory item (`topstorypluginpostcomment`, CGI 2906).
    #[allow(clippy::too_many_arguments)]
    pub async fn post_topstory_comment(
        &self,
        request_id: &str,
        doc_id: &str,
        content: &str,
        doc_url: &str,
        title: &str,
        search_id: &str,
        scene: u32,
        reply_id: Option<&str>,
        sub_reply_id: Option<&str>,
    ) -> Result<Option<String>> {
        let rid = request_id.to_owned();
        let did = doc_id.to_owned();
        let c = content.to_owned();
        let url = doc_url.to_owned();
        let t = title.to_owned();
        let sid = search_id.to_owned();
        let r_id = reply_id.map(str::to_owned);
        let sr_id = sub_reply_id.map(str::to_owned);
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_POST_COMMENT_CGI,
                    Cow::Borrowed(ws::TOPSTORY_POST_COMMENT_PATH),
                    ws::encode_topstory_post_comment_request(
                        &rid,
                        &did,
                        &c,
                        &url,
                        &t,
                        &sid,
                        scene,
                        r_id.as_deref(),
                        sr_id.as_deref(),
                    )?,
                ))
            },
            |_, raw| ws::decode_topstory_post_comment_response(&raw),
        )
        .await
    }

    /// Like or delete a TopStory comment (`topstorypluginsetcomment`, CGI 2802).
    pub async fn set_topstory_comment(
        &self,
        doc_id: &str,
        comment_id: &str,
        op_type: u32,
        request_id: &str,
        search_id: &str,
    ) -> Result<()> {
        let did = doc_id.to_owned();
        let cid = comment_id.to_owned();
        let rid = request_id.to_owned();
        let sid = search_id.to_owned();
        self.account_single_rpc(
            move |_| {
                Ok((
                    ws::TOPSTORY_SET_COMMENT_CGI,
                    Cow::Borrowed(ws::TOPSTORY_SET_COMMENT_PATH),
                    ws::encode_topstory_set_comment_request(&did, &cid, op_type, &rid, &sid)?,
                ))
            },
            |_, raw| ws::decode_topstory_ok_response(&raw),
        )
        .await
    }

    /// Dismiss / dislike a TopStory recommendation (`usercloserecommend`, CGI 4393).
    pub async fn close_topstory_recommend(&self, doc_id: &str, scene: u32) -> Result<()> {
        let did = doc_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ws::TOPSTORY_CLOSE_RECOMMEND_CGI,
                    Cow::Borrowed(ws::TOPSTORY_CLOSE_RECOMMEND_PATH),
                    ws::encode_close_recommend_request(state, &did, scene)?,
                ))
            },
            |_, raw| ws::decode_topstory_ok_response(&raw),
        )
        .await
    }
}
