//! Account-owned WeRun RPC helpers.

use super::*;
use crate::werun as wr;

impl NativeClient {
    /// Fetch the WeRun friend leaderboard (`getuserranklike`, CGI 1042).
    pub async fn fetch_werun_rank(&self, rank_id: Option<&str>) -> Result<wr::WeRunRankReply> {
        let rid = rank_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_RANK_LIKE_CGI,
                    Cow::Borrowed(wr::WERUN_RANK_LIKE_PATH),
                    wr::encode_werun_rank_like_request(state, rid.as_deref())?,
                ))
            },
            |_, raw| wr::decode_werun_rank_like_response(&raw),
        )
        .await
    }

    /// Fetch a user's WeRun profile (`getuserrankdetail`, CGI 1043).
    pub async fn fetch_werun_user_profile(&self, username: &str) -> Result<wr::WeRunUserProfile> {
        let target = username.trim().to_owned();
        let target_out = target.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_RANK_DETAIL_CGI,
                    Cow::Borrowed(wr::WERUN_RANK_DETAIL_PATH),
                    wr::encode_werun_user_profile_request(state, &target)?,
                ))
            },
            move |_, raw| wr::decode_werun_user_profile_response(&raw, &target_out),
        )
        .await
    }

    /// Like or unlike a friend's WeRun step record (`addlike`, CGI 1041).
    pub async fn like_werun_friend(&self, username: &str, rank_id: &str, like: bool) -> Result<()> {
        let target = username.to_owned();
        let rid = rank_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_ADD_LIKE_CGI,
                    Cow::Borrowed(wr::WERUN_ADD_LIKE_PATH),
                    wr::encode_werun_add_like_request(state, &target, &rid, like)?,
                ))
            },
            |_, raw| wr::decode_werun_ok_response(&raw),
        )
        .await
    }

    /// Fetch daily WeRun sport record history (`getsportrecordhistory`, CGI 4835).
    pub async fn fetch_werun_history(&self, username: &str) -> Result<Vec<wr::WeRunHistoryDay>> {
        let target = username.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_HISTORY_CGI,
                    Cow::Borrowed(wr::WERUN_HISTORY_PATH),
                    wr::encode_werun_history_request(state, &target)?,
                ))
            },
            |_, raw| wr::decode_werun_history_response(&raw),
        )
        .await
    }

    /// Update the WeRun cover image URL or motto (`updatecover`, CGI 1040).
    pub async fn update_werun_cover(
        &self,
        cover_url: Option<&str>,
        motto: Option<&str>,
    ) -> Result<()> {
        let cover = cover_url.map(str::to_owned);
        let mot = motto.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_UPDATE_COVER_CGI,
                    Cow::Borrowed(wr::WERUN_UPDATE_COVER_PATH),
                    wr::encode_werun_update_cover_request(state, cover.as_deref(), mot.as_deref())?,
                ))
            },
            |_, raw| wr::decode_werun_ok_response(&raw),
        )
        .await
    }

    /// Update WeRun ranking privacy setting (`updateranksetting`, CGI 1044).
    pub async fn update_werun_rank_setting(&self, flag: u32) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_RANK_SETTING_CGI,
                    Cow::Borrowed(wr::WERUN_RANK_SETTING_PATH),
                    wr::encode_werun_rank_setting_request(state, flag)?,
                ))
            },
            |_, raw| wr::decode_werun_ok_response(&raw),
        )
        .await
    }

    /// Fetch raw step counts in `[begin_time, end_time]` (`getsteplist`, CGI 1734).
    pub async fn fetch_werun_step_list(
        &self,
        begin_time: u32,
        end_time: u32,
    ) -> Result<Vec<wr::WeRunStepItem>> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_STEP_LIST_CGI,
                    Cow::Borrowed(wr::WERUN_STEP_LIST_PATH),
                    wr::encode_werun_step_list_request(state, begin_time, end_time)?,
                ))
            },
            |_, raw| wr::decode_werun_step_list_response(&raw),
        )
        .await
    }

    /// Upload a device step sample (`uploaddevicestep`, CGI 1261).
    pub async fn upload_werun_step(&self, steps: u32, from_time: u32, to_time: u32) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    wr::WERUN_UPLOAD_STEP_CGI,
                    Cow::Borrowed(wr::WERUN_UPLOAD_STEP_PATH),
                    wr::encode_werun_upload_step_request(state, steps, from_time, to_time)?,
                ))
            },
            |_, raw| wr::decode_werun_ok_response(&raw),
        )
        .await
    }

    /// Fetch WeRun follower usernames (`getwerunfollowerlist`, CGI 1758).
    pub async fn fetch_werun_followers(&self) -> Result<Vec<String>> {
        self.account_single_rpc(
            |state| {
                Ok((
                    wr::WERUN_FOLLOWERS_CGI,
                    Cow::Borrowed(wr::WERUN_FOLLOWERS_PATH),
                    wr::encode_werun_followers_request(state)?,
                ))
            },
            |_, raw| wr::decode_werun_followers_response(&raw),
        )
        .await
    }

    /// Follow or unfollow a WeRun user (`addfollow` 1777 / `delfollow` 1792).
    pub async fn set_werun_follow(&self, username: &str, follow: bool) -> Result<()> {
        let target = username.to_owned();
        let (cgi, path) = if follow {
            (wr::WERUN_ADD_FOLLOW_CGI, wr::WERUN_ADD_FOLLOW_PATH)
        } else {
            (wr::WERUN_DEL_FOLLOW_CGI, wr::WERUN_DEL_FOLLOW_PATH)
        };
        self.account_single_rpc(
            move |state| {
                Ok((
                    cgi,
                    Cow::Borrowed(path),
                    wr::encode_werun_follow_request(state, &target)?,
                ))
            },
            |_, raw| wr::decode_werun_ok_response(&raw),
        )
        .await
    }
}
