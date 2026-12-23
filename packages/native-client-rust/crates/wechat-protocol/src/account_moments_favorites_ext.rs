//! Account-owned extended Moments and Favorites star RPC helpers.

use super::*;
use crate::{favorites_ext, moments_ext};

impl NativeClient {
    /// List Moments visibility tags (`mmsnstaglist`, CGI 292).
    pub async fn sns_tag_list(&self, op_code: u32) -> Result<Vec<moments_ext::SnsTagEntry>> {
        self.account_single_rpc(
            move |state| {
                let body = moments_ext::encode_sns_tag_list_request(state, op_code)?;
                Ok((
                    moments_ext::SNS_TAG_LIST_CGI,
                    Cow::Borrowed(moments_ext::SNS_TAG_LIST_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_tag_list_response(&raw),
        )
        .await
    }

    /// Create, rename, or delete a Moments visibility tag (`mmsnstagoption`, CGI 290).
    pub async fn sns_tag_option(
        &self,
        op_code: u32,
        tag_id: u64,
        tag_name: &str,
    ) -> Result<Option<moments_ext::SnsTagEntry>> {
        let name = tag_name.to_owned();
        self.account_single_rpc(
            move |state| {
                let body =
                    moments_ext::encode_sns_tag_option_request(state, op_code, tag_id, &name)?;
                Ok((
                    moments_ext::SNS_TAG_OPTION_CGI,
                    Cow::Borrowed(moments_ext::SNS_TAG_OPTION_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_tag_option_response(&raw),
        )
        .await
    }

    /// Update membership of a Moments visibility tag (`mmsnstagmemberoption`, CGI 291).
    pub async fn sns_tag_member_option(
        &self,
        op_code: u32,
        tag_id: u64,
        tag_name: &str,
        members: &[String],
    ) -> Result<()> {
        let name = tag_name.to_owned();
        let members = members.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = moments_ext::encode_sns_tag_member_option_request(
                    state, op_code, tag_id, &name, &members,
                )?;
                Ok((
                    moments_ext::SNS_TAG_MEMBER_OPTION_CGI,
                    Cow::Borrowed(moments_ext::SNS_TAG_MEMBER_OPTION_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_tag_member_option_response(&raw),
        )
        .await
    }

    /// Pin or unpin a Moments post (`mmsnsstickyontop`, CGI 11969).
    pub async fn sns_sticky_on_top(&self, feed_id: u64, sticky: bool) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                let body = moments_ext::encode_sns_sticky_on_top_request(state, feed_id, sticky)?;
                Ok((
                    moments_ext::SNS_STICKY_ON_TOP_CGI,
                    Cow::Borrowed(moments_ext::SNS_STICKY_ON_TOP_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_sticky_on_top_response(&raw),
        )
        .await
    }

    /// Fetch a "with-them" Moments timeline page (`mmsnswithtapage`, CGI 6843).
    pub async fn sns_with_ta_page(
        &self,
        username: &str,
        max_feed_id: Option<u64>,
        page_size: u32,
    ) -> Result<moments_ext::SnsWithTaPage> {
        let user = username.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = moments_ext::encode_sns_with_ta_page_request(
                    state,
                    &user,
                    max_feed_id,
                    page_size,
                )?;
                Ok((
                    moments_ext::SNS_WITH_TA_PAGE_CGI,
                    Cow::Borrowed(moments_ext::SNS_WITH_TA_PAGE_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_with_ta_page_response(&raw),
        )
        .await
    }

    /// Search Moments background music tracks (`mmsnsbgmsearch`, CGI 11030).
    pub async fn sns_bgm_search(&self, query: &str) -> Result<Vec<moments_ext::SnsBgmItem>> {
        let query = query.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = moments_ext::encode_sns_bgm_search_request(state, &query)?;
                Ok((
                    moments_ext::SNS_BGM_SEARCH_CGI,
                    Cow::Borrowed(moments_ext::SNS_BGM_SEARCH_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_bgm_search_response(&raw),
        )
        .await
    }

    /// Search Moments posts (`mmsnssearchobject`, CGI 9825).
    pub async fn sns_search_objects(
        &self,
        query: &str,
        cursor: &str,
        filter: &str,
    ) -> Result<Vec<moments_ext::SnsSearchHit>> {
        let query = query.to_owned();
        let cursor = cursor.to_owned();
        let filter = filter.to_owned();
        self.account_single_rpc(
            move |state| {
                let body =
                    moments_ext::encode_sns_search_object_request(state, &query, &cursor, &filter)?;
                Ok((
                    moments_ext::SNS_SEARCH_OBJECT_CGI,
                    Cow::Borrowed(moments_ext::SNS_SEARCH_OBJECT_PATH),
                    body,
                ))
            },
            |_, raw| moments_ext::decode_sns_search_object_response(&raw),
        )
        .await
    }

    /// Enable the Favorites star feature (`enablefavstar`, CGI 9565).
    pub async fn enable_fav_star(&self) -> Result<()> {
        self.account_single_rpc(
            |state| {
                let body = favorites_ext::encode_enable_fav_star_request(state)?;
                Ok((
                    favorites_ext::ENABLE_FAV_STAR_CGI,
                    Cow::Borrowed(favorites_ext::ENABLE_FAV_STAR_PATH),
                    body,
                ))
            },
            |_, raw| favorites_ext::decode_enable_fav_star_response(&raw),
        )
        .await
    }

    /// Star or unstar a Favorites item (`starfav`, CGI 14387).
    pub async fn star_fav(&self, fav_id: u32, star: bool) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                let body = favorites_ext::encode_star_fav_request(state, fav_id, star)?;
                Ok((
                    favorites_ext::STAR_FAV_CGI,
                    Cow::Borrowed(favorites_ext::STAR_FAV_PATH),
                    body,
                ))
            },
            |_, raw| favorites_ext::decode_star_fav_response(&raw),
        )
        .await
    }
}
