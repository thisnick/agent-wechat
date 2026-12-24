//! WeRun (`mmbiz-bin/rank/*` and `mmoc-bin/hardware/*`) step, ranking, history, like, and follow codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// Official WeRun app username passed in rank requests.
pub const WERUN_APP_USERNAME: &str = "gh_43f2581f6fd6";

/// CGI number for `rank/addlike` (1041).
pub const WERUN_ADD_LIKE_CGI: u16 = 1041;
/// Short-link path for `rank/addlike`.
pub const WERUN_ADD_LIKE_PATH: &str = "/cgi-bin/mmbiz-bin/rank/addlike";
/// CGI number for `rank/getuserranklike` (1042).
pub const WERUN_RANK_LIKE_CGI: u16 = 1042;
/// Short-link path for `rank/getuserranklike`.
pub const WERUN_RANK_LIKE_PATH: &str = "/cgi-bin/mmbiz-bin/rank/getuserranklike";
/// CGI number for `rank/getuserrankdetail` (1043).
pub const WERUN_RANK_DETAIL_CGI: u16 = 1043;
/// Short-link path for `rank/getuserrankdetail`.
pub const WERUN_RANK_DETAIL_PATH: &str = "/cgi-bin/mmbiz-bin/rank/getuserrankdetail";
/// CGI number for `rank/getsportrecordhistory` (4835).
pub const WERUN_HISTORY_CGI: u16 = 4835;
/// Short-link path for `rank/getsportrecordhistory`.
pub const WERUN_HISTORY_PATH: &str = "/cgi-bin/mmbiz-bin/rank/getsportrecordhistory";
/// CGI number for `rank/updatecover` (1040).
pub const WERUN_UPDATE_COVER_CGI: u16 = 1040;
/// Short-link path for `rank/updatecover`.
pub const WERUN_UPDATE_COVER_PATH: &str = "/cgi-bin/mmbiz-bin/rank/updatecover";
/// CGI number for `rank/updateranksetting` (1044).
pub const WERUN_RANK_SETTING_CGI: u16 = 1044;
/// Short-link path for `rank/updateranksetting`.
pub const WERUN_RANK_SETTING_PATH: &str = "/cgi-bin/mmbiz-bin/rank/updateranksetting";
/// CGI number for `hardware/getwerunfollowerlist` (1758).
pub const WERUN_FOLLOWERS_CGI: u16 = 1758;
/// Short-link path for `hardware/getwerunfollowerlist`.
pub const WERUN_FOLLOWERS_PATH: &str = "/cgi-bin/mmoc-bin/hardware/getwerunfollowerlist";
/// CGI number for `hardware/addfollow` (1777).
pub const WERUN_ADD_FOLLOW_CGI: u16 = 1777;
/// Short-link path for `hardware/addfollow`.
pub const WERUN_ADD_FOLLOW_PATH: &str = "/cgi-bin/mmoc-bin/hardware/addfollow";
/// CGI number for `hardware/delfollow` (1792).
pub const WERUN_DEL_FOLLOW_CGI: u16 = 1792;
/// Short-link path for `hardware/delfollow`.
pub const WERUN_DEL_FOLLOW_PATH: &str = "/cgi-bin/mmoc-bin/hardware/delfollow";
/// CGI number for `hardware/getsteplist` (1734).
pub const WERUN_STEP_LIST_CGI: u16 = 1734;
/// Short-link path for `hardware/getsteplist`.
pub const WERUN_STEP_LIST_PATH: &str = "/cgi-bin/mmoc-bin/hardware/getsteplist";
/// CGI number for `hardware/uploaddevicestep` (1261).
pub const WERUN_UPLOAD_STEP_CGI: u16 = 1261;
/// Short-link path for `hardware/uploaddevicestep`.
pub const WERUN_UPLOAD_STEP_PATH: &str = "/cgi-bin/mmoc-bin/hardware/uploaddevicestep";

/// One entry in a WeRun leaderboard.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunRankEntry {
    /// Friend username.
    pub username: String,
    /// Display name (falls back to username).
    pub nickname: String,
    /// Step count.
    pub steps: u32,
    /// One-based rank position.
    pub rank: u32,
    /// Received like count.
    pub like_count: u32,
    /// Whether the current user has liked this entry.
    pub liked_by_me: bool,
}

/// Decoded leaderboard reply from `getuserranklike` (CGI 1042).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunRankReply {
    /// Leaderboard identifier.
    pub rank_id: Option<String>,
    /// Champion banner cover URL.
    pub champion_cover_url: Option<String>,
    /// Champion motto text.
    pub champion_motto: Option<String>,
    /// Optional charity donation URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub donation_url: Option<String>,
    /// Current account's cover URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub my_cover_url: Option<String>,
    /// Ranked entries sorted by rank then steps descending.
    pub entries: Vec<WeRunRankEntry>,
}

/// Action button shown on a WeRun profile card.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunActionButton {
    /// Button title.
    pub title: String,
    /// Target URL.
    pub url: String,
    /// Optional icon URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

/// One day of step counts.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunStepDay {
    /// Day timestamp in Unix seconds.
    pub timestamp: u32,
    /// Recorded step count.
    pub steps: u32,
}

/// One user who liked a WeRun record.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunLikeUser {
    /// Liking user's username.
    pub username: String,
    /// Like timestamp in Unix seconds.
    pub timestamp: u32,
}

/// Detailed WeRun user profile from `getuserrankdetail` (CGI 1043).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunUserProfile {
    /// Target username.
    pub username: String,
    /// Cover image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Profile motto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motto: Option<String>,
    /// Today's step count.
    pub today_steps: u32,
    /// Today's rank.
    pub rank: u32,
    /// Like count received.
    pub like_count: u32,
    /// Whether liked by the caller.
    pub is_liked: bool,
    /// Whether cover is liked by the caller.
    pub is_liked_cover: bool,
    /// Whether the target follows the caller.
    pub is_follower: bool,
    /// Optional donation link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub donation_url: Option<String>,
    /// Action buttons.
    pub buttons: Vec<WeRunActionButton>,
    /// Followed usernames.
    pub follows: Vec<String>,
    /// Recent daily step samples.
    pub recent_steps: Vec<WeRunStepDay>,
    /// Users who liked today's record.
    #[serde(default)]
    pub like_list: Vec<WeRunLikeUser>,
}

/// One daily history record from `getsportrecordhistory` (CGI 4835).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunHistoryDay {
    /// Day timestamp in Unix seconds.
    pub timestamp: u32,
    /// Step count for the day.
    pub steps: u32,
    /// Rank description text.
    pub rank_desc: String,
    /// Like count received.
    pub like_count: u32,
    /// Daily step goal.
    pub sport_goal: u32,
    /// Whether liked by the caller.
    #[serde(default)]
    pub is_like: bool,
    /// Detailed likers.
    #[serde(default)]
    pub like_list: Vec<WeRunLikeUser>,
}

/// Step-list sample from `hardware/getsteplist` (CGI 1734).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WeRunStepItem {
    /// Sample timestamp in Unix seconds.
    pub timestamp: u32,
    /// Step count at `timestamp`.
    pub step: u32,
}

fn opt_str(fields: &[p::Field], num: u32) -> Result<Option<String>> {
    match p::optional_data(fields, num)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
        _ => Ok(None),
    }
}

fn opt_u32(fields: &[p::Field], num: u32) -> Result<Option<u32>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v as u32)),
        _ => Ok(None),
    }
}

fn repeated_bytes(fields: &[p::Field], num: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter(|f| f.number == num)
        .filter_map(|f| match &f.value {
            p::Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::WeRun, p::base_code(fields)?)
}

fn decode_like_item(bytes: &[u8]) -> Option<WeRunRankEntry> {
    let lf = p::decode(bytes).ok()?;
    let username = opt_str(&lf, 1).ok().flatten()?;
    if username.is_empty() {
        return None;
    }
    Some(WeRunRankEntry {
        nickname: username.clone(),
        username,
        steps: opt_u32(&lf, 2).ok().flatten().unwrap_or(0),
        rank: opt_u32(&lf, 3).ok().flatten().unwrap_or(0),
        like_count: opt_u32(&lf, 4).ok().flatten().unwrap_or(0),
        liked_by_me: opt_u32(&lf, 5).ok().flatten().unwrap_or(0) != 0,
    })
}

/// Encode `GetUserRankLikeCountRequest` (CGI 1042).
pub fn encode_werun_rank_like_request(
    account: &AccountState,
    rank_id: Option<&str>,
) -> Result<Vec<u8>> {
    let rid = rank_id.map(str::trim).filter(|s| !s.is_empty());
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(rid.is_none())),
        p::bytes(3, rid.unwrap_or("").as_bytes()),
        p::bytes(4, WERUN_APP_USERNAME.as_bytes()),
        p::bytes(5, b""),
        p::uint(6, 0),
    ])
}

/// Decode `GetUserRankLikeCountResponse` (CGI 1042).
pub fn decode_werun_rank_like_response(raw: &[u8]) -> Result<WeRunRankReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let champion_cover_url = opt_str(&f, 5)?.or(opt_str(&f, 17)?);
    let champion_motto = opt_str(&f, 6)?;
    let rank_id = opt_str(&f, 7)?;
    let donation_url = opt_str(&f, 14)?;
    let my_cover_url = opt_str(&f, 17)?;
    let mut entries = Vec::new();
    for rb in repeated_bytes(&f, 2) {
        if let Some(item) = decode_like_item(rb) {
            entries.push(item);
        }
    }
    if let Some(my_bytes) = p::optional_data(&f, 18)? {
        if let Some(me) = decode_like_item(my_bytes) {
            if !entries.iter().any(|e| e.username == me.username) {
                entries.push(me);
            }
        }
    }
    entries.sort_by_key(|a| (a.rank == 0, a.rank, Reverse(a.steps)));
    for (idx, entry) in entries.iter_mut().enumerate() {
        if entry.rank == 0 {
            entry.rank = (idx + 1) as u32;
        }
    }
    Ok(WeRunRankReply {
        rank_id,
        champion_cover_url,
        champion_motto,
        donation_url,
        my_cover_url,
        entries,
    })
}

/// Encode `GetUserRankDetailRequest` (CGI 1043).
pub fn encode_werun_user_profile_request(
    account: &AccountState,
    username: &str,
) -> Result<Vec<u8>> {
    let target = if username.trim().is_empty() {
        account.own_username.trim()
    } else {
        username.trim()
    };
    ensure!(!target.is_empty(), "WeRun username must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, target.as_bytes()),
        p::bytes(3, WERUN_APP_USERNAME.as_bytes()),
        p::uint(4, 1),
    ])
}

/// Decode `GetUserRankDetailResponse` (CGI 1043).
pub fn decode_werun_user_profile_response(raw: &[u8], username: &str) -> Result<WeRunUserProfile> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let cover_url = opt_str(&f, 2)?;
    let motto = opt_str(&f, 3)?;
    let desc_score = p::optional_data(&f, 4)?
        .and_then(|b| p::decode(b).ok())
        .and_then(|df| opt_u32(&df, 2).ok().flatten());
    let mut recent_steps = Vec::new();
    for sb in repeated_bytes(&f, 14) {
        if let Ok(sf) = p::decode(sb) {
            let timestamp = opt_u32(&sf, 1)?.unwrap_or(0);
            let steps = opt_u32(&sf, 2)?.unwrap_or(0);
            if timestamp > 0 || steps > 0 {
                recent_steps.push(WeRunStepDay { timestamp, steps });
            }
        }
    }
    let mut follows = Vec::new();
    for fb in repeated_bytes(&f, 15) {
        if let Ok(ff) = p::decode(fb) {
            if let Some(u) = opt_str(&ff, 2)?.or(opt_str(&ff, 1)?) {
                follows.push(u);
            }
        } else if let Ok(raw_s) = std::str::from_utf8(fb) {
            if !raw_s.trim().is_empty() {
                follows.push(raw_s.trim().to_owned());
            }
        }
    }
    let is_follower = opt_u32(&f, 16)?.unwrap_or(0) != 0;
    let mut buttons = Vec::new();
    let mut donation_url = None;
    for bb in repeated_bytes(&f, 17) {
        if let Ok(bf) = p::decode(bb) {
            let url = opt_str(&bf, 1)?.unwrap_or_default();
            let title = opt_str(&bf, 2)?.unwrap_or_default();
            let icon_url = opt_str(&bf, 3)?;
            if donation_url.is_none()
                && !url.is_empty()
                && (title.contains("捐赠") || url.contains("donate") || url.contains("gongyi"))
            {
                donation_url = Some(url.clone());
            }
            if !title.is_empty() || !url.is_empty() {
                buttons.push(WeRunActionButton {
                    title,
                    url,
                    icon_url,
                });
            }
        }
    }
    let is_liked_cover = opt_u32(&f, 18)?.unwrap_or(0) != 0;
    let rank = opt_u32(&f, 19)?.unwrap_or(0);
    let mut sport_steps = None;
    for sb in repeated_bytes(&f, 21) {
        if let Ok(sf) = p::decode(sb) {
            let sname = opt_str(&sf, 4)?.unwrap_or_default();
            let sunit = opt_str(&sf, 6)?.unwrap_or_default();
            let is_step =
                sname.contains("步数") || sname.eq_ignore_ascii_case("steps") || sunit == "步";
            if let Some(num) = opt_u32(&sf, 5)? {
                if is_step || sport_steps.is_none() || (sport_steps == Some(0) && num > 0) {
                    sport_steps = Some(num);
                    if is_step {
                        break;
                    }
                }
            }
        }
    }
    let latest_step = recent_steps
        .iter()
        .max_by_key(|d| d.timestamp)
        .map(|d| d.steps);
    let like_count = opt_u32(&f, 22)?.unwrap_or(0);
    let mut like_list = Vec::new();
    for lb in repeated_bytes(&f, 23) {
        if let Ok(lf) = p::decode(lb) {
            if let Some(u) = opt_str(&lf, 2)? {
                like_list.push(WeRunLikeUser {
                    username: u,
                    timestamp: opt_u32(&lf, 1)?.unwrap_or(0),
                });
            }
        }
    }
    let is_liked = opt_u32(&f, 24)?.unwrap_or(0) != 0;
    Ok(WeRunUserProfile {
        username: username.trim().to_owned(),
        cover_url,
        motto,
        today_steps: desc_score.or(sport_steps).or(latest_step).unwrap_or(0),
        rank,
        like_count,
        is_liked,
        is_liked_cover,
        is_follower,
        donation_url,
        buttons,
        follows,
        recent_steps,
        like_list,
    })
}

/// Encode `AddLikeRequest` (CGI 1041).
pub fn encode_werun_add_like_request(
    account: &AccountState,
    username: &str,
    rank_id: &str,
    like: bool,
) -> Result<Vec<u8>> {
    ensure!(
        !username.trim().is_empty(),
        "WeRun username must not be empty"
    );
    let u = username.trim().as_bytes();
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, u),
        p::bytes(3, WERUN_APP_USERNAME.as_bytes()),
        p::uint(4, u64::from(like)),
        p::bytes(5, rank_id.trim().as_bytes()),
        p::bytes(6, u),
    ])
}

/// Decode a status-only WeRun response.
pub fn decode_werun_ok_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)
}

/// Encode `GetUserHistoryPageRequest` (CGI 4835).
pub fn encode_werun_history_request(account: &AccountState, username: &str) -> Result<Vec<u8>> {
    let target = if username.trim().is_empty() {
        account.own_username.as_str()
    } else {
        username.trim()
    };
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, target.as_bytes()),
        p::uint(3, 1),
    ])
}

/// Decode `GetUserHistoryPageResponse` (CGI 4835).
pub fn decode_werun_history_response(raw: &[u8]) -> Result<Vec<WeRunHistoryDay>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut history = Vec::new();
    for db in repeated_bytes(&f, 2) {
        let Ok(df) = p::decode(db) else {
            continue;
        };
        let mut rank_desc = String::new();
        let mut rank_desc_score = None;
        if let Some(rd_bytes) = p::optional_data(&df, 2)? {
            if let Ok(rdf) = p::decode(rd_bytes) {
                if let Some(title) = opt_str(&rdf, 1)? {
                    rank_desc = title;
                }
                rank_desc_score = opt_u32(&rdf, 2)?;
            } else if let Ok(raw_s) = std::str::from_utf8(rd_bytes) {
                rank_desc = raw_s.trim().to_owned();
            }
        }
        let mut sport_steps = None;
        for sb in repeated_bytes(&df, 3) {
            if let Ok(sf) = p::decode(sb) {
                let sname = opt_str(&sf, 4)?.unwrap_or_default();
                let sunit = opt_str(&sf, 6)?.unwrap_or_default();
                let is_step =
                    sname.contains("步数") || sname.eq_ignore_ascii_case("steps") || sunit == "步";
                let num = opt_u32(&sf, 5)?.or(opt_u32(&sf, 11)?).or_else(|| {
                    opt_str(&sf, 10)
                        .ok()
                        .flatten()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                });
                if let Some(val) = num {
                    if is_step || sport_steps.is_none() || (sport_steps == Some(0) && val > 0) {
                        sport_steps = Some(val);
                        if is_step {
                            break;
                        }
                    }
                }
            }
        }
        let mut like_list = Vec::new();
        for lb in repeated_bytes(&df, 5) {
            if let Ok(lf) = p::decode(lb) {
                if let Some(u) = opt_str(&lf, 2)? {
                    like_list.push(WeRunLikeUser {
                        username: u,
                        timestamp: opt_u32(&lf, 1)?.unwrap_or(0),
                    });
                }
            }
        }
        let mut sport_goal = 0u32;
        for gb in repeated_bytes(&df, 7) {
            if let Ok(gf) = p::decode(gb) {
                if let Some(g) = opt_str(&gf, 4)?.and_then(|s| s.trim().parse::<u32>().ok()) {
                    sport_goal = g;
                    break;
                }
            }
        }
        if sport_goal == 0 {
            sport_goal = opt_u32(&df, 7)?.unwrap_or(0);
        }
        history.push(WeRunHistoryDay {
            timestamp: opt_u32(&df, 1)?.unwrap_or(0),
            rank_desc,
            steps: sport_steps.or(rank_desc_score).unwrap_or(0),
            like_count: opt_u32(&df, 4)?.unwrap_or(0),
            is_like: opt_u32(&df, 6)?.unwrap_or(0) != 0,
            sport_goal,
            like_list,
        });
    }
    Ok(history)
}

/// Encode `UpdateCoverRequest` (CGI 1040).
pub fn encode_werun_update_cover_request(
    account: &AccountState,
    cover_url: Option<&str>,
    motto: Option<&str>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base)];
    if let Some(c) = cover_url.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(p::bytes(2, c.as_bytes()));
    }
    if let Some(m) = motto.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(p::bytes(3, m.as_bytes()));
    }
    p::message(&parts)
}

/// Encode `UpdateRankSettingRequest` (CGI 1044).
pub fn encode_werun_rank_setting_request(account: &AccountState, flag: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, 1),
        p::uint(3, u64::from(flag)),
    ])
}

/// Encode `GetStepListRequest` (CGI 1734).
pub fn encode_werun_step_list_request(
    account: &AccountState,
    begin_time: u32,
    end_time: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(begin_time)),
        p::uint(3, u64::from(end_time)),
    ])
}

/// Decode `GetStepListResponse` (CGI 1734).
pub fn decode_werun_step_list_response(raw: &[u8]) -> Result<Vec<WeRunStepItem>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut items = Vec::new();
    for sb in repeated_bytes(&f, 2) {
        if let Ok(sf) = p::decode(sb) {
            let timestamp = opt_u32(&sf, 1)?.unwrap_or(0);
            let step = opt_u32(&sf, 2)?.unwrap_or(0);
            if timestamp > 0 {
                items.push(WeRunStepItem { timestamp, step });
            }
        }
    }
    Ok(items)
}

/// Encode `UploadDeviceStepRequest` (CGI 1261).
pub fn encode_werun_upload_step_request(
    account: &AccountState,
    steps: u32,
    from_time: u32,
    to_time: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let dev_id = hex::encode(&account.device.device_id);
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, dev_id.as_bytes()),
        p::bytes(3, b"iPhone"),
        p::uint(4, u64::from(from_time)),
        p::uint(5, u64::from(to_time)),
        p::uint(6, u64::from(steps)),
        p::bytes(7, b"Asia/Shanghai"),
        p::bytes(8, b"com.tencent.xin"),
        p::bytes(9, b"WeChat"),
        p::uint(10, u64::from(steps)),
        p::bytes(11, b"iPhone"),
        p::uint(13, u64::from(steps)),
    ])
}

/// Encode `GetWeRunFollowerListRequest` (CGI 1758).
pub fn encode_werun_followers_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base)])
}

/// Decode `GetWeRunFollowerListResponse` (CGI 1758).
pub fn decode_werun_followers_response(raw: &[u8]) -> Result<Vec<String>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "WeRun reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut followers = Vec::new();
    for fb in repeated_bytes(&f, 3) {
        if let Ok(ff) = p::decode(fb) {
            if let Some(u) = opt_str(&ff, 1)? {
                followers.push(u);
            }
        }
    }
    Ok(followers)
}

/// Encode `AddFollowRequest` (CGI 1777) or `DelFollowRequest` (CGI 1792).
pub fn encode_werun_follow_request(account: &AccountState, username: &str) -> Result<Vec<u8>> {
    let target = username.trim();
    ensure!(!target.is_empty(), "WeRun username must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, target.as_bytes())])
}

#[cfg(test)]
#[path = "werun_tests.rs"]
mod tests;
