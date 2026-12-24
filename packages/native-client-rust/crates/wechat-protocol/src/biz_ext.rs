//! Official Account (Biz) profile v2, custom menu click, subscribe message, and timeline recommend codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

/// CGI number for `bizprofilev2` (2899).
pub const BIZ_PROFILE_V2_CGI: u16 = 2899;
/// Short-link path for `bizprofilev2`.
pub const BIZ_PROFILE_V2_PATH: &str = "/cgi-bin/mmbiz-bin/bizattr/bizprofilev2";
/// CGI number for `clickcommand` (359).
pub const CLICK_COMMAND_CGI: u16 = 359;
/// Short-link path for `clickcommand`.
pub const CLICK_COMMAND_PATH: &str = "/cgi-bin/micromsg-bin/clickcommand";
/// CGI number for `subscribemsg` (2920).
pub const SUBSCRIBE_MSG_CGI: u16 = 2920;
/// Short-link path for `subscribemsg`.
pub const SUBSCRIBE_MSG_PATH: &str = "/cgi-bin/mmbiz-bin/bizattr/subscribemsg";
/// CGI number for `getrecommendfeedsv2` (4326).
pub const TIMELINE_RECOMMEND_FEEDS_V2_CGI: u16 = 4326;
/// Short-link path for `getrecommendfeedsv2`.
pub const TIMELINE_RECOMMEND_FEEDS_V2_PATH: &str =
    "/cgi-bin/mmbiz-bin/timeline/getrecommendfeedsv2";

/// One article entry returned in a Biz profile v2 message list.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizArticleItem {
    /// Article title.
    pub title: String,
    /// Article digest/summary.
    pub digest: String,
    /// Canonical article URL.
    pub content_url: String,
    /// Primary cover image URL.
    pub cover_url: Option<String>,
    /// Square cover image URL.
    pub cover_url_square: Option<String>,
    /// Author name, if present.
    pub author: Option<String>,
    /// Publish timestamp in Unix seconds.
    pub create_time: u32,
    /// Parent app-message group ID.
    pub group_id: u64,
    /// Zero-based index inside the group.
    pub item_index: u32,
    /// Display style code.
    pub item_show_type: u32,
    /// Read counter, if populated.
    pub read_num: u32,
    /// Like counter, if populated.
    pub like_num: u32,
}

/// One custom menu button (or nested sub-button) on an Official Account profile.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizMenuButton {
    /// Button ID.
    pub id: u32,
    /// Button type code.
    pub button_type: u32,
    /// Display label.
    pub name: String,
    /// Event key reported to `clickcommand`.
    pub key: String,
    /// Target URL or value string.
    pub value: String,
    /// Action type code.
    pub act_type: u32,
    /// Icon display flag.
    pub show_icon_type: u32,
    /// Optional native deep-link URL.
    pub native_url: Option<String>,
    /// Child buttons when this entry opens a submenu.
    pub sub_buttons: Vec<BizMenuButton>,
    /// Optional ECS Mini Program AppID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_mini_app_id: Option<String>,
    /// Optional ECS Mini Program username.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_mini_app_username: Option<String>,
    /// Optional ECS Mini Program page path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_mini_app_path: Option<String>,
    /// Optional ECS Mini Program launch scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_mini_app_scene: Option<u32>,
    /// Optional ECS Mini Program version type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_mini_app_version_type: Option<u32>,
    /// Optional ECS H5 fallback URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_h5_url: Option<String>,
    /// Optional ECS native URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecs_native_uri: Option<String>,
}

/// Decoded response from `bizprofilev2` (CGI 2899).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizProfileReply {
    /// Official Account username (`gh_...`).
    pub username: String,
    /// Account nickname, if present.
    pub nickname: Option<String>,
    /// Account avatar URL (populated via contact enrichment).
    pub brand_icon_url: Option<String>,
    /// Service type code.
    pub service_type: u32,
    /// Number of original articles.
    pub original_article_count: u32,
    /// Number of friends following this account.
    pub friend_subscribe_count: u32,
    /// Formatted original-content label.
    pub original_content_str: Option<String>,
    /// Formatted friend-follower label.
    pub friend_subscribe_str: Option<String>,
    /// Account biography/signature (opaque base64 tokens filtered out).
    pub signature: Option<String>,
    /// Verification description, if populated.
    pub verify_info: Option<String>,
    /// Whether the account is verified.
    pub is_verified: bool,
    /// Region string, if available.
    pub region: Option<String>,
    /// Whether the current user follows this account.
    pub is_subscribed: bool,
    /// Recent article entries.
    pub articles: Vec<BizArticleItem>,
    /// Custom menu buttons.
    pub menu_buttons: Vec<BizMenuButton>,
    /// Base64-encoded pagination cursor for the next message page.
    pub next_offset_base64: Option<String>,
    /// Whether additional message pages remain.
    pub has_more: bool,
}

/// One template subscription entry returned by `subscribemsg` (CGI 2920).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeMsgItemSummary {
    /// Subscription template ID.
    pub template_id: String,
    /// Template display title.
    pub title: String,
    /// Raw setting status code.
    pub setting_status: u32,
    /// Whether notifications for this template are enabled.
    pub is_open: bool,
    /// Whether this template is banned by the server.
    pub is_ban: bool,
}

/// Decoded response from `subscribemsg` (CGI 2920).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeMsgReply {
    /// Whether the request succeeded.
    pub ok: bool,
    /// Global subscription switch for this account.
    pub is_open: bool,
    /// Raw notification switch status integer.
    pub notify_switch_status: u32,
    /// Template-level subscription items.
    #[serde(default)]
    pub items: Vec<SubscribeMsgItemSummary>,
    /// Optional human-readable detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One recommended article/video card from `getrecommendfeedsv2` (CGI 4326).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizRecommendFeedItem {
    /// Stable document identifier (URL, card ID, or title fallback).
    pub doc_id: String,
    /// Card title text.
    pub title: String,
    /// Card digest or recommendation wording.
    pub summary: String,
    /// Target article/video URL.
    pub url: String,
    /// Source Official Account display name or username.
    pub source: String,
    /// Source avatar URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_avatar: Option<String>,
    /// Thumbnail image URLs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thumb_urls: Vec<String>,
    /// Optional publish timestamp string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_time: Option<String>,
    /// Friend avatar URLs associated with the recommendation card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub friend_avatars: Vec<String>,
    /// Optional recommendation tag label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_label: Option<String>,
    /// Item kind (`"article"` or `"video"`).
    pub item_type: String,
    /// Optional opaque canvas buffer string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_buffer: Option<String>,
}

/// Decoded page returned by `getrecommendfeedsv2` (CGI 4326).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizRecommendFeedPage {
    /// Recommended items in server order.
    pub items: Vec<BizRecommendFeedItem>,
    /// Base64-encoded continuation cursor for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_buffer_base64: Option<String>,
    /// Whether another page may be available.
    pub has_more: bool,
}

fn opt_str(fields: &[p::Field], num: u32) -> Result<Option<String>> {
    match p::optional_data(fields, num)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
        _ => Ok(None),
    }
}

fn opt_bytes(fields: &[p::Field], num: u32) -> Result<Option<&[u8]>> {
    p::optional_data(fields, num)
}

fn opt_u32(fields: &[p::Field], num: u32) -> Result<Option<u32>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v as u32)),
        _ => Ok(None),
    }
}

fn opt_u64(fields: &[p::Field], num: u32) -> Result<Option<u64>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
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
    ServiceRejected::check(Service::Biz, p::base_code(fields)?)
}

fn is_likely_base64_blob(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 24
        && !t.contains(' ')
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
}

fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

fn http_url(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let t = s.trim();
    (t.starts_with("http://") || t.starts_with("https://")).then(|| t.to_owned())
}

fn decode_ecs_jump(raw: &[u8], btn: &mut BizMenuButton) {
    let Ok(ef) = p::decode(raw) else { return };
    let shop_appid = opt_str(&ef, 3).ok().flatten().filter(|s| !s.is_empty());
    let Ok(Some(ji_raw)) = opt_bytes(&ef, 2) else {
        return;
    };
    let Ok(jf) = p::decode(ji_raw) else { return };
    if let Ok(Some(ma_raw)) = opt_bytes(&jf, 2) {
        if let Ok(mf) = p::decode(ma_raw) {
            btn.ecs_mini_app_id = opt_str(&mf, 1)
                .ok()
                .flatten()
                .filter(|s| !s.is_empty())
                .or(shop_appid);
            btn.ecs_mini_app_username = opt_str(&mf, 2).ok().flatten().filter(|s| !s.is_empty());
            btn.ecs_mini_app_path = opt_str(&mf, 3).ok().flatten().filter(|s| !s.is_empty());
            btn.ecs_mini_app_scene = opt_u32(&mf, 4).ok().flatten();
            btn.ecs_mini_app_version_type = opt_u32(&mf, 6).ok().flatten();
        }
    }
    if let Ok(Some(h5_raw)) = opt_bytes(&jf, 4) {
        if let Ok(hf) = p::decode(h5_raw) {
            btn.ecs_h5_url = opt_str(&hf, 1).ok().flatten().filter(|s| !s.is_empty());
        }
    }
    if btn.ecs_h5_url.is_none() {
        if let Ok(Some(la_raw)) = opt_bytes(&jf, 3) {
            if let Ok(lf) = p::decode(la_raw) {
                btn.ecs_h5_url = opt_str(&lf, 4).ok().flatten().filter(|s| !s.is_empty());
            }
        }
    }
    if let Ok(Some(nat_raw)) = opt_bytes(&jf, 6) {
        if let Ok(nf) = p::decode(nat_raw) {
            btn.ecs_native_uri = opt_str(&nf, 1).ok().flatten().filter(|s| !s.is_empty());
        }
    }
}

fn decode_biz_menu_button(raw: &[u8], depth: u8) -> Option<BizMenuButton> {
    if depth > 3 {
        return None;
    }
    let bf = p::decode(raw).ok()?;
    let name = opt_str(&bf, 3).ok().flatten().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let mut sub_buttons = Vec::new();
    for sb in repeated_bytes(&bf, 6) {
        if let Some(sub) = decode_biz_menu_button(sb, depth + 1) {
            sub_buttons.push(sub);
        }
    }
    let mut btn = BizMenuButton {
        id: opt_u32(&bf, 1).ok().flatten().unwrap_or(0),
        button_type: opt_u32(&bf, 2).ok().flatten().unwrap_or(0),
        name,
        key: opt_str(&bf, 4).ok().flatten().unwrap_or_default(),
        value: opt_str(&bf, 5).ok().flatten().unwrap_or_default(),
        act_type: opt_u32(&bf, 7).ok().flatten().unwrap_or(0),
        show_icon_type: opt_u32(&bf, 9).ok().flatten().unwrap_or(0),
        native_url: opt_str(&bf, 8).ok().flatten(),
        sub_buttons,
        ..Default::default()
    };
    if let Ok(Some(ecs_raw)) = opt_bytes(&bf, 10) {
        decode_ecs_jump(ecs_raw, &mut btn);
    }
    Some(btn)
}

fn decode_biz_articles(ml_bytes: &[u8]) -> Result<(Vec<BizArticleItem>, Option<String>, bool)> {
    let ml = p::decode(ml_bytes)?;
    let mut next_offset_base64 = None;
    let mut has_more = false;
    if let Some(paging) = opt_bytes(&ml, 5)? {
        let pf = p::decode(paging)?;
        let is_end = opt_u32(&pf, 2)?.unwrap_or(0) != 0;
        if let Some(off) = opt_bytes(&pf, 1)? {
            if !off.is_empty() {
                next_offset_base64 = Some(STANDARD.encode(off));
                has_more = !is_end;
            }
        }
    }
    let mut articles = Vec::new();
    for (msg_idx, msg_bytes) in repeated_bytes(&ml, 1).into_iter().enumerate() {
        let Ok(mf) = p::decode(msg_bytes) else {
            continue;
        };
        let comm_create_time = opt_bytes(&mf, 1)?
            .and_then(|b| p::decode(b).ok())
            .and_then(|cf| opt_u32(&cf, 3).ok().flatten())
            .unwrap_or(0);
        let Ok(Some(app_msg)) = opt_bytes(&mf, 6) else {
            continue;
        };
        let Ok(af) = p::decode(app_msg) else {
            continue;
        };
        let (app_msg_id, base_create_time) = opt_bytes(&af, 1)?
            .and_then(|b| p::decode(b).ok())
            .map(|abf| {
                (
                    opt_u64(&abf, 1).ok().flatten().unwrap_or(0),
                    opt_u32(&abf, 2).ok().flatten().unwrap_or(0),
                )
            })
            .unwrap_or((0, 0));
        let effective_time = if comm_create_time != 0 {
            comm_create_time
        } else {
            base_create_time
        };
        let group_id = if app_msg_id != 0 {
            app_msg_id
        } else {
            (u64::from(effective_time) << 16) | (msg_idx as u64)
        };
        for (detail_idx, detail_bytes) in repeated_bytes(&af, 2).into_iter().enumerate() {
            let Ok(df) = p::decode(detail_bytes) else {
                continue;
            };
            let title = opt_str(&df, 1)?.unwrap_or_default();
            let content_url = opt_str(&df, 5)?.or(opt_str(&df, 6)?).unwrap_or_default();
            if title.is_empty() || content_url.is_empty() {
                continue;
            }
            let (read_num, like_num) = opt_bytes(&df, 67)?
                .and_then(|b| p::decode(b).ok())
                .map(|st| {
                    (
                        opt_u32(&st, 1).ok().flatten().unwrap_or(0),
                        opt_u32(&st, 2).ok().flatten().unwrap_or(0),
                    )
                })
                .unwrap_or((0, 0));
            articles.push(BizArticleItem {
                title,
                digest: opt_str(&df, 2)?.unwrap_or_default(),
                content_url,
                cover_url: opt_str(&df, 9)?
                    .or(opt_str(&df, 7)?)
                    .or(opt_str(&df, 32)?)
                    .or(opt_str(&df, 33)?)
                    .or(opt_str(&df, 8)?),
                cover_url_square: opt_str(&df, 8)?
                    .or(opt_str(&df, 7)?)
                    .or(opt_str(&df, 32)?)
                    .or(opt_str(&df, 9)?),
                author: opt_str(&df, 22)?,
                create_time: opt_u32(&df, 42)?
                    .or(opt_u32(&df, 49)?)
                    .unwrap_or(effective_time),
                group_id,
                item_index: opt_u32(&df, 4)?.unwrap_or(detail_idx as u32),
                item_show_type: opt_u32(&df, 10)?.unwrap_or(0),
                read_num,
                like_num,
            });
        }
    }
    Ok((articles, next_offset_base64, has_more))
}

/// Encode `BizProfileV2Req` (CGI 2899).
pub fn encode_biz_profile_v2_request(
    account: &AccountState,
    biz_username: &str,
    offset: &[u8],
    page_size: u32,
    session_id: u32,
) -> Result<Vec<u8>> {
    ensure!(
        !biz_username.trim().is_empty() && biz_username.len() <= 128,
        "Invalid Biz username"
    );
    let action_type = u64::from(!offset.is_empty());
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, biz_username.trim().as_bytes()),
        p::uint(3, action_type),
        p::bytes(4, offset),
        p::uint(5, u64::from(page_size.clamp(1, 30))),
        p::uint(7, u64::from(session_id)),
        p::uint(8, 126),
    ])
}

/// Decode `BizProfileV2Resp` (CGI 2899).
pub fn decode_biz_profile_v2_response(raw: &[u8], biz_username: &str) -> Result<BizProfileReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Biz profile reply too large"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let service_type = opt_bytes(&f, 2)?
        .and_then(|b| p::decode(b).ok())
        .and_then(|af| opt_u32(&af, 5).ok().flatten())
        .unwrap_or(0);
    let mut reply = BizProfileReply {
        username: biz_username.to_owned(),
        service_type,
        ..Default::default()
    };
    if let Some(base_info) = opt_bytes(&f, 3)? {
        let bf = p::decode(base_info)?;
        reply.original_article_count = opt_u32(&bf, 1)?.unwrap_or(0);
        reply.friend_subscribe_count = opt_u32(&bf, 2)?.unwrap_or(0);
        reply.is_subscribed =
            opt_u32(&bf, 3)?.unwrap_or(0) != 0 || opt_u32(&bf, 9)?.unwrap_or(0) != 0;
        reply.original_content_str = opt_str(&bf, 4)?;
        reply.friend_subscribe_str = opt_str(&bf, 5)?;
        reply.nickname = opt_str(&bf, 8)?;
    }
    if let Some(nc_bytes) = opt_bytes(&f, 23)? {
        if let Ok(nc) = p::decode(nc_bytes) {
            reply.signature = opt_str(&nc, 2)?.filter(|s| !is_likely_base64_blob(s));
        }
    }
    reply.region = opt_str(&f, 25)?;
    if let Some(svc_info) = opt_bytes(&f, 7)? {
        if let Ok(sf) = p::decode(svc_info) {
            if let Some(menu_info) = opt_bytes(&sf, 1)? {
                if let Ok(mf) = p::decode(menu_info) {
                    for bb in repeated_bytes(&mf, 4) {
                        if let Some(btn) = decode_biz_menu_button(bb, 0) {
                            reply.menu_buttons.push(btn);
                        }
                    }
                }
            }
        }
    }
    if let Some(msg_list) = opt_bytes(&f, 4)? {
        let (articles, next_off, has_more) = decode_biz_articles(msg_list)?;
        reply.articles = articles;
        reply.next_offset_base64 = next_off;
        reply.has_more = has_more;
    }
    Ok(reply)
}

/// Encode `ClickCommandRequest` (CGI 359) for an Official Account custom menu tap.
pub fn encode_click_command_request(
    account: &AccountState,
    biz_username: &str,
    button_id: u32,
    key: &str,
    click_type: u32,
) -> Result<Vec<u8>> {
    let user = biz_username.trim();
    ensure!(!user.is_empty(), "Invalid Biz username");
    let click_info = format!(
        "<info><id>{button_id}</id><key>{}</key><status>0</status><content></content></info>",
        key.trim()
    );
    let ctype = if click_type == 0 { 1 } else { click_type };
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(ctype)),
        p::bytes(3, click_info.as_bytes()),
        p::bytes(4, user.as_bytes()),
        p::uint(7, 1),
    ])
}

/// Decode `ClickCommandResponse` (CGI 359), verifying the base response code.
pub fn decode_click_command_response(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Click command reply too large"
    );
    let f = p::decode(raw)?;
    check_base(&f)
}

/// Encode a `SubscribeMsgReq` (CGI 2920) to query template subscription status.
pub fn encode_get_subscribe_msg_request(
    account: &AccountState,
    biz_username: &str,
) -> Result<Vec<u8>> {
    let uname = biz_username.trim();
    ensure!(
        !uname.is_empty() && uname.len() <= 128,
        "Invalid Biz username"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, uname.as_bytes()),
        p::uint(3, 1),
    ])
}

/// Encode a `SubscribeMsgReq` (CGI 2920) to toggle the global notification switch.
pub fn encode_set_subscribe_msg_request(
    account: &AccountState,
    biz_username: &str,
    is_open: bool,
) -> Result<Vec<u8>> {
    let uname = biz_username.trim();
    ensure!(
        !uname.is_empty() && uname.len() <= 128,
        "Invalid Biz username"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, uname.as_bytes()),
        p::uint(3, 2),
        p::uint(7, u64::from(is_open)),
        p::uint(16, if is_open { 1 } else { 2 }),
    ])
}

/// Decode `SubscribeMsgResp` (CGI 2920).
pub fn decode_subscribe_msg_response(raw: &[u8]) -> Result<SubscribeMsgReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Subscribe msg reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let is_open = opt_u32(&fields, 9)?.unwrap_or(1) != 0;
    let notify_switch_status = opt_u32(&fields, 22)?.unwrap_or(u32::from(is_open));
    let mut items = Vec::new();
    for ib in repeated_bytes(&fields, 2) {
        if let Ok(it) = p::decode(ib) {
            let template_id = opt_str(&it, 1)?.unwrap_or_default();
            let title = opt_str(&it, 4)?.unwrap_or_default();
            if !template_id.is_empty() || !title.is_empty() {
                items.push(SubscribeMsgItemSummary {
                    template_id,
                    title,
                    setting_status: opt_u32(&it, 6)?.unwrap_or(0),
                    is_open: opt_u32(&it, 8)?.unwrap_or(0) != 0,
                    is_ban: opt_u32(&it, 9)?.unwrap_or(0) != 0,
                });
            }
        }
    }
    Ok(SubscribeMsgReply {
        ok: true,
        is_open,
        notify_switch_status,
        items,
        detail: None,
    })
}

/// Encode `GetRecommendFeedsReq` (CGI 4326).
pub fn encode_recommend_feeds_v2_request(
    account: &AccountState,
    scene: u32,
    buffer: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::uint(2, u64::from(scene.max(1)))];
    if let Some(b) = buffer.filter(|x| !x.is_empty()) {
        parts.push(p::bytes(3, b));
    }
    p::message(&parts)
}

fn decode_recommend_card_item(
    item_raw: &[u8],
    card_id: &str,
    card_wording: Option<&str>,
    card_tag: Option<&str>,
    card_avatars: &[String],
    canvas_buf: Option<&str>,
) -> Option<BizRecommendFeedItem> {
    let itf = p::decode(item_raw).ok()?;
    let (biz_user, biz_nick, biz_icon) = p::optional_data(&itf, 1)
        .ok()
        .flatten()
        .and_then(|bb| p::decode(bb).ok())
        .map(|bf| {
            (
                opt_str(&bf, 1).ok().flatten().unwrap_or_default(),
                opt_str(&bf, 2).ok().flatten().unwrap_or_default(),
                http_url(opt_str(&bf, 3).ok().flatten()),
            )
        })
        .unwrap_or_default();
    let im_raw = opt_bytes(&itf, 2).ok().flatten()?;
    let imf = p::decode(im_raw).ok()?;
    let title = strip_html(&opt_str(&imf, 1).ok().flatten().unwrap_or_default());
    if title.is_empty() {
        return None;
    }
    let digest = strip_html(&opt_str(&imf, 2).ok().flatten().unwrap_or_default());
    let content_url = opt_str(&imf, 3).ok().flatten().unwrap_or_default();
    let mut thumb_urls = Vec::new();
    for tag in [4u32, 5, 6] {
        if let Some(u) = http_url(opt_str(&imf, tag).ok().flatten()) {
            if !thumb_urls.contains(&u) {
                thumb_urls.push(u);
            }
        }
    }
    if let Ok(Some(pic_raw)) = p::optional_data(&imf, 11) {
        if let Ok(pf) = p::decode(pic_raw) {
            for pb in repeated_bytes(&pf, 2) {
                if let Ok(ps) = std::str::from_utf8(pb) {
                    if let Some(u) = http_url(Some(ps.to_owned())) {
                        if !thumb_urls.contains(&u) {
                            thumb_urls.push(u);
                        }
                    }
                }
            }
        }
    }
    let item_wording = opt_str(&itf, 6)
        .ok()
        .flatten()
        .map(|s| strip_html(&s))
        .filter(|s| !s.is_empty());
    let item_tag = p::optional_data(&itf, 8)
        .ok()
        .flatten()
        .and_then(|tb| p::decode(tb).ok())
        .and_then(|tf| opt_str(&tf, 1).ok().flatten())
        .map(|s| strip_html(&s))
        .filter(|s| !s.is_empty());
    let item_canvas = opt_str(&itf, 10).ok().flatten().filter(|s| !s.is_empty());
    let create_time = opt_u32(&imf, 8).ok().flatten().unwrap_or(0);
    let show_type = opt_u32(&imf, 7).ok().flatten().unwrap_or(0);
    let source = if !biz_nick.is_empty() {
        biz_nick
    } else {
        biz_user
    };
    let doc_id = if !content_url.is_empty() {
        content_url.clone()
    } else if !card_id.is_empty() {
        card_id.to_owned()
    } else {
        title.clone()
    };
    Some(BizRecommendFeedItem {
        doc_id,
        title,
        summary: if !digest.is_empty() {
            digest
        } else {
            item_wording
                .or_else(|| card_wording.map(str::to_owned))
                .unwrap_or_default()
        },
        url: content_url,
        source,
        source_avatar: biz_icon,
        thumb_urls,
        publish_time: (create_time > 0).then(|| create_time.to_string()),
        friend_avatars: card_avatars.to_vec(),
        tag_label: item_tag.or_else(|| card_tag.map(str::to_owned)),
        item_type: if show_type == 5 {
            "video".into()
        } else {
            "article".into()
        },
        object_buffer: item_canvas.or_else(|| canvas_buf.map(str::to_owned)),
    })
}

/// Decode `GetRecommendFeedsResp` (CGI 4326).
pub fn decode_recommend_feeds_v2_response(raw: &[u8]) -> Result<BizRecommendFeedPage> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Biz recommend reply too large"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut items = Vec::new();
    for card_raw in repeated_bytes(&f, 2) {
        let Ok(cf) = p::decode(card_raw) else {
            continue;
        };
        let card_wording = opt_str(&cf, 9)
            .ok()
            .flatten()
            .map(|s| strip_html(&s))
            .filter(|s| !s.is_empty());
        let card_tag = p::optional_data(&cf, 10)
            .ok()
            .flatten()
            .and_then(|tb| p::decode(tb).ok())
            .and_then(|tf| opt_str(&tf, 1).ok().flatten())
            .map(|s| strip_html(&s))
            .filter(|s| !s.is_empty());
        let card_avatars: Vec<String> = repeated_bytes(&cf, 12)
            .into_iter()
            .filter_map(|b| std::str::from_utf8(b).ok())
            .filter_map(|s| http_url(Some(s.to_owned())))
            .collect();
        let canvas_buf = opt_str(&cf, 13).ok().flatten().filter(|s| !s.is_empty());
        let card_id = opt_str(&cf, 5).ok().flatten().unwrap_or_default();
        for item_raw in repeated_bytes(&cf, 2) {
            if let Some(item) = decode_recommend_card_item(
                item_raw,
                &card_id,
                card_wording.as_deref(),
                card_tag.as_deref(),
                &card_avatars,
                canvas_buf.as_deref(),
            ) {
                if !items
                    .iter()
                    .any(|existing: &BizRecommendFeedItem| existing.doc_id == item.doc_id)
                {
                    items.push(item);
                }
            }
        }
    }
    let last_buffer_base64 = opt_bytes(&f, 5)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = last_buffer_base64.is_some() && !items.is_empty();
    Ok(BizRecommendFeedPage {
        items,
        last_buffer_base64,
        has_more,
    })
}

#[cfg(test)]
#[path = "biz_ext_tests.rs"]
mod tests;
