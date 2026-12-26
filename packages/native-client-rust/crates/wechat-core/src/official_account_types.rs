//! Public data types, menu parsing, and `bizattrsync` attribute-mapping helpers
//! for Official Accounts.

use crate::message_summary::OfficialAccountArticleItem;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_profile::{OfficialAccountAttributeUpdate, OfficialAccountRow};
use wechat_protocol::official_accounts::BizAttrSyncReply;

const MAX_MENU_ITEMS: usize = 64;

/// Category of an Official Account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OfficialAccountKind {
    /// Subscription Account (`service_type == 0`), whose pushes normally appear in the Subscriptions folder.
    Subscription,
    /// Service Account (`service_type == 1`), whose pushes appear directly in the chat list.
    Service,
    /// Any other Official Account service type reported by WeChat.
    Other,
}

impl OfficialAccountKind {
    pub(crate) fn from_service_type(service_type: i32) -> Self {
        match service_type {
            0 => Self::Subscription,
            1 => Self::Service,
            _ => Self::Other,
        }
    }
}

/// Interaction type of an Official Account custom menu item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OfficialAccountMenuItemKind {
    /// Parent menu group containing child buttons (`type == 0`).
    Group,
    /// Click action sent to the Official Account backend (`type == 1`).
    Click,
    /// Web link opened in a browser (`type == 2`).
    View,
    /// Mini Program launch button (`type == 5`).
    MiniProgram,
    /// Other menu button type declared by the account.
    Other,
}

/// One second-level menu button under an Official Account menu group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountSubMenuItem {
    /// Server-assigned menu button identifier, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Display label shown on the button.
    pub name: String,
    /// Interaction kind of this button.
    pub kind: OfficialAccountMenuItemKind,
    /// Click key submitted for `click` buttons. Omitted for other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    /// Target URL for `view` buttons when valid `http` or `https`. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// One top-level custom menu button advertised in an Official Account's `MMBizMenu` metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountMenuItem {
    /// Server-assigned menu button identifier, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Display label shown on the button.
    pub name: String,
    /// Interaction kind of this button.
    pub kind: OfficialAccountMenuItemKind,
    /// Click key submitted for `click` buttons. Omitted for other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    /// Target URL for `view` buttons when valid `http` or `https`. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Child menu buttons when `kind` is `group`. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub sub_items: Vec<OfficialAccountSubMenuItem>,
}

/// Public profile and local state of one Official Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccount {
    /// WeChat username of the Official Account (for example `gh_…` or a verified system ID).
    pub id: String,
    /// Display name shown in lists (local remark, nickname, alias, or ID).
    pub display_name: String,
    /// Account nickname when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub nickname: Option<String>,
    /// Public WeChat alias (ID handle) when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    /// Whether this is a Subscription Account, Service Account, or other type.
    pub kind: OfficialAccountKind,
    /// True when the signed-in account currently follows this Official Account (`flag & 1`).
    pub followed: bool,
    /// True when WeChat's Official Account verification bit is set (`verify_flag & 8`).
    pub verified: bool,
    /// Verification authority or organization description when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub verify_info: Option<String>,
    /// Account introduction / signature when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signature: Option<String>,
    /// True when the account is starred (`flag & 0x40`).
    pub starred: bool,
    /// True when notifications from this account are muted (`flag & 0x200`).
    pub muted: bool,
    /// True when this account's chat is pinned (`flag & 0x800`).
    pub pinned: bool,
    /// True when the account advertises custom menu buttons in stored metadata.
    pub has_menu: bool,
    /// Total count of custom menu buttons (including nested child buttons).
    pub menu_item_count: u32,
    /// True when an avatar can be fetched through the contact avatar route.
    pub avatar_available: bool,
    /// Last attribute sync version stored in `biz_info.sync_version`, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sync_version: Option<String>,
}

/// Paginated list of followed Official Accounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountList {
    /// Followed Official Accounts on this page.
    pub items: Vec<OfficialAccount>,
    /// Opaque continuation token for the next page, when more accounts match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    /// Total number of followed Official Accounts matching the filter.
    pub total: u32,
}

/// Query parameters for listing followed Official Accounts.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialAccountsQuery {
    /// Optional local text filter matched case-insensitively (with full-width
    /// folding and Chinese pinyin matching) against name, remark, alias, ID,
    /// signature and verification text. Also accepts `search` and `query` as
    /// aliases.
    #[serde(default, alias = "search", alias = "query")]
    #[ts(optional)]
    pub q: Option<String>,
    /// Filter by Official Account kind (`subscription`, `service`, `other`).
    #[serde(default)]
    #[ts(optional)]
    pub kind: Option<OfficialAccountKind>,
    /// Filter by starred state when provided.
    #[serde(default)]
    #[ts(optional)]
    pub starred: Option<bool>,
    /// Maximum number of accounts to return (1 to 200; default 50).
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
    /// Opaque pagination cursor from an earlier page's `nextCursor`.
    #[serde(default)]
    #[ts(optional)]
    pub cursor: Option<String>,
}

/// One Official Account article push in the chronological feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountFeedItem {
    /// Message ID to pass to `GET /messages/{id}/article?item=<N>` to read an article.
    pub message_id: String,
    /// Username of the Official Account that sent this push.
    pub account_id: String,
    /// Display name of the Official Account.
    pub account_name: String,
    /// Category of the Official Account (`subscription`, `service`, `other`).
    pub account_kind: OfficialAccountKind,
    /// When the push message was created, as an RFC 3339 timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub created_at: Option<String>,
    /// Articles contained in this push in order (`0` is the cover article; `1..N-1` are secondary articles).
    pub articles: Vec<OfficialAccountArticleItem>,
}

/// Paginated chronological feed of Official Account article pushes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountFeed {
    /// Article pushes on this page, newest first.
    pub items: Vec<OfficialAccountFeedItem>,
    /// Opaque continuation token for the next page, when older pushes exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    /// Populated when `search` is set: `true` if every saved push was scanned or
    /// the page filled cleanly, `false` if the per-request scan limit was reached
    /// before filling `limit` so `nextCursor` continues scanning older pushes.
    /// Omitted when `search` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scan_complete: Option<bool>,
}

/// Query parameters for reading the Official Accounts article feed.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialAccountFeedQuery {
    /// Restrict the feed to one Official Account username. Omit for all followed Official Accounts.
    #[serde(default)]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Optional local text filter matched case-insensitively (with full-width
    /// folding and publisher pinyin matching) against saved article titles,
    /// digests, URLs and publisher metadata. Whitespace-separated terms use AND
    /// semantics. Also accepts `q` and `query` as aliases.
    #[serde(default, alias = "q", alias = "query")]
    #[ts(optional)]
    pub search: Option<String>,
    /// Maximum number of pushes to return (1 to 200; default 50).
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
    /// Opaque pagination cursor from an earlier page's `nextCursor`.
    #[serde(default)]
    #[ts(optional)]
    pub cursor: Option<String>,
}

fn clean_text(raw: &str, max: usize) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty() && trimmed.len() <= max && !trimmed.contains('\0')).then(|| {
        trimmed
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect()
    })
}

fn parse_menu_sub_button(
    value: &serde_json::Value,
    total: &mut usize,
) -> Option<OfficialAccountSubMenuItem> {
    if *total >= MAX_MENU_ITEMS {
        return None;
    }
    let obj = value.as_object()?;
    let name = obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| clean_text(s, 256))?;
    *total += 1;
    let raw_type = obj
        .get("type")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let id = obj.get("id").and_then(|v| match v {
        serde_json::Value::String(s) => clean_text(s, 128),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let kind = match raw_type {
        0 => OfficialAccountMenuItemKind::Group,
        1 => OfficialAccountMenuItemKind::Click,
        2 => OfficialAccountMenuItemKind::View,
        5 => OfficialAccountMenuItemKind::MiniProgram,
        _ => OfficialAccountMenuItemKind::Other,
    };
    let key = (kind == OfficialAccountMenuItemKind::Click)
        .then(|| {
            obj.get("key")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| clean_text(s, 512))
        })
        .flatten();
    let url = (kind == OfficialAccountMenuItemKind::View)
        .then(|| {
            obj.get("value")
                .or_else(|| obj.get("url"))
                .and_then(serde_json::Value::as_str)
                .and_then(|s| clean_text(s, 4096))
                .filter(|u| wechat_protocol::media::validate_shared_link_url(u).is_ok())
        })
        .flatten();
    Some(OfficialAccountSubMenuItem {
        id,
        name,
        kind,
        key,
        url,
    })
}

fn parse_menu_button(
    value: &serde_json::Value,
    total: &mut usize,
) -> Option<OfficialAccountMenuItem> {
    let base = parse_menu_sub_button(value, total)?;
    let obj = value.as_object()?;
    let sub_items: Vec<OfficialAccountSubMenuItem> = obj
        .get("sub_button_list")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|child| parse_menu_sub_button(child, total))
                .collect()
        })
        .unwrap_or_default();
    let kind = if !sub_items.is_empty() && base.kind == OfficialAccountMenuItemKind::Group {
        OfficialAccountMenuItemKind::Group
    } else {
        base.kind
    };
    Some(OfficialAccountMenuItem {
        id: base.id,
        name: base.name,
        kind,
        key: base.key,
        url: base.url,
        sub_items,
    })
}

/// Parse `MMBizMenu.button_list` from an Official Account's `external_info` JSON.
pub(crate) fn parse_menu_items(external_info: Option<&str>) -> Vec<OfficialAccountMenuItem> {
    let Some(raw) = external_info else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Object(root)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let menu_obj = match root.get("MMBizMenu") {
        Some(serde_json::Value::Object(map)) => Some(map.clone()),
        Some(serde_json::Value::String(text)) => serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.as_object().cloned()),
        _ => None,
    };
    let Some(menu) = menu_obj else {
        return Vec::new();
    };
    let Some(buttons) = menu
        .get("button_list")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    let mut total = 0usize;
    buttons
        .iter()
        .filter_map(|item| parse_menu_button(item, &mut total))
        .collect()
}

pub(crate) fn count_menu_items(items: &[OfficialAccountMenuItem]) -> u32 {
    items
        .iter()
        .map(|item| 1 + u32::try_from(item.sub_items.len()).unwrap_or(0))
        .sum()
}

pub(crate) fn verify_source_from_external(external_info: Option<&str>) -> Option<String> {
    let raw = external_info?;
    let serde_json::Value::Object(root) = serde_json::from_str::<serde_json::Value>(raw).ok()?
    else {
        return None;
    };
    let source = match root.get("VerifySource") {
        Some(serde_json::Value::Object(map)) => Some(map.clone()),
        Some(serde_json::Value::String(text)) => serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.as_object().cloned()),
        _ => None,
    }?;
    source
        .get("Description")
        .or_else(|| source.get("IntroUrl"))
        .and_then(serde_json::Value::as_str)
        .and_then(|s| clean_text(s, 1024))
}

pub(crate) fn service_type_from_external(external_info: Option<&str>) -> Option<i32> {
    let raw = external_info?;
    let serde_json::Value::Object(root) = serde_json::from_str::<serde_json::Value>(raw).ok()?
    else {
        return None;
    };
    match root.get("ServiceType") {
        Some(serde_json::Value::Number(n)) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
        Some(serde_json::Value::String(s)) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

pub(crate) fn official_account_from_row(row: &OfficialAccountRow) -> OfficialAccount {
    let display_name = row
        .remark
        .clone()
        .or_else(|| row.nickname.clone())
        .or_else(|| row.alias.clone())
        .unwrap_or_else(|| row.username.clone());
    let menu = parse_menu_items(row.external_info.as_deref());
    let menu_item_count = count_menu_items(&menu);
    let verify_info = row
        .verify_info
        .clone()
        .or_else(|| verify_source_from_external(row.external_info.as_deref()));
    let avatar_available =
        row.small_head_url.is_some() || row.big_head_url.is_some() || row.brand_icon_url.is_some();
    OfficialAccount {
        id: row.username.clone(),
        display_name,
        nickname: row.nickname.clone(),
        alias: row.alias.clone(),
        kind: OfficialAccountKind::from_service_type(row.service_type),
        followed: (row.flag & 1) != 0,
        verified: (row.verify_flag & 8) != 0,
        verify_info,
        signature: row.signature.clone(),
        starred: (row.flag & 0x40) != 0,
        muted: (row.flag & 0x200) != 0,
        pinned: (row.flag & 0x800) != 0,
        has_menu: menu_item_count > 0,
        menu_item_count,
        avatar_available,
        sync_version: row.sync_version.clone(),
    }
}

pub(crate) fn official_account_with_update(
    existing: &OfficialAccountRow,
    update: &OfficialAccountAttributeUpdate,
) -> OfficialAccount {
    let mut merged = existing.clone();
    if let Some(ref v) = update.nickname {
        merged.nickname = Some(v.clone());
    }
    if let Some(ref v) = update.alias {
        merged.alias = Some(v.clone());
    }
    if let Some(ref v) = update.small_head_url {
        merged.small_head_url = Some(v.clone());
    }
    if let Some(ref v) = update.big_head_url {
        merged.big_head_url = Some(v.clone());
    }
    if let Some(ref v) = update.signature {
        merged.signature = (!v.is_empty()).then(|| v.clone());
    }
    if let Some(ref v) = update.verify_info {
        merged.verify_info = (!v.is_empty()).then(|| v.clone());
    }
    if let Some(v) = update.service_type {
        merged.service_type = v;
    }
    if let Some(v) = update.brand_flag {
        merged.brand_flag = v;
    }
    if let Some(ref v) = update.external_info {
        merged.external_info = Some(v.clone());
    }
    if let Some(ref v) = update.brand_info {
        merged.brand_info = Some(v.clone());
    }
    if let Some(ref v) = update.brand_icon_url {
        merged.brand_icon_url = Some(v.clone());
    }
    if let Some(ref v) = update.sync_version {
        merged.sync_version = Some(v.clone());
    }
    official_account_from_row(&merged)
}

fn parse_attr_i32(reply: &BizAttrSyncReply, key: &str) -> Option<i32> {
    reply.get(key)?.trim().parse::<i32>().ok()
}

fn parse_attr_u32(reply: &BizAttrSyncReply, key: &str) -> Option<u32> {
    reply.get(key)?.trim().parse::<u32>().ok()
}

fn build_external_info(existing: Option<&str>, reply: &BizAttrSyncReply) -> Option<String> {
    let mut map: serde_json::Map<String, serde_json::Value> = existing
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(raw_ext) = reply.get("ExternalInfo") {
        if let Ok(serde_json::Value::Object(ext)) =
            serde_json::from_str::<serde_json::Value>(raw_ext)
        {
            for (k, v) in ext {
                map.insert(k, v);
            }
        }
    }
    let mut changed = false;
    for key in [
        "MMBizMenu",
        "VerifySource",
        "RegisterSource",
        "WxaAppInfo",
        "BindWxaInfo",
        "IsHideInputToolbarInMsg",
        "InteractiveMode",
        "ServiceType",
        "ConnectorMsgType",
        "Appid",
    ] {
        let Some(raw) = reply.get(key) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        changed = true;
        let parsed = serde_json::from_str::<serde_json::Value>(raw)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()));
        map.insert(key.to_owned(), parsed);
    }
    if !changed && reply.get("ExternalInfo").is_none() {
        return None;
    }
    serde_json::to_string(&serde_json::Value::Object(map)).ok()
}

pub(crate) fn build_attribute_update(
    username: &str,
    existing_external: Option<&str>,
    reply: &BizAttrSyncReply,
) -> OfficialAccountAttributeUpdate {
    let non_empty = |key| reply.get(key).filter(|v| !v.is_empty()).map(str::to_owned);
    let sync_version =
        (!reply.last_attr_version.is_empty()).then(|| STANDARD.encode(&reply.last_attr_version));
    let external_info = build_external_info(existing_external, reply);
    let service_type = parse_attr_i32(reply, "ServiceType")
        .or_else(|| service_type_from_external(external_info.as_deref()));
    OfficialAccountAttributeUpdate {
        username: username.to_owned(),
        nickname: non_empty("NickName"),
        alias: non_empty("Alias"),
        small_head_url: non_empty("SmallHeadImgUrl"),
        big_head_url: non_empty("BigHeadImgUrl"),
        signature: reply.get("Signature").map(str::to_owned),
        verify_info: reply.get("VerifyInfo").map(str::to_owned),
        service_type,
        brand_flag: parse_attr_u32(reply, "BrandFlag"),
        external_info,
        brand_info: non_empty("BrandInfo"),
        brand_icon_url: non_empty("BrandIconURL").or_else(|| non_empty("BrandIconUrl")),
        sync_version,
    }
}
