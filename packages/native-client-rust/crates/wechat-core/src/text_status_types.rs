//! Wire-facing types and validation rules for the logged-in account's 24-hour
//! personal text status (`GET/PUT/DELETE /v1/accounts/{a}/profile/status` and
//! `GET /v1/accounts/{a}/profile/status/icons`).
//!
//! Validation rules match Android WeChat 8.0.80: blank text is allowed
//! (icon-only status), repeated blank lines collapse to a single blank line,
//! text length is bounded to 2000 half-width units (`MODE_CHINESE_AS_2`),
//! visibility is explicit on every publish, and statuses expire after 24 hours.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use ts_rs::TS;
use wechat_error::codes;
use wechat_protocol::text_status::{
    self as proto, MAX_TEXT_STATUS_AUDIENCE, MAX_TEXT_STATUS_UNITS,
};

/// Icon ID reserved by WeChat for a user-defined custom status label ("Other").
pub const CUSTOM_TEXT_STATUS_ICON_ID: &str = "userdefine";
/// Maximum half-width units accepted for a custom `userdefine` icon label.
pub const MAX_CUSTOM_ICON_LABEL_UNITS: usize = 32;

/// Who can see a personal 24-hour text status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum TextStatusVisibility {
    /// Visible to all contacts allowed by your contact privacy settings.
    Everyone,
    /// Visible only to this account.
    OnlyMe,
    /// Visible only to these contacts and contacts carrying these labels.
    #[serde(rename_all = "camelCase")]
    VisibleTo {
        /// WeChat IDs allowed to see this status.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs allowed to see this status, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
    /// Visible to all contacts except these contacts and contacts carrying these labels.
    #[serde(rename_all = "camelCase")]
    HiddenFrom {
        /// WeChat IDs excluded from seeing this status.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs excluded from seeing this status, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
}

/// Request to publish or replace the logged-in account's 24-hour personal status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct SetOwnTextStatusInput {
    /// Active icon ID from `GET /profile/status/icons`, such as `1011` or `userdefine`.
    pub icon_id: String,
    /// Optional icon display label. Required when `iconId` is `userdefine`; when omitted
    /// for a standard catalog icon, the icon's official catalog label is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon_label: Option<String>,
    /// Status text, up to 2000 half-width units (ASCII counts as 1, non-ASCII as 2).
    /// May be omitted or empty for an icon-only status.
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub text: String,
    /// Who can see this status. Required on every publish so visibility is always explicit.
    pub visibility: TextStatusVisibility,
}

/// The logged-in account's currently active 24-hour personal text status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct OwnTextStatus {
    /// Server-assigned status ID.
    pub status_id: String,
    /// Icon ID from WeChat's icon catalog, such as `1011` or `userdefine`.
    pub icon_id: String,
    /// Display label for the icon, such as `Coffee` or a custom `userdefine` title.
    pub icon_label: String,
    /// Status text, or empty string for an icon-only status.
    pub text: String,
    /// Who can see this status, as stored by WeChat.
    pub visibility: TextStatusVisibility,
    /// When the status was created, as an RFC 3339 UTC timestamp.
    pub created_at: String,
    /// When the status expires (24 hours after creation), as an RFC 3339 UTC timestamp.
    pub expires_at: String,
}

/// Live read of the logged-in account's current personal text status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct OwnTextStatusView {
    /// ID of the account.
    pub account_id: String,
    /// Currently active status, or null when no status is active.
    pub status: Option<OwnTextStatus>,
}

/// Outcome of clearing the logged-in account's active personal text status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct OwnTextStatusClearResult {
    /// ID of the account.
    pub account_id: String,
    /// True when an active status was ended; false when no status was active.
    pub cleared: bool,
    /// Status ID that was ended, or null when no status was active.
    pub cleared_status_id: Option<String>,
}

/// One active status icon selectable when setting a personal text status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct TextStatusIcon {
    /// Icon ID to pass as `iconId` when setting a status.
    pub id: String,
    /// Localized display label returned by WeChat.
    pub label: String,
    /// Identifier of the category group this icon belongs to.
    pub group_id: String,
    /// Display name of the category group.
    pub group_name: String,
    /// True when this icon supports a caller-chosen custom label (`userdefine`).
    pub custom_label_allowed: bool,
}

/// One category of active personal text-status icons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct TextStatusIconGroup {
    /// Category group identifier.
    pub id: String,
    /// Localized display name of the category group.
    pub name: String,
    /// Active icons in display order.
    pub icons: Vec<TextStatusIcon>,
}

/// Live catalog of active personal text-status icons returned by WeChat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct TextStatusIconCatalog {
    /// ID of the account.
    pub account_id: String,
    /// Non-empty active icon groups in display order.
    pub groups: Vec<TextStatusIconGroup>,
}

/// Validated, normalized publish parameters ready for idempotency hashing and dispatch.
#[derive(Clone, Debug)]
pub(crate) struct NormalizedSetInput {
    pub(crate) icon_id: String,
    pub(crate) icon_label: Option<String>,
    pub(crate) text: String,
    pub(crate) visibility: TextStatusVisibility,
    pub(crate) request_hash: String,
}

impl From<&TextStatusVisibility> for proto::TextStatusVisibility {
    fn from(value: &TextStatusVisibility) -> Self {
        match value {
            TextStatusVisibility::Everyone => Self::Everyone,
            TextStatusVisibility::OnlyMe => Self::OnlyMe,
            TextStatusVisibility::VisibleTo { users, label_ids } => Self::VisibleTo {
                users: users.clone(),
                label_ids: label_ids.clone(),
            },
            TextStatusVisibility::HiddenFrom { users, label_ids } => Self::HiddenFrom {
                users: users.clone(),
                label_ids: label_ids.clone(),
            },
        }
    }
}

impl From<proto::TextStatusVisibility> for TextStatusVisibility {
    fn from(value: proto::TextStatusVisibility) -> Self {
        match value {
            proto::TextStatusVisibility::Everyone => Self::Everyone,
            proto::TextStatusVisibility::OnlyMe => Self::OnlyMe,
            proto::TextStatusVisibility::VisibleTo { users, label_ids } => {
                Self::VisibleTo { users, label_ids }
            }
            proto::TextStatusVisibility::HiddenFrom { users, label_ids } => {
                Self::HiddenFrom { users, label_ids }
            }
        }
    }
}

pub(crate) fn format_rfc3339(unix_secs: u32) -> String {
    chrono::DateTime::from_timestamp(i64::from(unix_secs), 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub(crate) fn entry_to_own_status(
    entry: proto::TextStatusEntry,
    fallback_label: Option<&str>,
) -> OwnTextStatus {
    let icon_label = if entry.icon_label.is_empty() || entry.icon_label == entry.icon_id {
        fallback_label
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(entry.icon_label)
    } else {
        entry.icon_label
    };
    OwnTextStatus {
        status_id: entry.status_id,
        icon_id: entry.icon_id,
        icon_label,
        text: entry.text,
        visibility: entry.visibility.into(),
        created_at: format_rfc3339(entry.create_time),
        expires_at: format_rfc3339(entry.expire_time),
    }
}

pub(crate) fn catalog_from_proto(
    account_id: &str,
    catalog: proto::TextStatusIconCatalog,
) -> TextStatusIconCatalog {
    let groups = catalog
        .groups
        .into_iter()
        .map(|g| TextStatusIconGroup {
            id: g.id,
            name: g.name,
            icons: g
                .icons
                .into_iter()
                .map(|ic| {
                    let custom_label_allowed = ic.id == CUSTOM_TEXT_STATUS_ICON_ID;
                    TextStatusIcon {
                        id: ic.id,
                        label: ic.label,
                        group_id: ic.group_id,
                        group_name: ic.group_name,
                        custom_label_allowed,
                    }
                })
                .collect(),
        })
        .collect();
    TextStatusIconCatalog {
        account_id: account_id.to_owned(),
        groups,
    }
}

pub(crate) fn validate_idempotency_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty()
            && key.len() <= 200
            && key.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
        codes::INVALID_IDEMPOTENCY_KEY
    );
    Ok(())
}

/// Validate and normalize a publish request before acquiring locks or hitting the network.
pub(crate) fn validate_set_input(input: &SetOwnTextStatusInput) -> Result<NormalizedSetInput> {
    let icon_id = input.icon_id.trim();
    ensure!(
        !icon_id.is_empty()
            && icon_id.len() <= 64
            && !icon_id
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace()),
        codes::INVALID_TEXT_STATUS
    );
    let icon_label = match input.icon_label.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            ensure!(
                !trimmed.is_empty()
                    && trimmed.len() <= 128
                    && !trimmed.chars().any(char::is_control),
                codes::INVALID_TEXT_STATUS
            );
            if icon_id == CUSTOM_TEXT_STATUS_ICON_ID {
                ensure!(
                    proto::text_status_units(trimmed) <= MAX_CUSTOM_ICON_LABEL_UNITS,
                    codes::INVALID_TEXT_STATUS
                );
            }
            Some(trimmed.to_owned())
        }
        None => {
            ensure!(
                icon_id != CUSTOM_TEXT_STATUS_ICON_ID,
                codes::INVALID_TEXT_STATUS
            );
            None
        }
    };
    let text = proto::normalize_text_status_text(&input.text)
        .map_err(|_| anyhow::anyhow!(codes::INVALID_TEXT_STATUS))?;
    ensure!(
        proto::text_status_units(&text) <= MAX_TEXT_STATUS_UNITS,
        codes::INVALID_TEXT_STATUS
    );
    let visibility = validate_visibility(&input.visibility)?;
    let request_hash = fingerprint(icon_id, icon_label.as_deref(), &text, &visibility)?;
    Ok(NormalizedSetInput {
        icon_id: icon_id.to_owned(),
        icon_label,
        text,
        visibility,
        request_hash,
    })
}

fn validate_visibility(visibility: &TextStatusVisibility) -> Result<TextStatusVisibility> {
    match visibility {
        TextStatusVisibility::Everyone => Ok(TextStatusVisibility::Everyone),
        TextStatusVisibility::OnlyMe => Ok(TextStatusVisibility::OnlyMe),
        TextStatusVisibility::VisibleTo { users, label_ids } => {
            let (users, label_ids) = validate_audience_lists(users, label_ids)?;
            Ok(TextStatusVisibility::VisibleTo { users, label_ids })
        }
        TextStatusVisibility::HiddenFrom { users, label_ids } => {
            let (users, label_ids) = validate_audience_lists(users, label_ids)?;
            Ok(TextStatusVisibility::HiddenFrom { users, label_ids })
        }
    }
}

fn validate_audience_lists(users: &[String], label_ids: &[u32]) -> Result<(Vec<String>, Vec<u32>)> {
    ensure!(
        !users.is_empty() || !label_ids.is_empty(),
        codes::INVALID_TEXT_STATUS
    );
    ensure!(
        users.len() <= MAX_TEXT_STATUS_AUDIENCE && label_ids.len() <= MAX_TEXT_STATUS_AUDIENCE,
        codes::INVALID_TEXT_STATUS
    );
    let mut seen_users = BTreeSet::new();
    let mut normalized_users = Vec::with_capacity(users.len());
    for raw in users {
        ensure!(
            raw.trim() == raw.as_str() && wechat_protocol::ordinary_identity(raw).is_ok(),
            codes::INVALID_TEXT_STATUS
        );
        ensure!(seen_users.insert(raw.as_str()), codes::INVALID_TEXT_STATUS);
        normalized_users.push(raw.clone());
    }
    let mut seen_labels = BTreeSet::new();
    let mut normalized_labels = Vec::with_capacity(label_ids.len());
    for &id in label_ids {
        ensure!(
            id != 0 && seen_labels.insert(id),
            codes::INVALID_TEXT_STATUS
        );
        normalized_labels.push(id);
    }
    Ok((normalized_users, normalized_labels))
}

pub(crate) fn check_audience_excludes_self(
    visibility: &TextStatusVisibility,
    own_username: &str,
) -> Result<()> {
    match visibility {
        TextStatusVisibility::VisibleTo { users, .. }
        | TextStatusVisibility::HiddenFrom { users, .. } => {
            ensure!(
                !users.iter().any(|u| u == own_username),
                codes::INVALID_TEXT_STATUS
            );
            Ok(())
        }
        TextStatusVisibility::Everyone | TextStatusVisibility::OnlyMe => Ok(()),
    }
}

fn fingerprint(
    icon_id: &str,
    icon_label: Option<&str>,
    text: &str,
    visibility: &TextStatusVisibility,
) -> Result<String> {
    let bytes = serde_json::to_vec(&(icon_id, icon_label, text, visibility))?;
    Ok(sha256_hex(&bytes))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
