//! WeChat Mini Program launch context carried from chat cards, Moments cards, or launch links.

use super::wxapkg::{normalize_route, AppConfig};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Official WeChat scene codes passed into `LaunchWxaAppRequest` and `App.onLaunch`.
pub mod scene {
    /// Discovery / recent list launch.
    pub const DISCOVERY_RECENT: u32 = 1001;
    /// Single-chat Mini Program card launch.
    pub const SINGLE_CHAT_CARD: u32 = 1007;
    /// Group-chat Mini Program card launch.
    pub const GROUP_CHAT_CARD: u32 = 1008;
    /// QR code scan launch.
    pub const QR_SCAN: u32 = 1011;
    /// Third-party app share launch.
    pub const APP_SHARE: u32 = 1036;
    /// Group-chat card carrying a share ticket.
    pub const GROUP_CARD_WITH_SHARE_TICKET: u32 = 1044;
    /// Moments card launch.
    pub const MOMENTS_CARD: u32 = 1154;
    /// Moments feed launch.
    pub const MOMENTS_FEED: u32 = 1155;
}

/// Optional referrer metadata passed across Mini Program navigations.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramReferrerInfo {
    /// Referring AppID, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Arbitrary JSON extra data supplied by the referrer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_data: Option<serde_json::Value>,
}

/// Parsed Mini Program launch context extracted from chat XML, Moments XML, or URLs.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramLaunchContext {
    /// Target Mini Program AppID (`wx...`).
    #[serde(default)]
    pub app_id: String,
    /// Original username (`gh_...@app`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Raw page path (may include `.html` suffix and query parameters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_path: Option<String>,
    /// Parsed query parameters merged from `page_path`.
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    /// Launch scene code (defaults to [`scene::DISCOVERY_RECENT`]).
    #[serde(default = "default_scene")]
    pub scene: u32,
    /// Optional share ticket from group chat cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_ticket: Option<String>,
    /// Optional requested package version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// Version type (`0` release, `1` debug, `2` trial).
    #[serde(default)]
    pub version_type: u32,
    /// Card title text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Source Mini Program display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_display_name: Option<String>,
    /// Card description text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Icon URL carried by the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Cover/thumbnail URL carried by the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Fallback web URL or original launch link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    /// Optional referrer metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_info: Option<MiniProgramReferrerInfo>,
    /// Chat peer ID when launched from a conversation card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_peer_id: Option<String>,
    /// Local account username launching the Mini Program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_username: Option<String>,
    /// Local account display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_display_name: Option<String>,
    /// Optional base64-encoded local `.wxapkg` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_wxapkg_base64: Option<String>,
    /// Whether this context references a built-in demo package.
    #[serde(default)]
    pub is_built_in_demo: bool,
    /// Original short link when launched via `#小程序://...` or `weixin://dl/...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_link: Option<String>,
}

fn default_scene() -> u32 {
    scene::DISCOVERY_RECENT
}

impl MiniProgramLaunchContext {
    /// Split `page_path` (e.g. `pages/detail/index.html?id=42&tag=a`) into normalized
    /// route (`pages/detail/index`) and merged query parameters.
    pub fn resolved_route_and_query(
        &self,
        fallback_entry: &str,
    ) -> (String, BTreeMap<String, String>) {
        let mut query = self.query.clone();
        let raw_path = self
            .page_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_entry);
        let (path_part, q_part) = match raw_path.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (raw_path, None),
        };
        if let Some(q) = q_part {
            for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
                query
                    .entry(k.into_owned())
                    .or_insert_with(|| v.into_owned());
            }
        }
        let route = normalize_route(path_part);
        let final_route = if route.is_empty() {
            normalize_route(fallback_entry)
        } else {
            route
        };
        (final_route, query)
    }

    /// Resolve route and query against `config`, falling back to `config.normalized_entry_page()`
    /// while preserving query parameters if the requested route does not exist in `config`.
    pub fn resolved_route_and_query_for_config(
        &self,
        config: &AppConfig,
    ) -> (String, BTreeMap<String, String>) {
        let fallback = config.normalized_entry_page();
        let (route, query) = self.resolved_route_and_query(&fallback);
        if !config.contains_route(&route) && !fallback.is_empty() {
            return (fallback, query);
        }
        (route, query)
    }

    /// Extract launch context from a WeChat chat `<appmsg>` node (subtype 33 or 36).
    pub fn from_chat_appmsg(
        app: Node<'_, '_>,
        chat_peer_id: Option<&str>,
        is_group: bool,
        account_username: Option<&str>,
    ) -> Option<Self> {
        let info = child_node(app, "weappinfo")?;
        let app_id = leaf_text(info, "appid").unwrap_or_default();
        let username = leaf_text(info, "username");
        if app_id.is_empty() && username.is_none() {
            return None;
        }
        let page_path = leaf_text(info, "pagepath");
        let share_ticket = leaf_text(info, "shareId")
            .or_else(|| leaf_text(info, "sharekey"))
            .or_else(|| leaf_text(info, "shareticket"));
        let version = leaf_text(info, "version").and_then(|v| v.parse::<u32>().ok());
        let raw_version_type = child_node(info, "pkginfo")
            .and_then(|pkg| leaf_text(pkg, "type"))
            .or_else(|| leaf_text(info, "versiontype"))
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        // Formal chat share cards may carry `<type>2</type>` alongside a positive release version.
        let version_type = if raw_version_type == 2 && version.unwrap_or(0) > 0 {
            0
        } else {
            raw_version_type
        };
        let scene = if share_ticket.is_some() && is_group {
            scene::GROUP_CARD_WITH_SHARE_TICKET
        } else if is_group {
            scene::GROUP_CHAT_CARD
        } else {
            scene::SINGLE_CHAT_CARD
        };

        let mut ctx = Self {
            app_id,
            username,
            page_path: page_path.clone(),
            query: BTreeMap::new(),
            scene,
            share_ticket,
            version,
            version_type,
            title: leaf_text(app, "title"),
            source_display_name: leaf_text(app, "sourcedisplayname")
                .or_else(|| leaf_text(info, "sourcedisplayname")),
            description: leaf_text(app, "des"),
            icon_url: leaf_text(info, "weappiconurl")
                .or_else(|| leaf_text(app, "weappiconurl"))
                .or_else(|| leaf_text(info, "brandiconurl")),
            cover_url: leaf_text(info, "weapppagethumbrawurl")
                .or_else(|| leaf_text(app, "thumburl")),
            web_url: leaf_text(app, "url"),
            referrer_info: None,
            chat_peer_id: chat_peer_id.map(str::to_string),
            account_username: account_username.map(str::to_string),
            account_display_name: None,
            local_wxapkg_base64: None,
            is_built_in_demo: false,
            short_link: None,
        };
        if let Some(ref p) = page_path {
            let (_, q) = ctx.resolved_route_and_query(p);
            ctx.query = q;
        }
        Some(ctx)
    }

    /// Extract launch context from a Moments `<TimelineObject>` node containing `<weappInfo>`.
    pub fn from_moments_timeline(
        root: Node<'_, '_>,
        account_username: Option<&str>,
    ) -> Option<Self> {
        let weapp = child_node(root, "weappInfo")?;
        let username = leaf_text(weapp, "appUserName");
        let app_id = leaf_text(weapp, "appId").unwrap_or_default();
        if app_id.is_empty() && username.is_none() {
            return None;
        }
        let page_path = leaf_text(weapp, "pagePath");
        let version = leaf_text(weapp, "version").and_then(|v| v.parse::<u32>().ok());
        let content = child_node(root, "ContentObject");
        let title = content.and_then(|c| leaf_text(c, "title"));
        let description = content.and_then(|c| leaf_text(c, "description"));
        let web_url = content.and_then(|c| leaf_text(c, "contentUrl"));
        let source_display_name = child_node(root, "appInfo")
            .and_then(|a| leaf_text(a, "appName"))
            .or_else(|| username.clone());

        let mut ctx = Self {
            app_id,
            username,
            page_path: page_path.clone(),
            query: BTreeMap::new(),
            scene: scene::MOMENTS_CARD,
            share_ticket: None,
            version,
            version_type: 0,
            title,
            source_display_name,
            description,
            icon_url: None,
            cover_url: None,
            web_url,
            referrer_info: None,
            chat_peer_id: None,
            account_username: account_username.map(str::to_string),
            account_display_name: None,
            local_wxapkg_base64: None,
            is_built_in_demo: false,
            short_link: None,
        };
        if let Some(ref p) = page_path {
            let (_, q) = ctx.resolved_route_and_query(p);
            ctx.query = q;
        }
        Some(ctx)
    }

    /// Parse a `#小程序://...` short link, `weixin://dl/business/?...`, or `mp.weixin.qq.com` /
    /// `servicewechat.com` Mini Program launch URL into a `MiniProgramLaunchContext`.
    pub fn from_url_or_short_link(input: &str, account_username: Option<&str>) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with("#小程序://") {
            return Some(Self {
                scene: scene::SINGLE_CHAT_CARD,
                account_username: account_username.map(str::to_string),
                short_link: Some(trimmed.to_string()),
                web_url: Some(trimmed.to_string()),
                ..Default::default()
            });
        }
        let parsed = url::Url::parse(trimmed).ok()?;
        let scheme = parsed.scheme().to_ascii_lowercase();
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let is_wxa_url = scheme == "weixin"
            || host == "mp.weixin.qq.com"
            || host == "servicewechat.com"
            || host.ends_with(".qq.com");
        if !is_wxa_url {
            return None;
        }
        let mut app_id = String::new();
        let mut username = None;
        let mut page_path = None;
        let mut short_link = None;
        let mut scene_val = scene::QR_SCAN;
        let mut version_type = 0u32;
        for (k, v) in parsed.query_pairs() {
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match k.as_ref() {
                "appid" | "appId" => app_id = val.to_string(),
                "username" | "userName" => username = Some(val.to_string()),
                "path" | "pagepath" | "pagePath" => page_path = Some(val.to_string()),
                "t" | "shortlink" | "shortLink" => {
                    if scheme == "weixin" && host == "dl" {
                        short_link = Some(trimmed.to_string());
                    }
                }
                "scene" => {
                    if let Ok(s) = val.parse::<u32>() {
                        scene_val = s;
                    }
                }
                "versionType" | "versiontype" => {
                    if let Ok(vt) = val.parse::<u32>() {
                        version_type = vt;
                    }
                }
                _ => {}
            }
        }
        if app_id.is_empty() && username.is_none() && short_link.is_none() {
            return None;
        }
        let mut ctx = Self {
            app_id,
            username,
            page_path: page_path.clone(),
            scene: scene_val,
            version_type,
            web_url: Some(trimmed.to_string()),
            account_username: account_username.map(str::to_string),
            short_link,
            ..Default::default()
        };
        if let Some(ref p) = page_path {
            let (_, q) = ctx.resolved_route_and_query(p);
            ctx.query = q;
        }
        Some(ctx)
    }
}

fn child_node<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    parent
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn leaf_text(parent: Node<'_, '_>, name: &str) -> Option<String> {
    let node = child_node(parent, name)?;
    let text = node.text()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}
