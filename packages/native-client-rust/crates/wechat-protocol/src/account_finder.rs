//! Account-owned Finder / Channels RPC helpers.

use super::*;
use crate::finder as fd;

impl NativeClient {
    /// Fetch a Finder feed stream (`finderstream`, CGI 3901).
    pub async fn fetch_finder_stream(
        &self,
        tab_type: u32,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_STREAM_CGI,
                    Cow::Borrowed(fd::FINDER_STREAM_PATH),
                    fd::encode_finder_stream_request(state, tab_type, lb.as_deref(), now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_stream_response(&raw),
        )
        .await
    }

    /// Search Finder creators and posts (`findersearch`, CGI 3820).
    pub async fn search_finder(
        &self,
        query: &str,
        offset: u32,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let q = query.to_owned();
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_SEARCH_CGI,
                    Cow::Borrowed(fd::FINDER_SEARCH_PATH),
                    fd::encode_finder_search_request(state, &q, offset, lb.as_deref(), now_unix)?,
                ))
            },
            move |_, raw| fd::decode_finder_search_response(&raw, offset),
        )
        .await
    }

    /// Fetch a Finder creator's profile and feeds (`finderuserpage`, CGI 3736).
    pub async fn fetch_finder_user_page(
        &self,
        finder_username: &str,
        max_id: u64,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let uname = finder_username.to_owned();
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_USER_PAGE_CGI,
                    Cow::Borrowed(fd::FINDER_USER_PAGE_PATH),
                    fd::encode_finder_user_page_request(
                        state,
                        &uname,
                        max_id,
                        lb.as_deref(),
                        now_unix,
                    )?,
                ))
            },
            |_, raw| fd::decode_finder_user_page_response(&raw),
        )
        .await
    }

    /// Preview a contact's linked Finder profile (`finderuserpagepreview`, CGI 6611).
    pub async fn preview_finder_user_page(
        &self,
        wx_username: &str,
        finder_username: &str,
        scene: u32,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let wx = wx_username.to_owned();
        let fu = finder_username.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_USER_PAGE_PREVIEW_CGI,
                    Cow::Borrowed(fd::FINDER_USER_PAGE_PREVIEW_PATH),
                    fd::encode_finder_user_page_preview_request(state, &wx, &fu, scene, now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_user_page_preview_response(&raw),
        )
        .await
    }

    /// Fetch object detail and comments (`findergetcommentdetail`, CGI 3763).
    pub async fn fetch_finder_comments(
        &self,
        object_id: u64,
        nonce_id: &str,
        username: &str,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let nonce = nonce_id.to_owned();
        let uname = username.to_owned();
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_COMMENTS_CGI,
                    Cow::Borrowed(fd::FINDER_COMMENTS_PATH),
                    fd::encode_finder_comments_request(
                        state,
                        object_id,
                        &nonce,
                        &uname,
                        lb.as_deref(),
                        now_unix,
                    )?,
                ))
            },
            |_, raw| fd::decode_finder_comments_response(&raw),
        )
        .await
    }

    /// Like or unlike a Finder post (`finderlike`, CGI 3710).
    pub async fn like_finder(
        &self,
        object_id: u64,
        nonce_id: &str,
        cancel: bool,
        now_unix: u32,
    ) -> Result<()> {
        let nonce = nonce_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_LIKE_CGI,
                    Cow::Borrowed(fd::FINDER_LIKE_PATH),
                    fd::encode_finder_like_request(state, object_id, &nonce, cancel, now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_ok_response(&raw),
        )
        .await
    }

    /// Favorite or unfavorite a Finder post (`finderfav`, CGI 3515).
    pub async fn fav_finder(
        &self,
        object_id: u64,
        nonce_id: &str,
        cancel: bool,
        now_unix: u32,
    ) -> Result<()> {
        let nonce = nonce_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_FAV_CGI,
                    Cow::Borrowed(fd::FINDER_FAV_PATH),
                    fd::encode_finder_fav_request(state, object_id, &nonce, cancel, now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_ok_response(&raw),
        )
        .await
    }

    /// Post a comment on a Finder post (`findercomment`, CGI 3906).
    pub async fn post_finder_comment(
        &self,
        object_id: u64,
        nonce_id: &str,
        content: &str,
        client_id: &str,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let nonce = nonce_id.to_owned();
        let text = content.to_owned();
        let cid = client_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_COMMENT_CGI,
                    Cow::Borrowed(fd::FINDER_COMMENT_PATH),
                    fd::encode_finder_comment_post_request(
                        state, object_id, &nonce, &text, &cid, now_unix,
                    )?,
                ))
            },
            |_, raw| fd::decode_finder_comment_post_response(&raw),
        )
        .await
    }

    /// Follow or unfollow a Finder creator (`finderfollow`, CGI 3867).
    pub async fn follow_finder(
        &self,
        finder_username: &str,
        object_id: u64,
        nonce_id: &str,
        cancel: bool,
        now_unix: u32,
    ) -> Result<()> {
        let uname = finder_username.to_owned();
        let nonce = nonce_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_FOLLOW_CGI,
                    Cow::Borrowed(fd::FINDER_FOLLOW_PATH),
                    fd::encode_finder_follow_request(
                        state, &uname, object_id, &nonce, cancel, now_unix,
                    )?,
                ))
            },
            |_, raw| fd::decode_finder_ok_response(&raw),
        )
        .await
    }

    /// Fetch followed Finder creators (`findergetfollowlist`, CGI 713).
    pub async fn fetch_finder_follow_list(
        &self,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_FOLLOW_LIST_CGI,
                    Cow::Borrowed(fd::FINDER_FOLLOW_LIST_PATH),
                    fd::encode_finder_follow_list_request(state, lb.as_deref(), now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_follow_list_response(&raw),
        )
        .await
    }

    /// Fetch liked Finder posts (`findergetlikedlist`, CGI 3965).
    pub async fn fetch_finder_liked_list(
        &self,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_LIKED_LIST_CGI,
                    Cow::Borrowed(fd::FINDER_LIKED_LIST_PATH),
                    fd::encode_finder_liked_list_request(state, lb.as_deref(), now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_feed_list_response(&raw),
        )
        .await
    }

    /// Fetch Finder watch history (`findergethistory`, CGI 3814).
    pub async fn fetch_finder_history(
        &self,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_HISTORY_CGI,
                    Cow::Borrowed(fd::FINDER_HISTORY_PATH),
                    fd::encode_finder_history_request(state, lb.as_deref(), now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_feed_list_response(&raw),
        )
        .await
    }

    /// Fetch Finder posts under a topic tag (`findergettopiclist`, CGI 817).
    pub async fn fetch_finder_topic_list(
        &self,
        topic: &str,
        last_buffer: Option<&[u8]>,
        now_unix: u32,
    ) -> Result<fd::FinderReply> {
        let t = topic.to_owned();
        let lb = last_buffer.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                Ok((
                    fd::FINDER_TOPIC_LIST_CGI,
                    Cow::Borrowed(fd::FINDER_TOPIC_LIST_PATH),
                    fd::encode_finder_topic_list_request(state, &t, lb.as_deref(), now_unix)?,
                ))
            },
            |_, raw| fd::decode_finder_feed_list_response(&raw),
        )
        .await
    }
}
