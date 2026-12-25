//! Codecs for own 24-hour TextStatus (`modtextstatus`, icon catalog, self
//! history readback, and ending an active status).

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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

/// Maximum status text length in WeChat half-width units (ASCII = 1, non-ASCII = 2).
pub const MAX_TEXT_STATUS_UNITS: usize = 2000;
/// Maximum number of contacts or labels in an allow-list or block-list.
pub const MAX_TEXT_STATUS_AUDIENCE: usize = 1000;
/// Fixed duration of a WeChat 24-hour status in seconds.
pub const TEXT_STATUS_DURATION_SECS: u32 = 86_400;
/// Default status background identifier used when publishing a plain text status.
pub const DEFAULT_BACKGROUND_ID: &str = "text_state_default_image_2";
/// Delete scene value (`1`) that ends the currently active status immediately.
pub const DELETE_SCENE_END_ACTIVE: u32 = 1;

const VISIBILITY_ONLY_ME: u64 = 1;
const VISIBILITY_EVERYONE: u64 = 2;
const VISIBILITY_VISIBLE_TO: u64 = 3;
const VISIBILITY_HIDDEN_FROM: u64 = 4;

/// Who may see a 24-hour status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TextStatusVisibility {
    /// Visible to all contacts (subject to per-contact privacy settings).
    Everyone,
    /// Visible only to this account.
    OnlyMe,
    /// Visible only to these contacts and contact labels.
    #[serde(rename_all = "camelCase")]
    VisibleTo {
        /// Allowed contact WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Allowed contact label IDs.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
    /// Visible to all contacts except these contacts and contact labels.
    #[serde(rename_all = "camelCase")]
    HiddenFrom {
        /// Excluded contact WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Excluded contact label IDs.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
}

/// One status icon entry from `textstatusgeticonconfig` (CGI 4255).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusIcon {
    /// Icon identifier string (for example `"1011"`).
    pub id: String,
    /// Display label for the icon (for example `"Coffee"`).
    pub label: String,
    /// Identifier of the category group this icon belongs to.
    pub group_id: String,
    /// Display name of the category group (for example `"Activities"`).
    pub group_name: String,
}

/// One category of status icons from `textstatusgeticonconfig` (CGI 4255).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusIconGroup {
    /// Category group identifier.
    pub id: String,
    /// Display name of the category group.
    pub name: String,
    /// Active icons in display order.
    pub icons: Vec<TextStatusIcon>,
}

/// Catalog of active status icons grouped by category.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusIconCatalog {
    /// Non-empty icon groups in display order.
    pub groups: Vec<TextStatusIconGroup>,
}

/// One decoded own-status entry from `modtextstatus` (CGI 5293) or
/// `textstatusgetselfhistories` (CGI 4245).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextStatusEntry {
    /// Server-assigned status ID.
    pub status_id: String,
    /// Icon identifier string.
    pub icon_id: String,
    /// Topic or icon display label.
    pub icon_label: String,
    /// Status text (empty for an icon-only status).
    pub text: String,
    /// Stored audience visibility.
    pub visibility: TextStatusVisibility,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Expiration timestamp in Unix seconds.
    pub expire_time: u32,
    /// Background template identifier.
    pub background_id: String,
}

/// Parameters for publishing an own 24-hour TextStatus via `modtextstatus` (CGI 5293).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishTextStatusInput {
    /// Icon identifier string (required, non-empty).
    pub icon_id: String,
    /// Display label for the icon (for example `"Coffee"`).
    pub icon_label: String,
    /// Optional status text (normalized and checked against [`MAX_TEXT_STATUS_UNITS`]).
    pub text: String,
    /// Required visibility controlling who may see the status.
    pub visibility: TextStatusVisibility,
    /// Optional existing status ID when replacing an active status.
    pub existing_id: Option<String>,
    /// Optional background template identifier; defaults to [`DEFAULT_BACKGROUND_ID`].
    pub background_id: Option<String>,
    /// Client timestamp in Unix seconds for create/expire times and client message ID.
    pub now_unix: u32,
    /// Optional deterministic client message ID (defaults to `aw_<now_unix>`).
    pub client_msg_id: Option<String>,
}

/// Count half-width units matching WeChat's `MODE_CHINESE_AS_2` text limit:
/// ASCII characters count as 1 unit and non-ASCII Unicode scalars count as 2.
pub fn text_status_units(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

/// Normalize and validate status text according to Android's status composer:
/// reject control characters other than tab and newline, collapse repeated blank
/// lines to a single blank line, trim leading and trailing newlines, and enforce
/// [`MAX_TEXT_STATUS_UNITS`]. Blank text normalizes to an empty string.
pub fn normalize_text_status_text(raw: &str) -> Result<String> {
    ensure!(
        !raw.chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')),
        "TextStatus text contains disallowed control characters"
    );
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut collapsed = String::with_capacity(normalized.len());
    let mut blank_run = false;
    for (idx, line) in normalized.split('\n').enumerate() {
        if line.trim().is_empty() {
            if !blank_run && idx > 0 {
                collapsed.push('\n');
                blank_run = true;
            }
        } else {
            if idx > 0 {
                collapsed.push('\n');
            }
            collapsed.push_str(line);
            blank_run = false;
        }
    }
    let trimmed = collapsed.trim_matches('\n').to_owned();
    ensure!(
        text_status_units(&trimmed) <= MAX_TEXT_STATUS_UNITS,
        "TextStatus text exceeds {} units",
        MAX_TEXT_STATUS_UNITS
    );
    Ok(trimmed)
}

fn validate_visibility(visibility: &TextStatusVisibility) -> Result<()> {
    match visibility {
        TextStatusVisibility::Everyone | TextStatusVisibility::OnlyMe => Ok(()),
        TextStatusVisibility::VisibleTo { users, label_ids }
        | TextStatusVisibility::HiddenFrom { users, label_ids } => {
            ensure!(
                !users.is_empty() || !label_ids.is_empty(),
                "TextStatus list visibility requires at least one contact or label"
            );
            ensure!(
                users.len() <= MAX_TEXT_STATUS_AUDIENCE
                    && label_ids.len() <= MAX_TEXT_STATUS_AUDIENCE,
                "TextStatus audience list exceeds limit"
            );
            let mut seen_users = BTreeSet::new();
            for user in users {
                crate::ordinary_identity(user)?;
                ensure!(
                    seen_users.insert(user.as_str()),
                    "TextStatus audience contains duplicate contact"
                );
            }
            let mut seen_labels = BTreeSet::new();
            for &label_id in label_ids {
                ensure!(label_id != 0, "TextStatus label ID must be non-zero");
                ensure!(
                    seen_labels.insert(label_id),
                    "TextStatus audience contains duplicate label ID"
                );
            }
            Ok(())
        }
    }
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

fn repeated_u32(fields: &[p::Field], num: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for f in fields.iter().filter(|f| f.number == num) {
        match &f.value {
            p::Value::Varint(v) => {
                if out.len() < MAX_TEXT_STATUS_AUDIENCE {
                    out.push(*v as u32);
                }
            }
            p::Value::Bytes(raw) => {
                let mut offset = 0;
                while offset < raw.len() && out.len() < MAX_TEXT_STATUS_AUDIENCE {
                    match p::read_varint(raw, &mut offset) {
                        Ok(v) => out.push(v as u32),
                        Err(_) => break,
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn repeated_str(fields: &[p::Field], num: u32) -> Vec<String> {
    repeated_bytes(fields, num)
        .into_iter()
        .filter(|raw| !raw.is_empty())
        .map(|raw| String::from_utf8_lossy(raw).into_owned())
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

fn pick_i18n_label(entries: &[&[u8]]) -> Option<String> {
    let mut zh_cn = None;
    let mut first = None;
    for raw in entries {
        let Ok(f) = p::decode(raw) else { continue };
        let locale = opt_str(&f, 1).ok().flatten().unwrap_or_default();
        let Some(text) = opt_str(&f, 2).ok().flatten() else {
            continue;
        };
        if locale.eq_ignore_ascii_case("en") {
            return Some(text);
        }
        if zh_cn.is_none()
            && (locale.eq_ignore_ascii_case("zh_CN") || locale.eq_ignore_ascii_case("zh"))
        {
            zh_cn = Some(text.clone());
        }
        if first.is_none() {
            first = Some(text);
        }
    }
    zh_cn.or(first)
}

fn decode_private_info(raw_b64: Option<&str>) -> (Vec<String>, Vec<u32>) {
    let Some(trimmed) = raw_b64.map(str::trim).filter(|s| !s.is_empty()) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(bytes) = STANDARD.decode(trimmed) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(fields) = p::decode(&bytes) else {
        return (Vec::new(), Vec::new());
    };
    (repeated_str(&fields, 3), repeated_u32(&fields, 4))
}

fn decode_status_entry(
    status_id: String,
    topic_fallback: Option<String>,
    ext_b64: Option<&str>,
    private_b64: Option<&str>,
    fallback_create_time: Option<u32>,
) -> Option<TextStatusEntry> {
    let raw_ext = ext_b64.map(str::trim).filter(|s| !s.is_empty())?;
    let decoded = STANDARD.decode(raw_ext).ok()?;
    let ef = p::decode(&decoded).ok()?;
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
                .or_else(|| opt_str(tf, 13).ok().flatten())
                .or_else(|| opt_str(tf, 1).ok().flatten())
        })
        .or(topic_fallback)
        .unwrap_or_default();
    let icon_label = topic_fields
        .as_ref()
        .and_then(|tf| opt_str(tf, 17).ok().flatten())
        .unwrap_or_else(|| icon_id.clone());
    // Prefer f31 (`text`) whenever present on the wire (even when empty for an
    // icon-only status); fall back to f10 (`description`) only when f31 is absent.
    let text = match p::optional_data(&ef, 31).ok().flatten() {
        Some(raw) => String::from_utf8_lossy(raw).into_owned(),
        None => opt_str(&ef, 10).ok().flatten().unwrap_or_default(),
    };
    let create_time = opt_u32(&ef, 23)
        .ok()
        .flatten()
        .or_else(|| opt_u32(&ef, 11).ok().flatten())
        .or(fallback_create_time)
        .unwrap_or(0);
    let mut expire_time = opt_u32(&ef, 12).ok().flatten().unwrap_or(0);
    if expire_time == 0 && create_time > 0 {
        expire_time = create_time.saturating_add(TEXT_STATUS_DURATION_SECS);
    }
    let background_id = opt_str(&ef, 18)
        .ok()
        .flatten()
        .unwrap_or_else(|| DEFAULT_BACKGROUND_ID.to_owned());
    let visibility = match opt_u32(&ef, 9).ok().flatten().unwrap_or(2) as u64 {
        VISIBILITY_ONLY_ME => TextStatusVisibility::OnlyMe,
        VISIBILITY_VISIBLE_TO => {
            let (users, label_ids) = decode_private_info(private_b64);
            TextStatusVisibility::VisibleTo { users, label_ids }
        }
        VISIBILITY_HIDDEN_FROM => TextStatusVisibility::HiddenFrom {
            users: repeated_str(&ef, 35),
            label_ids: repeated_u32(&ef, 34),
        },
        _ => TextStatusVisibility::Everyone,
    };
    Some(TextStatusEntry {
        status_id,
        icon_id,
        icon_label,
        text,
        visibility,
        create_time,
        expire_time,
        background_id,
    })
}

/// Encode `ModTextStatusRequest` (CGI 5293) to publish or update the account's
/// own 24-hour status.
pub fn encode_mod_text_status_request(
    account: &AccountState,
    input: &PublishTextStatusInput,
) -> Result<Vec<u8>> {
    let icon_id = input.icon_id.trim();
    ensure!(
        !icon_id.is_empty() && icon_id.len() <= 64 && !icon_id.chars().any(char::is_control),
        "TextStatus icon ID is invalid"
    );
    let icon_label = input.icon_label.trim();
    ensure!(
        icon_label.len() <= 128 && !icon_label.chars().any(char::is_control),
        "TextStatus icon label is invalid"
    );
    let text = normalize_text_status_text(&input.text)?;
    validate_visibility(&input.visibility)?;

    let mut topic_fields = vec![
        p::bytes(10, icon_id.as_bytes()),
        p::bytes(13, icon_id.as_bytes()),
    ];
    if !icon_label.is_empty() {
        topic_fields.push(p::bytes(17, icon_label.as_bytes()));
    }
    topic_fields.push(p::bytes(28, b"en"));
    let topic_info = p::message(&topic_fields)?;

    let bg_id = input
        .background_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .unwrap_or(DEFAULT_BACKGROUND_ID);
    let default_client_id = format!("aw_{}", input.now_unix);
    let client_msg_id = input
        .client_msg_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .unwrap_or(&default_client_id);

    let vis_code = match &input.visibility {
        TextStatusVisibility::OnlyMe => VISIBILITY_ONLY_ME,
        TextStatusVisibility::Everyone => VISIBILITY_EVERYONE,
        TextStatusVisibility::VisibleTo { .. } => VISIBILITY_VISIBLE_TO,
        TextStatusVisibility::HiddenFrom { .. } => VISIBILITY_HIDDEN_FROM,
    };

    let mut ext_fields = vec![
        double(1, 0.0),
        double(2, 0.0),
        p::uint(3, 0),
        p::bytes(4, &topic_info),
        p::uint(9, vis_code),
        p::uint(11, u64::from(input.now_unix)),
        p::uint(
            12,
            u64::from(input.now_unix.saturating_add(TEXT_STATUS_DURATION_SECS)),
        ),
        p::uint(15, 0),
        p::bytes(18, bg_id.as_bytes()),
        p::uint(26, 0),
        p::bytes(31, text.as_bytes()),
        p::bytes(33, client_msg_id.as_bytes()),
    ];
    if let TextStatusVisibility::HiddenFrom { users, label_ids } = &input.visibility {
        for &label_id in label_ids {
            ext_fields.push(p::uint(34, u64::from(label_id)));
        }
        for user in users {
            ext_fields.push(p::bytes(35, user.as_bytes()));
        }
    }
    ext_fields.push(p::uint(37, 0));
    let ext_b64 = STANDARD.encode(p::message(&ext_fields)?);

    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut fields = vec![p::bytes(1, &base), p::bytes(2, ext_b64.as_bytes())];
    if let TextStatusVisibility::HiddenFrom { users, .. } = &input.visibility {
        for user in users {
            fields.push(p::bytes(3, user.as_bytes()));
        }
    }
    if let Some(id) = input
        .existing_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.push(p::bytes(4, id.as_bytes()));
    }
    fields.push(p::uint(5, 0));
    if let TextStatusVisibility::VisibleTo { users, label_ids } = &input.visibility {
        let mut priv_fields = Vec::with_capacity(users.len() + label_ids.len());
        for user in users {
            priv_fields.push(p::bytes(3, user.as_bytes()));
        }
        for &label_id in label_ids {
            priv_fields.push(p::uint(4, u64::from(label_id)));
        }
        let priv_b64 = STANDARD.encode(p::message(&priv_fields)?);
        fields.push(p::bytes(6, priv_b64.as_bytes()));
    }
    p::message(&fields)
}

/// Decode `ModTextStatusResponse` (CGI 5293).
pub fn decode_mod_text_status_response(raw: &[u8]) -> Result<TextStatusEntry> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let status_id = opt_str(&f, 2)?.unwrap_or_default();
    ensure!(
        !status_id.is_empty(),
        "TextStatus publish reply omitted status ID"
    );
    let ext_b64 = opt_str(&f, 5)?;
    let priv_b64 = opt_str(&f, 6)?;
    decode_status_entry(
        status_id,
        None,
        ext_b64.as_deref(),
        priv_b64.as_deref(),
        None,
    )
    .ok_or_else(|| anyhow::anyhow!("TextStatus publish reply omitted status metadata"))
}

/// Encode `TextStatusGetIconConfigRequest` (CGI 4255).
pub fn encode_text_status_icon_config_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(5, 1)])
}

/// Decode `TextStatusGetIconConfigResponse` (CGI 4255). When `active_at` is
/// `Some(now_unix)`, filters out expired or future icon windows and ungrouped
/// entries to match the active Android icon picker.
pub fn decode_text_status_icon_config_response(
    raw: &[u8],
    active_at: Option<u32>,
) -> Result<TextStatusIconCatalog> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut group_names: HashMap<String, String> = HashMap::new();
    let mut grouped: BTreeMap<(u32, String), Vec<(u32, TextStatusIcon)>> = BTreeMap::new();
    let mut seen_icons: BTreeSet<String> = BTreeSet::new();

    for cfg_bytes in repeated_bytes(&f, 5)
        .into_iter()
        .chain(p::optional_data(&f, 2)?.into_iter())
    {
        let Ok(cf) = p::decode(cfg_bytes) else {
            continue;
        };
        for gb in repeated_bytes(&cf, 3) {
            let Ok(gf) = p::decode(gb) else { continue };
            if let (Some(gid), Some(gname)) = (
                opt_str(&gf, 1).ok().flatten(),
                pick_i18n_label(&repeated_bytes(&gf, 2)),
            ) {
                group_names.entry(gid).or_insert(gname);
            }
        }
        for icon_bytes in repeated_bytes(&cf, 4) {
            let Ok(ic) = p::decode(icon_bytes) else {
                continue;
            };
            let Some(id) = opt_str(&ic, 1).ok().flatten() else {
                continue;
            };
            if seen_icons.contains(&id) {
                continue;
            }
            if let Some((gid, order, label)) = pick_active_icon_action(&ic, active_at) {
                seen_icons.insert(id.clone());
                let sort_key = (gid.parse::<u32>().unwrap_or(u32::MAX), gid.clone());
                grouped.entry(sort_key).or_default().push((
                    order,
                    TextStatusIcon {
                        id,
                        label,
                        group_id: gid,
                        group_name: String::new(),
                    },
                ));
            }
        }
    }

    let mut groups = Vec::with_capacity(grouped.len());
    for ((_, gid), mut items) in grouped {
        items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        let name = group_names
            .get(&gid)
            .cloned()
            .unwrap_or_else(|| gid.clone());
        let icons = items
            .into_iter()
            .map(|(_, mut icon)| {
                icon.group_name = name.clone();
                icon
            })
            .collect();
        groups.push(TextStatusIconGroup {
            id: gid,
            name,
            icons,
        });
    }
    Ok(TextStatusIconCatalog { groups })
}

fn pick_active_icon_action(
    ic: &[p::Field],
    active_at: Option<u32>,
) -> Option<(String, u32, String)> {
    for act_bytes in repeated_bytes(ic, 3) {
        let Ok(af) = p::decode(act_bytes) else {
            continue;
        };
        let begin = opt_u32(&af, 5).ok().flatten().unwrap_or(0);
        let end = opt_u32(&af, 6).ok().flatten().unwrap_or(0);
        let gid = opt_str(&af, 7).ok().flatten().unwrap_or_default();
        if let Some(now) = active_at {
            if gid.is_empty() {
                continue;
            }
            if (begin > 0 && now < begin) || (end > 0 && now >= end) {
                continue;
            }
        }
        let order = opt_u32(&af, 8).ok().flatten().unwrap_or(u32::MAX);
        let label = pick_i18n_label(&repeated_bytes(&af, 3))?;
        return Some((gid, order, label));
    }
    None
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
pub fn decode_text_status_histories_response(raw: &[u8]) -> Result<Vec<TextStatusEntry>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut entries = Vec::new();
    for hb in repeated_bytes(&f, 2) {
        let Ok(hf) = p::decode(hb) else { continue };
        let status_id = opt_str(&hf, 1)?.unwrap_or_default();
        let topic_id = opt_str(&hf, 2)?;
        let ext_raw = opt_str(&hf, 3)?;
        let priv_raw = opt_str(&hf, 9)?;
        let create_time = opt_u32(&hf, 5)?;
        if let Some(entry) = decode_status_entry(
            status_id,
            topic_id,
            ext_raw.as_deref(),
            priv_raw.as_deref(),
            create_time,
        ) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Encode `TextStatusDeleteSelfHistoryRequest` (CGI 5967, `scene = 1`) to end
/// the currently active status.
pub fn encode_clear_text_status_request(
    account: &AccountState,
    status_id: &str,
) -> Result<Vec<u8>> {
    let tid = status_id.trim();
    ensure!(!tid.is_empty(), "Status ID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, tid.as_bytes()),
        p::uint(3, u64::from(DELETE_SCENE_END_ACTIVE)),
    ])
}

/// Decode `TextStatusDeleteSelfHistoryResponse` (CGI 5967).
pub fn decode_clear_text_status_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "TextStatus reply too large");
    let f = p::decode(raw)?;
    check_base(&f)
}

#[cfg(test)]
#[path = "text_status_tests.rs"]
mod tests;
