//! WeCom customer-service (`@kefu.openim`) contact lookup (CGI 4010
//! `/cgi-bin/micromsg-bin/getopenimkefucontact`).

use crate::{protobuf as p, ContactRpc, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// CGI and path for `getopenimkefucontact`.
pub const OPENIM_KEFU_CONTACT_CGI: (u16, &str) =
    (4010, "/cgi-bin/micromsg-bin/getopenimkefucontact");
/// Default scene used when looking up an OpenIM Kefu contact.
pub const OPENIM_KEFU_DEFAULT_SCENE: u32 = 13;

const MAX_CUSTOM_FIELDS: usize = 16;
const MAX_FIELD_LEN: usize = 256;
const MAX_URL_LEN: usize = 4096;

/// One structured custom-info attribute returned for an OpenIM Kefu contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImKefuCustomField {
    /// Display section title or key.
    pub title: String,
    /// Attribute value or wording ID.
    pub value: String,
    /// Whether `value` is a wording ID requiring `getopenimresource` resolution.
    #[serde(default)]
    pub is_wording_id: bool,
}

/// Decoded OpenIM customer-service contact details from CGI 4010.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImKefuContactDetail {
    /// Exact `@kefu.openim` username.
    pub username: String,
    /// Display nickname, if present.
    pub nickname: Option<String>,
    /// Large avatar URL, if present.
    pub large_avatar_url: Option<String>,
    /// Small avatar URL, if present.
    pub small_avatar_url: Option<String>,
    /// Enterprise application ID, if present.
    pub app_id: Option<String>,
    /// Description wording ID, if present.
    pub desc_wording_id: Option<String>,
    /// Linked Finder username, if present.
    pub finder_username: Option<String>,
    /// Parsed custom-info attributes.
    pub custom_info: Vec<OpenImKefuCustomField>,
}

fn clean_bounded_text(raw: &str, max_len: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn valid_kefu_username(kf_username: &str) -> bool {
    !kf_username.is_empty()
        && kf_username.len() <= MAX_FIELD_LEN
        && kf_username
            .strip_suffix("@kefu.openim")
            .is_some_and(|prefix| !prefix.is_empty() && !prefix.contains('@'))
        && !kf_username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
}

fn extract_detail_value(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(v) = obj
        .get("desc")
        .or_else(|| obj.get("value"))
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| clean_bounded_text(s, MAX_FIELD_LEN))
    {
        return Some(v);
    }
    let action_param = obj.get("action_param").and_then(Value::as_str)?;
    let Ok(Value::Object(param)) = serde_json::from_str::<Value>(action_param) else {
        return None;
    };
    param
        .get("tel")
        .or_else(|| param.get("mail_to"))
        .or_else(|| param.get("url"))
        .and_then(Value::as_str)
        .and_then(|s| clean_bounded_text(s, MAX_FIELD_LEN))
}

fn parse_custom_info_json(raw: &str) -> Vec<OpenImKefuCustomField> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(items) = root
        .get("custom_info")
        .or_else(|| root.get("items"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if out.len() >= MAX_CUSTOM_FIELDS {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(title) = obj
            .get("title")
            .or_else(|| obj.get("key"))
            .and_then(Value::as_str)
            .and_then(|s| clean_bounded_text(s, MAX_FIELD_LEN))
        else {
            continue;
        };
        match obj.get("detail") {
            Some(Value::Array(details)) => {
                for detail in details {
                    if out.len() >= MAX_CUSTOM_FIELDS {
                        break;
                    }
                    let Some(d) = detail.as_object() else {
                        continue;
                    };
                    if let Some(value) = extract_detail_value(d) {
                        out.push(OpenImKefuCustomField {
                            title: title.clone(),
                            value,
                            is_wording_id: d.get("desc_type").and_then(Value::as_u64) == Some(1),
                        });
                    }
                }
            }
            Some(Value::Object(d)) => {
                if let Some(value) = extract_detail_value(d) {
                    out.push(OpenImKefuCustomField {
                        title,
                        value,
                        is_wording_id: d.get("desc_type").and_then(Value::as_u64) == Some(1),
                    });
                }
            }
            _ => {
                if let Some(value) = extract_detail_value(obj) {
                    out.push(OpenImKefuCustomField {
                        title,
                        value,
                        is_wording_id: obj.get("desc_type").and_then(Value::as_u64) == Some(1),
                    });
                }
            }
        }
    }
    out
}

/// Build a `GetOpenIMKefuContactReq` (CGI 4010) request.
pub fn kefu_contact_request(kf_username: &str, scene: u32) -> Result<ContactRpc> {
    ensure!(
        valid_kefu_username(kf_username),
        "Invalid OpenIM Kefu username"
    );
    let context = p::message(&[p::bytes(2, kf_username.as_bytes())])?;
    let client_status = p::message(&[p::uint(1, 1)])?;
    Ok(ContactRpc {
        cgi: OPENIM_KEFU_CONTACT_CGI.0,
        path: OPENIM_KEFU_CONTACT_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, &context),
            p::uint(2, u64::from(scene)),
            p::bytes(3, &client_status),
        ])?,
    })
}

/// Decode a `GetOpenIMKefuContactResp` (CGI 4010) response payload.
pub fn decode_kefu_contact(
    raw: &[u8],
    requested_username: &str,
) -> Result<OpenImKefuContactDetail> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM Kefu contact response exceeds limit"
    );
    ensure!(
        valid_kefu_username(requested_username),
        "Invalid OpenIM Kefu username"
    );
    let resp = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&resp)?)?;
    let contact_raw =
        p::optional_data(&resp, 2)?.ok_or_else(|| anyhow!("Missing OpenIMKefuContact payload"))?;
    let fields = p::decode(contact_raw)?;
    let str_field = |num: u32, max: usize| -> Result<Option<String>> {
        match p::optional_data(&fields, num)? {
            Some(bytes) => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| anyhow!("Invalid UTF-8 in OpenIMKefuContact field {num}"))?;
                Ok(clean_bounded_text(text, max))
            }
            None => Ok(None),
        }
    };
    let username =
        str_field(1, MAX_FIELD_LEN)?.ok_or_else(|| anyhow!("Missing OpenIM Kefu username"))?;
    ensure!(
        username == requested_username,
        "OpenIM Kefu contact identity mismatch"
    );
    let custom_info = match p::optional_data(&fields, 10)? {
        Some(raw_info) => {
            let info_fields = p::decode(raw_info)?;
            p::optional_data(&info_fields, 2)?
                .filter(|bytes| bytes.len() <= 16 * 1024)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(parse_custom_info_json)
                .unwrap_or_default()
        }
        None => Vec::new(),
    };
    Ok(OpenImKefuContactDetail {
        username,
        nickname: str_field(2, MAX_FIELD_LEN)?,
        large_avatar_url: str_field(3, MAX_URL_LEN)?,
        small_avatar_url: str_field(4, MAX_URL_LEN)?,
        app_id: str_field(11, MAX_FIELD_LEN)?,
        desc_wording_id: str_field(7, MAX_FIELD_LEN)?,
        finder_username: str_field(13, MAX_FIELD_LEN)?,
        custom_info,
    })
}
