//! Account-owned RingBack RPC helpers.

use super::*;
use crate::ringback as rb;

impl NativeClient {
    /// Fetch recommended ringtones (`getrecommendringback`, CGI 4215).
    pub async fn fetch_recommend_ringbacks(&self, offset: u32) -> Result<rb::RingBackReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::GET_RECOMMEND_RINGBACK_CGI,
                    Cow::Borrowed(rb::GET_RECOMMEND_RINGBACK_PATH),
                    rb::encode_recommend_ringback_request(state, offset)?,
                ))
            },
            move |_, raw| rb::decode_recommend_ringback_response(&raw, offset),
        )
        .await
    }

    /// Search ringtones (`searchringback`, CGI 6442).
    pub async fn search_ringbacks(
        &self,
        query: &str,
        offset: u32,
        request_id: u64,
    ) -> Result<rb::RingBackReply> {
        let q = query.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::SEARCH_RINGBACK_CGI,
                    Cow::Borrowed(rb::SEARCH_RINGBACK_PATH),
                    rb::encode_search_ringback_request(state, &q, offset, request_id)?,
                ))
            },
            move |_, raw| rb::decode_search_ringback_response(&raw, offset),
        )
        .await
    }

    /// Fetch the caller's active global ringtone (`getmyringback`, CGI 5830).
    pub async fn fetch_my_ringback(&self) -> Result<rb::RingBackReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    rb::GET_MY_RINGBACK_CGI,
                    Cow::Borrowed(rb::GET_MY_RINGBACK_PATH),
                    rb::encode_my_ringback_request(state)?,
                ))
            },
            |_, raw| rb::decode_my_ringback_response(&raw),
        )
        .await
    }

    /// Fetch exclusive ringtones configured for friends (`getallfriendringback`, CGI 497).
    pub async fn fetch_all_friend_ringbacks(&self, cli_min_seq: u64) -> Result<rb::RingBackReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::GET_ALL_FRIEND_RINGBACK_CGI,
                    Cow::Borrowed(rb::GET_ALL_FRIEND_RINGBACK_PATH),
                    rb::encode_ringback_seq_request(state, cli_min_seq)?,
                ))
            },
            |_, raw| rb::decode_all_friend_ringback_response(&raw),
        )
        .await
    }

    /// Fetch a friend's effective ringtone (`getfriendringback`, CGI 6619).
    pub async fn fetch_friend_ringback(
        &self,
        username: &str,
        is_sender: bool,
    ) -> Result<rb::RingBackReply> {
        let uname = username.to_owned();
        let uname_out = uname.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::GET_FRIEND_RINGBACK_CGI,
                    Cow::Borrowed(rb::GET_FRIEND_RINGBACK_PATH),
                    rb::encode_friend_ringback_request(state, &uname, is_sender)?,
                ))
            },
            move |_, raw| rb::decode_friend_ringback_response(&raw, &uname_out),
        )
        .await
    }

    /// Fetch ringtone history (`gethistoryringback`, CGI 7043).
    pub async fn fetch_ringback_history(&self, cli_min_seq: u64) -> Result<rb::RingBackReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::GET_HISTORY_RINGBACK_CGI,
                    Cow::Borrowed(rb::GET_HISTORY_RINGBACK_PATH),
                    rb::encode_ringback_seq_request(state, cli_min_seq)?,
                ))
            },
            |_, raw| rb::decode_history_ringback_response(&raw),
        )
        .await
    }

    /// Fetch details for a single ringtone (`getringbackdetail`, CGI 6296).
    pub async fn fetch_ringback_detail(
        &self,
        ring_type: u32,
        ring_id: &str,
        finder_nonce_id: Option<&str>,
    ) -> Result<rb::RingBackReply> {
        let rid = ring_id.to_owned();
        let nonce = finder_nonce_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::GET_RINGBACK_DETAIL_CGI,
                    Cow::Borrowed(rb::GET_RINGBACK_DETAIL_PATH),
                    rb::encode_ringback_detail_request(state, ring_type, &rid, nonce.as_deref())?,
                ))
            },
            |_, raw| rb::decode_ringback_detail_response(&raw),
        )
        .await
    }

    /// Set or reset a global or per-friend ringtone (`setringback`, CGI 5279).
    #[allow(clippy::too_many_arguments)]
    pub async fn set_ringback(
        &self,
        ring_type: u32,
        ring_id: &str,
        finder_nonce_id: Option<&str>,
        friend_username: Option<&str>,
        start_ts: u32,
        end_ts: u32,
        is_reset: bool,
    ) -> Result<rb::RingBackReply> {
        let rid = ring_id.to_owned();
        let nonce = finder_nonce_id.map(str::to_owned);
        let friend = friend_username.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::SET_RINGBACK_CGI,
                    Cow::Borrowed(rb::SET_RINGBACK_PATH),
                    rb::encode_set_ringback_request(
                        state,
                        ring_type,
                        &rid,
                        nonce.as_deref(),
                        friend.as_deref(),
                        start_ts,
                        end_ts,
                        is_reset,
                    )?,
                ))
            },
            |_, raw| rb::decode_ringback_ok_response(&raw),
        )
        .await
    }

    /// Delete one history ringtone entry (`deletehistoryringback`, CGI 9240).
    pub async fn delete_ringback_history(
        &self,
        ring_type: u32,
        ring_id: &str,
        finder_nonce_id: Option<&str>,
    ) -> Result<rb::RingBackReply> {
        let rid = ring_id.to_owned();
        let nonce = finder_nonce_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    rb::DELETE_HISTORY_RINGBACK_CGI,
                    Cow::Borrowed(rb::DELETE_HISTORY_RINGBACK_PATH),
                    rb::encode_delete_history_ringback_request(
                        state,
                        ring_type,
                        &rid,
                        nonce.as_deref(),
                    )?,
                ))
            },
            |_, raw| rb::decode_ringback_ok_response(&raw),
        )
        .await
    }

    /// Clear all ringtone history (`clearallhistoryringback`, CGI 11190).
    pub async fn clear_all_ringback_history(&self) -> Result<rb::RingBackReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    rb::CLEAR_ALL_HISTORY_RINGBACK_CGI,
                    Cow::Borrowed(rb::CLEAR_ALL_HISTORY_RINGBACK_PATH),
                    rb::encode_clear_all_history_ringback_request(state)?,
                ))
            },
            |_, raw| rb::decode_ringback_ok_response(&raw),
        )
        .await
    }
}
