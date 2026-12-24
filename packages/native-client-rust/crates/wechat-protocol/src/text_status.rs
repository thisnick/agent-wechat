//! WeChat TextStatus (`modtextstatus`, icon config, self histories, delete, likes, and self info) codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// CGI number for `textstatusgeticonconfig` (4255).
pub const TEXT_STATUS_ICON_CONFIG_CGI: u16 = 4255;
/// Short-link path for `textstatusgeticonconfig`.
pub const TEXT_STATUS_ICON_CONFIG_PATH: &str = "/cgi-bin/micromsg-bin/textstatusgeticonconfig";
/// CGI number for `textstatusgetselfhistories` (4245).
pub const TEXT_STATUS_HISTORIES_CGI: u16 = 4245;
/// Short-link path for `textstatusgetselfhistories`.
pub const TEXT_STATUS_HISTORIES_PATH: &str = "/cgi-bin/micromsg-bin/textstatusgetselfhistories";
/// CGI number for `modtextstatus` (5293).
pub const MOD_TEXT_STATUS_CGI: u16 = 5293;
/// Short-link path for `modtextstatus`.
pub const MOD_TEXT_STATUS_PATH: &str = "/cgi-bin/micromsg-bin/modtextstatus";
/// CGI number for `textstatusdeleteselfhistory` (5967).
pub const TEXT_STATUS_DELETE_CGI: u16 = 5967;
/// Short-link path for `textstatusdeleteselfhistory`.
pub const TEXT_STATUS_DELETE_PATH: &str = "/cgi-bin/micromsg-bin/textstatusdeleteselfhistory";
/// CGI number for `textstatuslike` (4099).
pub const TEXT_STATUS_LIKE_CGI: u16 = 4099;
/// Short-link path for `textstatuslike`.
pub const TEXT_STATUS_LIKE_PATH: &str = "/cgi-bin/micromsg-bin/textstatuslike";
/// CGI number for `textstatusgetselflikeds` (6621).
pub const TEXT_STATUS_SELF_LIKEDS_CGI: u16 = 6621;
/// Short-link path for `textstatusgetselflikeds`.
pub const TEXT_STATUS_SELF_LIKEDS_PATH: &str = "/cgi-bin/micromsg-bin/textstatusgetselflikeds";
/// CGI number for `textstatusgetselfinfo` (5215).
pub const TEXT_STATUS_SELF_INFO_CGI: u16 = 5215;
/// Short-link path for `textstatusgetselfinfo`.
pub const TEXT_STATUS_SELF_INFO_PATH: &str = "/cgi-bin/micromsg-bin/textstatusgetselfinfo";

/// One status icon entry from `textstatusgeticonconfig` (CGI 4255).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusIconItem {
    /// Icon identifier string.
    pub icon_id: String,
    /// Localized display label.
    pub label: String,
    /// Localized icon category name.
    pub group_name: String,
}

/// One historical status record from `textstatusgetselfhistories` (CGI 4245).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusRecord {
    /// Server-assigned status ID.
    pub status_id: String,
    /// Icon/topic ID.
    pub icon_id: String,
    /// Optional topic display title.
    pub topic_title: Option<String>,
    /// User-entered status text.
    pub description: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Total likes received.
    pub liked_count: u32,
}

/// Reply payload shared across icon config, history, publish, and delete operations.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusReply {
    /// Returned status icons (for `textstatusgeticonconfig`).
    pub icons: Vec<TextStatusIconItem>,
    /// Returned historical status records (for `textstatusgetselfhistories`).
    pub histories: Vec<TextStatusRecord>,
    /// Newly published status ID (for `modtextstatus`).
    pub published_status_id: Option<String>,
}

/// Decoded TextStatus extracted from contact metadata fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct DecodedTextStatus {
    /// Status identifier string.
    pub status_id: String,
    /// Icon identifier string.
    pub icon_id: String,
    /// Optional topic title.
    pub topic_title: Option<String>,
    /// Status description text.
    pub description: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Expiration timestamp in Unix seconds.
    pub expire_time: u32,
}

/// One user who liked the current account's status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusLikedUser {
    /// Display nickname.
    pub nickname: String,
    /// Optional avatar URL.
    pub head_img_url: Option<String>,
    /// Hashed username identifier.
    pub hash_username: String,
    /// Like timestamp in Unix seconds.
    pub create_time: u32,
}

/// Social counters and like list returned by status social CGIs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusSocialReply {
    /// Number of likes.
    pub liked_count: u32,
    /// Number of active peers sharing the same status.
    pub live_member_count: u32,
    /// Reference counter.
    pub referenced_count: u32,
    /// Users who liked the status.
    pub likeds: Vec<TextStatusLikedUser>,
    /// Resulting like state when toggling a like.
    pub liked: Option<bool>,
}

/// Parameters for publishing or clearing a TextStatus via `modtextstatus` (CGI 5293).
#[derive(Debug, Clone, Default)]
pub struct ModTextStatusInput<'a> {
    /// Icon ID (defaults to `"1010"` when empty).
    pub icon_id: &'a str,
    /// Optional topic label.
    pub icon_label: Option<&'a str>,
    /// Status description (at most 140 chars).
    pub description: &'a str,
    /// When `true`, clears the current status.
    pub clear: bool,
    /// Optional existing status ID being replaced.
    pub existing_id: Option<&'a str>,
    /// Optional background template ID.
    pub background_id: Option<&'a str>,
    /// Optional POI location name.
    pub poi_name: Option<&'a str>,
    /// Optional longitude coordinate.
    pub longitude: Option<f64>,
    /// Optional latitude coordinate.
    pub latitude: Option<f64>,
    /// Unix timestamp in seconds used for create/expire/client message ID.
    pub now_unix: u32,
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

fn opt_i32(fields: &[p::Field], num: u32) -> Result<Option<i32>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v as i32)),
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

fn double(num: u32, value: f64) -> Vec<u8> {
    let mut out = p::varint((u64::from(num) << 3) | 1);
    out.extend_from_slice(&value.to_bits().to_le_bytes());
    out
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::TextStatus, p::base_code(fields)?)
}

fn pick_status_i18n(entries: &[&[u8]]) -> Option<String> {
    let mut fallback = None;
    for raw in entries {
        if let Ok(f) = p::decode(raw) {
            let locale = opt_str(&f, 1).ok().flatten().unwrap_or_default();
            if let Some(text) = opt_str(&f, 2).ok().flatten() {
                if locale.eq_ignore_ascii_case("zh_CN") || locale.eq_ignore_ascii_case("zh") {
                    return Some(text);
                }
                if fallback.is_none() {
                    fallback = Some(text);
                }
            }
        }
    }
    fallback
}

fn decode_ext_inner(raw_ext: &str) -> (String, Option<String>, String, u32, u32) {
    let trimmed = raw_ext.trim();
    if let Ok(decoded_bytes) = STANDARD.decode(trimmed) {
        if let Ok(ef) = p::decode(&decoded_bytes) {
            let desc = opt_str(&ef, 10)
                .ok()
                .flatten()
                .or_else(|| opt_str(&ef, 31).ok().flatten())
                .unwrap_or_default();
            let topic_fields = p::optional_data(&ef, 4)
                .ok()
                .flatten()
                .and_then(|tb| p::decode(tb).ok());
            let icon_id = topic_fields
                .as_ref()
                .and_then(|tf| {
                    opt_str(tf, 10)
                        .ok()
                        .flatten()
                        .or_else(|| {
                            repeated_bytes(tf, 27).into_iter().find_map(|cb| {
                                p::decode(cb)
                                    .ok()
                                    .and_then(|cp| opt_str(&cp, 1).ok().flatten())
                            })
                        })
                        .or_else(|| opt_str(tf, 1).ok().flatten())
                })
                .unwrap_or_default();
            let topic_title = topic_fields.as_ref().and_then(|tf| {
                opt_str(tf, 17)
                    .ok()
                    .flatten()
                    .or_else(|| opt_str(tf, 4).ok().flatten())
            });
            let ct = opt_u32(&ef, 11).ok().flatten().unwrap_or(0);
            let exp = opt_u32(&ef, 12).ok().flatten().unwrap_or(0);
            return (icon_id, topic_title, desc, ct, exp);
        }
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return (
            v.get("iconId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_owned(),
            v.get("topicTitle")
                .and_then(|x| x.as_str())
                .map(str::to_owned),
            v.get("description")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_owned(),
            0,
            0,
        );
    }
    if trimmed.len() > 64 && !trimmed.contains(' ') && trimmed.is_ascii() {
        return (String::new(), None, String::new(), 0, 0);
    }
    (String::new(), None, trimmed.to_owned(), 0, 0)
}

/// Decode a TextStatus from contact fields (`textStatusId`, `textStatus`, `textStatusExtInfo`).
pub fn decode_status_ext_info_full(
    status_id: Option<&str>,
    text_status: Option<&str>,
    ext_info: Option<&str>,
) -> Option<DecodedTextStatus> {
    let sid = status_id.map(str::trim).unwrap_or("").to_owned();
    let (mut icon_id, mut topic_title, mut description, mut create_time, mut expire_time) =
        (String::new(), None, String::new(), 0, 0);
    if let Some(raw) = ext_info.map(str::trim).filter(|s| !s.is_empty()) {
        (icon_id, topic_title, description, create_time, expire_time) = decode_ext_inner(raw);
    }
    if description.is_empty() {
        if let Some(t) = text_status
            .map(str::trim)
            .filter(|s| !(s.is_empty() || (s.len() > 64 && !s.contains(' ') && s.is_ascii())))
        {
            description = t.to_owned();
        }
    }
    if expire_time == 0 && create_time > 0 {
        expire_time = create_time.saturating_add(86_400);
    }
    if sid.is_empty() && icon_id.is_empty() && topic_title.is_none() && description.is_empty() {
        return None;
    }
    Some(DecodedTextStatus {
        status_id: sid,
        icon_id,
        topic_title,
        description,
        create_time,
        expire_time,
    })
}

/// Encode `ModTextStatusRequest` (CGI 5293).
pub fn encode_mod_text_status_request(
    account: &AccountState,
    input: &ModTextStatusInput<'_>,
) -> Result<Vec<u8>> {
    let desc = input.description.trim();
    ensure!(
        desc.chars().count() <= 140,
        "TextStatus description exceeds 140 characters"
    );
    let ext_info = if input.clear {
        String::new()
    } else {
        let icon = if input.icon_id.trim().is_empty() {
            "1010"
        } else {
            input.icon_id.trim()
        };
        let title = input
            .icon_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(desc);
        let mut topic_fields = vec![
            p::bytes(1, icon.as_bytes()),
            p::bytes(10, icon.as_bytes()),
            p::bytes(13, icon.as_bytes()),
        ];
        if !title.is_empty() {
            topic_fields.push(p::bytes(17, title.as_bytes()));
        }
        topic_fields.push(p::bytes(28, b"zh_CN"));
        let topic_info = p::message(&topic_fields)?;
        let client_msg_id = format!("aw_{}", input.now_unix);
        let bg_id = input
            .background_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .unwrap_or("text_state_default_image_2");
        let mut ext_fields = vec![
            double(1, input.longitude.unwrap_or(0.0)),
            double(2, input.latitude.unwrap_or(0.0)),
            p::uint(3, 0),
            p::bytes(4, &topic_info),
            p::uint(9, 0),
            p::bytes(10, desc.as_bytes()),
            p::uint(11, u64::from(input.now_unix)),
            p::uint(12, u64::from(input.now_unix.saturating_add(86_400))),
            p::uint(15, 0),
            p::bytes(18, bg_id.as_bytes()),
            p::uint(26, 0),
            p::bytes(31, desc.as_bytes()),
            p::bytes(33, client_msg_id.as_bytes()),
            p::uint(37, 0),
        ];
        if let Some(poi) = input
            .poi_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= 80)
        {
            ext_fields.push(p::bytes(34, poi.as_bytes()));
        }
        STANDARD.encode(p::message(&ext_fields)?)
    };
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut fields = vec![p::bytes(1, &base), p::bytes(2, ext_info.as_bytes())];
    if let Some(id) = input.existing_id.filter(|s| !s.is_empty()) {
        fields.push(p::bytes(4, id.as_bytes()));
    }
    fields.push(p::uint(5, 0));
    p::message(&fields)
}

/// Decode `ModTextStatusResponse` (CGI 5293).
pub fn decode_mod_text_status_response(raw: &[u8]) -> Result<TextStatusReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(TextStatusReply {
        published_status_id: opt_str(&f, 2)?,
        ..Default::default()
    })
}

/// Encode `TextStatusGetIconConfigRequest` (CGI 4255).
pub fn encode_text_status_icon_config_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(5, 1)])
}

/// Decode `TextStatusGetIconConfigResponse` (CGI 4255).
pub fn decode_text_status_icon_config_response(raw: &[u8]) -> Result<TextStatusReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut group_names = HashMap::new();
    let mut icons = Vec::new();
    for cfg_bytes in repeated_bytes(&f, 5)
        .into_iter()
        .chain(p::optional_data(&f, 2)?.into_iter())
    {
        let Ok(cf) = p::decode(cfg_bytes) else {
            continue;
        };
        for gb in repeated_bytes(&cf, 3) {
            if let Ok(gf) = p::decode(gb) {
                if let (Some(gid), Some(gname)) = (
                    opt_str(&gf, 1).ok().flatten(),
                    pick_status_i18n(&repeated_bytes(&gf, 2)),
                ) {
                    group_names.insert(gid, gname);
                }
            }
        }
        for icon_bytes in repeated_bytes(&cf, 4) {
            if let Ok(ic) = p::decode(icon_bytes) {
                let id = opt_str(&ic, 1)?.unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                let mut label = None;
                let mut gid = None;
                for act_bytes in repeated_bytes(&ic, 3) {
                    if let Ok(af) = p::decode(act_bytes) {
                        if label.is_none() {
                            label = pick_status_i18n(&repeated_bytes(&af, 3));
                        }
                        if gid.is_none() {
                            gid = opt_str(&af, 7).ok().flatten();
                        }
                    }
                }
                let group_name = gid
                    .as_deref()
                    .and_then(|g| group_names.get(g).cloned())
                    .unwrap_or_default();
                icons.push(TextStatusIconItem {
                    label: label.unwrap_or_else(|| id.clone()),
                    icon_id: id,
                    group_name,
                });
            }
        }
    }
    Ok(TextStatusReply {
        icons,
        ..Default::default()
    })
}

/// Encode `TextStatusGetSelfHistoriesRequest` (CGI 4245).
pub fn encode_text_status_histories_request(account: &AccountState, limit: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(3, 0),
        p::uint(5, u64::from(limit.clamp(1, 100))),
    ])
}

/// Decode `TextStatusGetSelfHistoriesResponse` (CGI 4245).
pub fn decode_text_status_histories_response(raw: &[u8]) -> Result<TextStatusReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut histories = Vec::new();
    for hb in repeated_bytes(&f, 2) {
        if let Ok(hf) = p::decode(hb) {
            let status_id = opt_str(&hf, 1)?.unwrap_or_default();
            let topic_id = opt_str(&hf, 2)?.unwrap_or_default();
            let ext_raw = opt_str(&hf, 3)?.unwrap_or_default();
            let (mut icon_id, topic_title, description, ext_ct, _) = decode_ext_inner(&ext_raw);
            if icon_id.is_empty() && !topic_id.is_empty() {
                icon_id = topic_id;
            }
            let liked_count = opt_i32(&hf, 4)?.unwrap_or(0).max(0) as u32;
            let create_time = opt_u32(&hf, 5)?.unwrap_or(ext_ct);
            if !status_id.is_empty() || !description.is_empty() || !icon_id.is_empty() {
                histories.push(TextStatusRecord {
                    status_id,
                    icon_id,
                    topic_title,
                    description,
                    create_time,
                    liked_count,
                });
            }
        }
    }
    Ok(TextStatusReply {
        histories,
        ..Default::default()
    })
}

/// Encode `TextStatusDeleteSelfHistoryRequest` (CGI 5967).
pub fn encode_text_status_delete_request(
    account: &AccountState,
    status_id: &str,
) -> Result<Vec<u8>> {
    let tid = status_id.trim();
    ensure!(!tid.is_empty(), "Status ID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, tid.as_bytes()),
        p::uint(3, 1),
    ])
}

/// Decode `TextStatusDeleteSelfHistoryResponse` (CGI 5967).
pub fn decode_text_status_delete_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)
}

/// Encode `TextStatusLikeRequest` (CGI 4099).
pub fn encode_text_status_like_request(
    account: &AccountState,
    status_id: &str,
    topic_id: Option<&str>,
    username: Option<&str>,
    cancel: bool,
) -> Result<Vec<u8>> {
    let sid = status_id.trim();
    ensure!(!sid.is_empty(), "Status ID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(3, sid.as_bytes()),
        p::uint(5, u64::from(cancel)),
        p::uint(6, 1),
    ];
    if let Some(tid) = topic_id.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(p::bytes(2, tid.as_bytes()));
    }
    if let Some(u) = username.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(p::bytes(4, u.as_bytes()));
    }
    p::message(&parts)
}

/// Decode `TextStatusLikeResponse` (CGI 4099).
pub fn decode_text_status_like_response(raw: &[u8], cancel: bool) -> Result<TextStatusSocialReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(TextStatusSocialReply {
        liked: Some(!cancel),
        ..Default::default()
    })
}

/// Encode `TextStatusGetSelfLikedsRequest` (CGI 6621).
pub fn encode_text_status_self_likeds_request(
    account: &AccountState,
    status_id: Option<&str>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base)];
    if let Some(sid) = status_id.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(p::bytes(2, sid.as_bytes()));
    }
    p::message(&parts)
}

/// Decode `TextStatusGetSelfLikedsResponse` (CGI 6621).
pub fn decode_text_status_self_likeds_response(raw: &[u8]) -> Result<TextStatusSocialReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut likeds = Vec::new();
    for lb in repeated_bytes(&f, 2) {
        if let Ok(lf) = p::decode(lb) {
            likeds.push(TextStatusLikedUser {
                nickname: opt_str(&lf, 1)?.unwrap_or_default(),
                head_img_url: opt_str(&lf, 2)?,
                hash_username: opt_str(&lf, 3)?.unwrap_or_default(),
                create_time: opt_u32(&lf, 5)?.unwrap_or(0),
            });
        }
    }
    Ok(TextStatusSocialReply {
        liked_count: likeds.len() as u32,
        likeds,
        ..Default::default()
    })
}

/// Encode `TextStatusGetSelfInfoRequest` (CGI 5215).
pub fn encode_text_status_self_info_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base)])
}

/// Decode `TextStatusGetSelfInfoResponse` (CGI 5215).
pub fn decode_text_status_self_info_response(raw: &[u8]) -> Result<TextStatusSocialReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(TextStatusSocialReply {
        liked_count: opt_u32(&f, 2)?.unwrap_or(0),
        live_member_count: opt_u32(&f, 3)?.unwrap_or(0),
        referenced_count: opt_u32(&f, 4)?.unwrap_or(0),
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "text_status_tests.rs"]
mod tests;
