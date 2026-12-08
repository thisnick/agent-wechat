//! Read OpenIM (`@openim`) contacts, resource wordings, and contact sync streams.
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub(crate) const CGI: u16 = 881;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/getopenimcontact";
/// CGI number for `GetOpenIMResource`.
pub const RESOURCE_CGI: u16 = 453;
/// CGI path for `GetOpenIMResource`.
pub const RESOURCE_PATH: &str = "/cgi-bin/micromsg-bin/getopenimresource";
/// CGI number for `OpenIMSync`.
pub const SYNC_CGI: u16 = 810;
/// CGI path for `OpenIMSync`.
pub const SYNC_PATH: &str = "/cgi-bin/micromsg-bin/openimsync";
/// CGI number for `ReliableSync` (`openimcontactsync`).
pub const CONTACT_SYNC_CGI: u16 = 15031;
/// CGI path for `ReliableSync` (`openimcontactsync`).
pub const CONTACT_SYNC_PATH: &str = "/cgi-bin/micromsg-bin/openimcontactsync";

const MAX_ID_BYTES: usize = 256;
const MAX_LABEL_BYTES: usize = 4096;
const MAX_URL_BYTES: usize = 16384;
const MAX_TICKET_BYTES: usize = 16384;
const MAX_CUSTOM_FIELDS: usize = 16;
const MAX_CUSTOM_FIELD_LEN: usize = 256;
const MAX_CUSTOM_INFO_JSON_BYTES: usize = 16 * 1024;
const MAX_RESOURCE_WORDING_IDS: usize = 16;
const MAX_SYNC_CURSOR_BYTES: usize = 65_536;

/// Supplied contact fields for one accepted OpenIM identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenImContact {
    /// Exact OpenIM username returned for the requested identity.
    pub username: String,
    /// Contact's nickname, preserving absent and present-empty values.
    pub nickname: Option<String>,
    /// Saved remark supplied by the service, when present.
    pub remark: Option<String>,
    /// Server-advertised large-avatar source. Validate it before any download.
    pub large_avatar_url: Option<String>,
    /// Server-advertised small-avatar source. Validate it before any download.
    pub small_avatar_url: Option<String>,
}

/// A service rejection retaining the signed OpenIM response code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenImServiceError {
    /// Signed `ret` returned by the OpenIM service.
    pub service_code: i32,
}

impl std::fmt::Display for OpenImServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "OpenIM service returned {}", self.service_code)
    }
}

impl std::error::Error for OpenImServiceError {}

fn identity(value: &str, suffix: &str) -> bool {
    value.len() <= MAX_ID_BYTES
        && value
            .strip_suffix(suffix)
            .is_some_and(|prefix| !prefix.is_empty() && !prefix.contains('@'))
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

/// Encode an exact OpenIM lookup with optional ordinary/OpenIM group context and ticket.
pub fn request(username: &str, room: Option<&str>, ticket: Option<&str>) -> Result<Vec<u8>> {
    ensure!(identity(username, "@openim"), "Invalid OpenIM identity");
    if let Some(room) = room {
        ensure!(
            identity(room, "@chatroom") || identity(room, "@im.chatroom"),
            "Invalid OpenIM room context"
        );
    }
    if let Some(ticket) = ticket {
        ensure!(
            ticket.len() <= MAX_TICKET_BYTES && !ticket.contains('\0'),
            "Invalid OpenIM lookup ticket"
        );
    }
    let mut fields = vec![p::bytes(1, username.as_bytes())];
    if let Some(room) = room {
        fields.push(p::bytes(2, room.as_bytes()));
    }
    if let Some(ticket) = ticket {
        fields.push(p::bytes(3, ticket.as_bytes()));
    }
    p::message(&fields)
}

fn optional_text(fields: &[p::Field], number: u32, max: usize) -> Result<Option<String>> {
    p::optional_data(fields, number)?
        .map(|bytes| {
            ensure!(bytes.len() <= max, "OpenIM field exceeds limit");
            let text = std::str::from_utf8(bytes)?;
            ensure!(!text.contains('\0'), "Invalid OpenIM text");
            Ok(text.to_owned())
        })
        .transpose()
}

fn decode_contact_envelope(bytes: &[u8], requested_username: &str) -> Result<Vec<p::Field>> {
    ensure!(
        identity(requested_username, "@openim"),
        "Invalid OpenIM identity"
    );
    ensure!(
        bytes.len() <= MAX_MESSAGE_BYTES,
        "OpenIM contact response exceeds bound"
    );
    let fields = p::decode(bytes)?;
    let raw_code = p::scalar(&fields, 1)?;
    let service_code = raw_code as u32 as i32;
    ensure!(
        raw_code <= u64::from(u32::MAX)
            || (service_code < 0 && raw_code == service_code as i64 as u64),
        "Invalid OpenIM service code"
    );
    let raw_contact = p::optional_data(&fields, 2)?;
    if service_code != 0 {
        return Err(OpenImServiceError { service_code }.into());
    }
    p::decode(raw_contact.ok_or_else(|| anyhow::anyhow!("Missing OpenIM contact"))?)
}

/// Decode an authenticated OpenIM response and require the exact requested contact identity.
pub fn decode_response(bytes: &[u8], requested_username: &str) -> Result<OpenImContact> {
    let contact = decode_contact_envelope(bytes, requested_username)?;
    let username = optional_text(&contact, 1, MAX_ID_BYTES)?
        .ok_or_else(|| anyhow::anyhow!("Missing OpenIM contact identity"))?;
    ensure!(
        username == requested_username,
        "OpenIM contact identity mismatch"
    );
    Ok(OpenImContact {
        username,
        nickname: optional_text(&contact, 2, MAX_LABEL_BYTES)?,
        remark: optional_text(&contact, 4, MAX_LABEL_BYTES)?,
        large_avatar_url: optional_text(&contact, 5, MAX_URL_BYTES)?,
        small_avatar_url: optional_text(&contact, 6, MAX_URL_BYTES)?,
    })
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// One custom enterprise profile field decoded from `OpenIMContactCustomInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImCustomField {
    /// Field title (for example, department or title).
    pub title: String,
    /// Field display value or unresolved `wording_id` when `is_wording_id` is `true`.
    pub value: String,
    /// Whether `value` is a `wording_id` (`desc_type == 1`) that requires CGI `453` resolution.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_wording_id: bool,
}

/// Full decoded `micromsg.OpenIMContact` detail record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImContactDetail {
    /// Exact OpenIM username (for example, `123@openim`).
    pub username: String,
    /// Contact nickname, when present and non-empty.
    pub nickname: Option<String>,
    /// Saved remark name, when present and non-empty.
    pub remark: Option<String>,
    /// Server-advertised large avatar URL.
    pub large_avatar_url: Option<String>,
    /// Server-advertised small avatar URL.
    pub small_avatar_url: Option<String>,
    /// Enterprise application ID (`app_id`), used for resource wording lookups.
    pub app_id: Option<String>,
    /// Wording ID (`desc_wording_id`) for the enterprise/organization name.
    pub desc_wording_id: Option<String>,
    /// Contact gender (`1` = male, `2` = female), when present.
    pub sex: Option<u32>,
    /// Contact type bitmask/flags.
    pub contact_type: Option<u32>,
    /// Associated Channels (Finder) username, when present.
    pub finder_username: Option<String>,
    /// Custom enterprise profile items decoded from `OpenIMContactCustomInfo`.
    pub custom_info: Vec<OpenImCustomField>,
}

/// Resource wordings decoded from `GetOpenIMResourceResp` (CGI `453`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenImResourceWording {
    /// Enterprise/organization display name resolved from `AppIdResource`, when present.
    pub corp_name: Option<String>,
    /// Account-type display title (for example, `openim_acct_type_title`), when present.
    pub acct_type_name: Option<String>,
    /// Key-value wordings returned under `AppIdResource`.
    pub app_wordings: HashMap<String, String>,
    /// Key-value wordings returned under `WordingIdResource` (indexed by `wording_id`).
    pub wordings: HashMap<String, String>,
}

/// One page of OpenIM contacts and deletions from `OpenIMSync` or `ReliableSync`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenImSyncPage {
    /// Added or updated `@openim` contacts in this page.
    pub contacts: Vec<OpenImContactDetail>,
    /// Deleted `@openim` usernames in this page.
    pub deleted: Vec<String>,
    /// Opaque sync cursor for the next page.
    pub next_cursor: Vec<u8>,
    /// Whether more pages are available from the server.
    pub has_more: bool,
}

fn clean_text(raw: &str, max_len: usize) -> Option<String> {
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

fn optional_utf8_clean(fields: &[p::Field], number: u32, max_len: usize) -> Result<Option<String>> {
    Ok(p::optional_data(fields, number)?
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|s| clean_text(s, max_len)))
}

fn optional_u32(fields: &[p::Field], number: u32) -> Result<Option<u32>> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(v)) => Ok(u32::try_from(*v).ok()),
        _ => Ok(None),
    }
}

fn extract_detail_value(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(v) = obj
        .get("desc")
        .or_else(|| obj.get("value"))
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| clean_text(s, MAX_CUSTOM_FIELD_LEN))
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
        .and_then(|s| clean_text(s, MAX_CUSTOM_FIELD_LEN))
}

fn push_custom_field(
    out: &mut Vec<OpenImCustomField>,
    title: String,
    obj: &serde_json::Map<String, Value>,
) {
    if let Some(value) = extract_detail_value(obj) {
        let is_wording_id = obj.get("desc_type").and_then(Value::as_u64) == Some(1);
        out.push(OpenImCustomField {
            title,
            value,
            is_wording_id,
        });
    }
}

fn parse_custom_info_json(raw: &str) -> Vec<OpenImCustomField> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let items = root
        .get("custom_info")
        .or_else(|| root.get("items"))
        .and_then(Value::as_array);
    let Some(items) = items else {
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
            .and_then(|s| clean_text(s, MAX_CUSTOM_FIELD_LEN))
        else {
            continue;
        };
        match obj.get("detail") {
            Some(Value::Array(details)) => {
                for detail in details {
                    if out.len() >= MAX_CUSTOM_FIELDS {
                        break;
                    }
                    if let Some(d) = detail.as_object() {
                        push_custom_field(&mut out, title.clone(), d);
                    }
                }
            }
            Some(Value::Object(d)) => push_custom_field(&mut out, title, d),
            _ => push_custom_field(&mut out, title, obj),
        }
    }
    out
}

fn decode_contact_fields(c: &[p::Field]) -> Result<OpenImContactDetail> {
    let username = optional_utf8_clean(c, 1, MAX_ID_BYTES)?
        .ok_or_else(|| anyhow!("Missing OpenIM username"))?;
    ensure!(identity(&username, "@openim"), "Invalid OpenIM identity");
    let custom_info = if let Some(ci_bytes) = p::optional_data(c, 12)? {
        let ci = p::decode(ci_bytes)?;
        p::optional_data(&ci, 2)?
            .filter(|bytes| !bytes.is_empty() && bytes.len() <= MAX_CUSTOM_INFO_JSON_BYTES)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .map(parse_custom_info_json)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    Ok(OpenImContactDetail {
        username,
        nickname: optional_utf8_clean(c, 2, MAX_LABEL_BYTES)?,
        contact_type: optional_u32(c, 3)?,
        remark: optional_utf8_clean(c, 4, MAX_LABEL_BYTES)?,
        large_avatar_url: optional_text(c, 5, MAX_URL_BYTES)?,
        small_avatar_url: optional_text(c, 6, MAX_URL_BYTES)?,
        app_id: optional_utf8_clean(c, 14, MAX_ID_BYTES)?,
        sex: optional_u32(c, 15)?.filter(|v| matches!(v, 1 | 2)),
        desc_wording_id: optional_utf8_clean(c, 16, MAX_ID_BYTES)?,
        finder_username: optional_utf8_clean(c, 17, MAX_ID_BYTES)?,
        custom_info,
    })
}

/// Decode a standalone `micromsg.OpenIMContact` record.
pub fn decode_contact_record(raw: &[u8]) -> Result<OpenImContactDetail> {
    let c = p::decode(raw)?;
    decode_contact_fields(&c)
}

/// Decode a `GetOpenIMContactResp` (CGI `881`) raw payload into full OpenIM contact details.
pub fn decode_contact_detail(raw: &[u8], requested_username: &str) -> Result<OpenImContactDetail> {
    let contact = decode_contact_envelope(raw, requested_username)?;
    let detail = decode_contact_fields(&contact)?;
    ensure!(
        detail.username == requested_username,
        "OpenIM contact username mismatch"
    );
    Ok(detail)
}

/// Build a `GetOpenIMResourceReq` (CGI `453`) request payload.
pub fn encode_resource_request(
    language: &str,
    app_id: &str,
    wording_ids: &[&str],
) -> Result<Vec<u8>> {
    let language = language.trim();
    let app_id = app_id.trim();
    ensure!(
        !language.is_empty() && language.len() <= MAX_ID_BYTES && !language.contains('\0'),
        "Invalid OpenIM language"
    );
    ensure!(
        !app_id.is_empty() && app_id.len() <= MAX_ID_BYTES && !app_id.contains('\0'),
        "Invalid OpenIM app_id"
    );
    let mut fields = vec![
        p::bytes(1, language.as_bytes()),
        p::bytes(2, app_id.as_bytes()),
    ];
    let mut seen = Vec::new();
    for id in wording_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty()
            && trimmed.len() <= MAX_ID_BYTES
            && !trimmed.contains('\0')
            && !seen.contains(&trimmed)
        {
            seen.push(trimmed);
            fields.push(p::bytes(3, trimmed.as_bytes()));
            if seen.len() >= MAX_RESOURCE_WORDING_IDS {
                break;
            }
        }
    }
    p::message(&fields)
}

fn decode_wording_resource(bytes: &[u8]) -> Result<(Option<String>, Option<String>)> {
    let f = p::decode(bytes)?;
    Ok((
        optional_utf8_clean(&f, 1, MAX_ID_BYTES)?,
        optional_utf8_clean(&f, 2, MAX_LABEL_BYTES)?,
    ))
}

fn is_http_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

/// Decode a `GetOpenIMResourceResp` (CGI `453`) response payload.
pub fn decode_resource_response(raw: &[u8]) -> Result<OpenImResourceWording> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM resource response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, "OpenIM resource lookup rejected (code {code})");

    let mut corp_name = None;
    let mut app_wordings = HashMap::new();
    if let Some(app_res_bytes) = p::optional_data(&top, 2)? {
        let app_res = p::decode(app_res_bytes)?;
        let mut fallback_corp = None;
        for field in app_res.iter().filter(|f| f.number == 2) {
            if let p::Value::Bytes(bytes) = &field.value {
                if let Ok((Some(key), Some(wording))) = decode_wording_resource(bytes) {
                    if key == "corp" {
                        corp_name = Some(wording.clone());
                    } else if fallback_corp.is_none()
                        && !key.starts_with("openim_")
                        && !is_http_url(&wording)
                    {
                        fallback_corp = Some(wording.clone());
                    }
                    app_wordings.insert(key, wording);
                }
            }
        }
        if corp_name.is_none() {
            corp_name = fallback_corp;
        }
    }

    let mut acct_type_name = None;
    if let Some(acct_res_bytes) = p::optional_data(&top, 3)? {
        let acct_res = p::decode(acct_res_bytes)?;
        let mut fallback_acct = None;
        for field in acct_res.iter().filter(|f| f.number == 2) {
            if let p::Value::Bytes(bytes) = &field.value {
                if let Ok((Some(key), Some(wording))) = decode_wording_resource(bytes) {
                    if key == "openim_acct_type_title" {
                        acct_type_name = Some(wording);
                        break;
                    }
                    if fallback_acct.is_none() && !is_http_url(&wording) {
                        fallback_acct = Some(wording);
                    }
                }
            }
        }
        if acct_type_name.is_none() {
            acct_type_name = fallback_acct;
        }
    }

    let mut wordings = HashMap::new();
    for field in top.iter().filter(|f| f.number == 4) {
        if let p::Value::Bytes(bytes) = &field.value {
            if let Ok((Some(id), Some(wording))) = decode_wording_resource(bytes) {
                wordings.insert(id, wording);
            }
        }
    }

    Ok(OpenImResourceWording {
        corp_name,
        acct_type_name,
        app_wordings,
        wordings,
    })
}

/// Build an `OpenIMSyncRequest` (CGI `810` `/cgi-bin/micromsg-bin/openimsync`).
pub fn encode_sync_request(state: &AccountState, selector: u32, cursor: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        cursor.len() <= MAX_SYNC_CURSOR_BYTES,
        "OpenIM sync cursor exceeds bound"
    );
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let key_buf = p::buffer(cursor);
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, selector.into()),
        p::bytes(3, &key_buf),
    ])
}

fn apply_sync_cmd(page: &mut OpenImSyncPage, cmd_id: u32, payload: &[u8], allow_raw: bool) {
    match cmd_id {
        400 => {
            let detail = if allow_raw {
                decode_contact_record(payload)
                    .or_else(|_| p::unbuffer(payload).and_then(|u| decode_contact_record(&u)))
            } else {
                p::unbuffer(payload).and_then(|u| decode_contact_record(&u))
            };
            if let Ok(detail) = detail {
                page.contacts.push(detail);
            }
        }
        402 => {
            let del = if allow_raw {
                p::decode(payload).or_else(|_| p::unbuffer(payload).and_then(|u| p::decode(&u)))
            } else {
                p::unbuffer(payload).and_then(|u| p::decode(&u))
            };
            if let Ok(del_fields) = del {
                if let Ok(Some(username)) = optional_utf8_clean(&del_fields, 1, MAX_ID_BYTES) {
                    if identity(&username, "@openim") {
                        page.deleted.push(username);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Decode an `OpenIMSyncResponse` (CGI `810`).
pub fn decode_sync_response(raw: &[u8]) -> Result<OpenImSyncPage> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM sync response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, "OpenIM sync rejected (code {code})");

    let mut page = OpenImSyncPage::default();
    if let Some(cmd_list_bytes) = p::optional_data(&top, 2)? {
        let cmd_list = p::decode(cmd_list_bytes)?;
        for item_field in cmd_list.iter().filter(|f| f.number == 2) {
            let p::Value::Bytes(item_bytes) = &item_field.value else {
                continue;
            };
            let Ok(item) = p::decode(item_bytes) else {
                continue;
            };
            let Ok(Some(cmd_id)) = optional_u32(&item, 1) else {
                continue;
            };
            let Ok(Some(buf_bytes)) = p::optional_data(&item, 2) else {
                continue;
            };
            apply_sync_cmd(&mut page, cmd_id, buf_bytes, false);
        }
    }

    page.has_more = matches!(p::optional(&top, 3)?, Some(p::Value::Varint(v)) if *v != 0);
    if let Some(key_buf) = p::optional_data(&top, 4)? {
        let cursor = p::unbuffer(key_buf)?;
        ensure!(
            cursor.len() <= MAX_SYNC_CURSOR_BYTES,
            "OpenIM sync cursor exceeds bound"
        );
        page.next_cursor = cursor;
    }
    Ok(page)
}

/// Build a `ReliableSyncRequest` for CGI `15031` `/cgi-bin/micromsg-bin/openimcontactsync`.
pub fn encode_contact_sync_request(
    state: &AccountState,
    cursor: &[u8],
    message_cursor: &[u8],
    continuation: bool,
) -> Result<Vec<u8>> {
    ensure!(
        cursor.len() <= MAX_SYNC_CURSOR_BYTES,
        "OpenIM contact cursor exceeds bound"
    );
    ensure!(
        message_cursor.len() <= MAX_SYNC_CURSOR_BYTES,
        "Message cursor exceeds bound"
    );
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut fields = vec![
        p::bytes(1, &base),
        p::uint(2, if continuation { 4 } else { 3 }),
        p::uint(3, 0),
        p::bytes(4, cursor),
    ];
    if !message_cursor.is_empty() {
        fields.push(p::bytes(5, message_cursor));
    }
    p::message(&fields)
}

/// Decode a `ReliableSyncResponse` for CGI `15031` `/cgi-bin/micromsg-bin/openimcontactsync`.
pub fn decode_contact_sync_response(raw: &[u8]) -> Result<OpenImSyncPage> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM contact sync response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, "OpenIM contact sync rejected (code {code})");

    let mut page = OpenImSyncPage::default();
    if let Some(next_cursor) = p::optional_data(&top, 3)? {
        ensure!(
            next_cursor.len() <= MAX_SYNC_CURSOR_BYTES,
            "OpenIM contact cursor exceeds bound"
        );
        page.next_cursor = next_cursor.to_vec();
    }

    for field in top {
        match (field.number, field.value) {
            (2, p::Value::Varint(flag)) => {
                if flag != 0 {
                    page.has_more = true;
                }
            }
            (4, p::Value::Bytes(item_bytes)) => {
                let Ok(item) = p::decode(&item_bytes) else {
                    continue;
                };
                let Ok(Some(cmd_id)) = optional_u32(&item, 1) else {
                    continue;
                };
                let Ok(Some(payload)) = p::optional_data(&item, 2) else {
                    continue;
                };
                apply_sync_cmd(&mut page, cmd_id, payload, true);
            }
            _ => {}
        }
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "123@openim";

    fn response(fields: &[Vec<u8>]) -> Vec<u8> {
        p::message(&[p::int32(1, 0), p::bytes(2, &p::message(fields).unwrap())]).unwrap()
    }

    #[test]
    fn request_matches_the_direct_string_wire_layout() {
        // Three direct string fields, in field-number order. Optional context
        // and ticket presence is controlled separately from the required identity.
        let expected =
            hex::decode("0a0a313233406f70656e696d120a374063686174726f6f6d1a0174").unwrap();
        assert_eq!(
            request(USER, Some("7@chatroom"), Some("t")).unwrap(),
            expected
        );
        assert_eq!(
            request(USER, None, None).unwrap(),
            hex::decode("0a0a313233406f70656e696d").unwrap()
        );
        assert!(request(USER, Some("7@im.chatroom"), None).is_ok());
        assert_eq!(
            request(USER, None, Some("")).unwrap(),
            hex::decode("0a0a313233406f70656e696d1a00").unwrap()
        );
    }

    #[test]
    fn request_rejects_invalid_identities_contexts_and_oversized_tickets() {
        for user in [
            "",
            "@openim",
            "person",
            "person@kefu.openim",
            "two words@openim",
            "x@y@openim",
        ] {
            assert!(request(user, None, None).is_err());
        }
        assert!(request(&format!("{}@openim", "x".repeat(MAX_ID_BYTES)), None, None).is_err());
        for room in [
            "",
            "@chatroom",
            "person",
            "person@openim",
            "two words@chatroom",
        ] {
            assert!(request(USER, Some(room), None).is_err());
        }
        assert!(request(USER, None, Some(&"x".repeat(MAX_TICKET_BYTES + 1))).is_err());
        assert!(request(USER, None, Some("bad\0ticket")).is_err());
    }

    #[test]
    fn response_reads_supplied_fields_and_preserves_empty_values() {
        let bytes = response(&[
            p::bytes(1, USER.as_bytes()),
            p::bytes(2, "Example member".as_bytes()),
            p::bytes(4, b""),
            p::bytes(5, b"https://wework.qpic.cn/synthetic-large"),
            p::bytes(6, b"https://wework.qpic.cn/synthetic-small"),
            p::uint(99, 1),
            p::uint(99, 2),
        ]);
        let contact = decode_response(&bytes, USER).unwrap();
        assert_eq!(contact.username, USER);
        assert_eq!(contact.nickname.as_deref(), Some("Example member"));
        assert_eq!(contact.remark.as_deref(), Some(""));
        assert_eq!(
            contact.large_avatar_url.as_deref(),
            Some("https://wework.qpic.cn/synthetic-large")
        );
        assert_eq!(
            contact.small_avatar_url.as_deref(),
            Some("https://wework.qpic.cn/synthetic-small")
        );
        let minimal = decode_response(&response(&[p::bytes(1, USER.as_bytes())]), USER).unwrap();
        assert!(
            minimal.nickname.is_none()
                && minimal.remark.is_none()
                && minimal.small_avatar_url.is_none()
        );
    }

    #[test]
    fn response_preserves_signed_service_rejections() {
        for code in [-1, -13, i32::MIN, 1, i32::MAX] {
            let bytes = p::message(&[p::int32(1, code)]).unwrap();
            let error = decode_response(&bytes, USER).unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<OpenImServiceError>()
                    .unwrap()
                    .service_code,
                code
            );
        }
    }

    #[test]
    fn response_rejects_cross_identity_ambiguous_or_malformed_fields() {
        for bytes in [
            Vec::new(),
            p::bytes(2, &p::bytes(1, USER.as_bytes())),
            p::int32(1, 0),
            response(&[]),
            p::message(&[
                p::int32(1, 0),
                p::int32(1, 0),
                p::bytes(2, &p::bytes(1, USER.as_bytes())),
            ])
            .unwrap(),
            p::message(&[p::int32(1, 0), p::bytes(2, b""), p::bytes(2, b"")]).unwrap(),
            p::message(&[p::uint(1, 1u64 << 32), p::bytes(2, b"")]).unwrap(),
            response(&[p::bytes(1, b"456@openim")]),
            response(&[p::bytes(1, USER.as_bytes()), p::bytes(1, USER.as_bytes())]),
            response(&[p::bytes(1, USER.as_bytes()), p::uint(2, 1)]),
            response(&[p::bytes(1, USER.as_bytes()), p::bytes(2, &[0xff])]),
            response(&[
                p::bytes(1, USER.as_bytes()),
                p::bytes(2, &vec![b'x'; MAX_LABEL_BYTES + 1]),
            ]),
            response(&[
                p::bytes(1, USER.as_bytes()),
                p::bytes(4, b"one"),
                p::bytes(4, b"two"),
            ]),
            response(&[
                p::bytes(1, USER.as_bytes()),
                p::bytes(5, &vec![b'x'; MAX_URL_BYTES + 1]),
            ]),
            response(&[
                p::bytes(1, USER.as_bytes()),
                p::bytes(6, b"one"),
                p::bytes(6, b"two"),
            ]),
        ] {
            assert!(decode_response(&bytes, USER).is_err());
        }
    }

    #[test]
    fn decodes_contact_detail_with_nested_and_flat_custom_info() {
        let nested_json = r#"{"custom_info":[{"title":"Real Name","detail":[{"desc":"Example Member","desc_type":0,"icon":"https://example.invalid/icon.png","action":0}]},{"title":"Department","detail":[{"desc":"w_dept_1","desc_type":1}]},{"title":"Phone","detail":[{"action_param":"{\"tel\":\"10001\"}"}]}]}"#;
        let custom_msg = p::message(&[p::uint(1, 0), p::bytes(2, nested_json.as_bytes())]).unwrap();
        let contact = p::message(&[
            p::bytes(1, b"78813001@openim"),
            p::bytes(2, b"Example Member"),
            p::uint(3, 0),
            p::bytes(4, b"Member Remark"),
            p::bytes(5, b"https://example.invalid/big"),
            p::bytes(6, b"https://example.invalid/small"),
            p::bytes(12, &custom_msg),
            p::bytes(14, b"3552365301"),
            p::uint(15, 2),
            p::bytes(16, b"100001"),
            p::bytes(17, b"v2_finder_example"),
        ])
        .unwrap();
        let resp = p::message(&[p::uint(1, 0), p::bytes(2, &contact)]).unwrap();

        let detail = decode_contact_detail(&resp, "78813001@openim").unwrap();
        assert_eq!(detail.username, "78813001@openim");
        assert_eq!(detail.nickname.as_deref(), Some("Example Member"));
        assert_eq!(detail.remark.as_deref(), Some("Member Remark"));
        assert_eq!(detail.app_id.as_deref(), Some("3552365301"));
        assert_eq!(detail.sex, Some(2));
        assert_eq!(detail.desc_wording_id.as_deref(), Some("100001"));
        assert_eq!(detail.finder_username.as_deref(), Some("v2_finder_example"));
        assert_eq!(detail.custom_info.len(), 3);
        assert_eq!(detail.custom_info[0].title, "Real Name");
        assert_eq!(detail.custom_info[0].value, "Example Member");
        assert!(!detail.custom_info[0].is_wording_id);
        assert_eq!(detail.custom_info[1].title, "Department");
        assert_eq!(detail.custom_info[1].value, "w_dept_1");
        assert!(detail.custom_info[1].is_wording_id);
        assert_eq!(detail.custom_info[2].title, "Phone");
        assert_eq!(detail.custom_info[2].value, "10001");

        let flat_json = r#"{"items":[{"title":"Role","desc":"Engineer"}]}"#;
        let flat_custom = p::message(&[p::uint(1, 1), p::bytes(2, flat_json.as_bytes())]).unwrap();
        let flat_contact =
            p::message(&[p::bytes(1, b"78813002@openim"), p::bytes(12, &flat_custom)]).unwrap();
        let flat_detail = decode_contact_record(&flat_contact).unwrap();
        assert_eq!(flat_detail.custom_info.len(), 1);
        assert_eq!(flat_detail.custom_info[0].title, "Role");
        assert_eq!(flat_detail.custom_info[0].value, "Engineer");
    }

    #[test]
    fn encodes_and_decodes_repeated_openim_resource_wordings() {
        let req =
            encode_resource_request("zh_CN", "3552365301", &["100001", "100001", "100002", ""])
                .unwrap();
        let req_fields = p::decode(&req).unwrap();
        assert_eq!(
            p::optional_data(&req_fields, 1).unwrap(),
            Some(b"zh_CN".as_slice())
        );
        assert_eq!(
            p::optional_data(&req_fields, 2).unwrap(),
            Some(b"3552365301".as_slice())
        );
        let req_ids: Vec<_> = req_fields
            .iter()
            .filter(|f| f.number == 3)
            .filter_map(|f| match &f.value {
                p::Value::Bytes(b) => Some(b.as_slice()),
                _ => None,
            })
            .collect();
        assert_eq!(req_ids, vec![b"100001".as_slice(), b"100002".as_slice()]);

        let base_ok = p::message(&[p::uint(1, 0)]).unwrap();
        let w_icon = p::message(&[
            p::bytes(1, b"openim_desc_icon"),
            p::bytes(2, b"https://example.invalid/icon.png"),
        ])
        .unwrap();
        let w_intro = p::message(&[
            p::bytes(1, b"openim_intro_desc"),
            p::bytes(2, b"Enterprise User"),
        ])
        .unwrap();
        let app_res =
            p::message(&[p::uint(1, 1), p::bytes(2, &w_icon), p::bytes(2, &w_intro)]).unwrap();
        let acct_title = p::message(&[
            p::bytes(1, b"openim_acct_type_title"),
            p::bytes(2, b"WeCom"),
        ])
        .unwrap();
        let acct_icon = p::message(&[
            p::bytes(1, b"openim_acct_type_icon"),
            p::bytes(2, b"https://example.invalid/acct.png"),
        ])
        .unwrap();
        let acct_res = p::message(&[
            p::bytes(1, b"wework"),
            p::bytes(2, &acct_title),
            p::bytes(2, &acct_icon),
        ])
        .unwrap();
        let w_corp = p::message(&[p::bytes(1, b"100001"), p::bytes(2, b"Example Corp")]).unwrap();
        let w_dept = p::message(&[p::bytes(1, b"100002"), p::bytes(2, b"Example Dept")]).unwrap();
        let resp = p::message(&[
            p::bytes(1, &base_ok),
            p::bytes(2, &app_res),
            p::bytes(3, &acct_res),
            p::bytes(4, &w_corp),
            p::bytes(4, &w_dept),
        ])
        .unwrap();

        let decoded = decode_resource_response(&resp).unwrap();
        assert_eq!(decoded.corp_name, None);
        assert_eq!(decoded.acct_type_name.as_deref(), Some("WeCom"));
        assert_eq!(
            decoded.wordings.get("100001").map(String::as_str),
            Some("Example Corp")
        );
        assert_eq!(
            decoded.wordings.get("100002").map(String::as_str),
            Some("Example Dept")
        );
        assert_eq!(
            decoded
                .app_wordings
                .get("openim_desc_icon")
                .map(String::as_str),
            Some("https://example.invalid/icon.png")
        );
    }

    #[test]
    fn encodes_and_decodes_openim_sync_and_contact_stream() {
        let state = AccountState {
            schema: 1,
            device: crate::DeviceProfile::generate("iPad".into()).unwrap(),
            uin: 12345,
            own_username: "wxid_test".into(),
            cookie: Vec::new(),
            session_key: vec![0x11; 16],
            request_key: Vec::new(),
            response_key: Vec::new(),
            auto_auth_key: Vec::new(),
            key_info: Vec::new(),
            database_password: Vec::new(),
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };

        let sync_req = encode_sync_request(&state, 7, b"cur_0").unwrap();
        let sync_req_fields = p::decode(&sync_req).unwrap();
        assert_eq!(p::scalar(&sync_req_fields, 2).unwrap(), 7);
        assert_eq!(
            p::unbuffer(p::optional_data(&sync_req_fields, 3).unwrap().unwrap()).unwrap(),
            b"cur_0"
        );

        let base_ok = p::message(&[p::uint(1, 0)]).unwrap();
        let contact = p::message(&[
            p::bytes(1, b"78813001@openim"),
            p::bytes(2, b"Example Sync Contact"),
            p::bytes(14, b"3552365301"),
        ])
        .unwrap();
        let del = p::message(&[p::bytes(1, b"78813002@openim")]).unwrap();
        let cmd1 = p::message(&[p::uint(1, 400), p::bytes(2, &p::buffer(&contact))]).unwrap();
        let cmd2 = p::message(&[p::uint(1, 402), p::bytes(2, &p::buffer(&del))]).unwrap();
        let cmd_list =
            p::message(&[p::uint(1, 2), p::bytes(2, &cmd1), p::bytes(2, &cmd2)]).unwrap();
        let sync_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::bytes(2, &cmd_list),
            p::uint(3, 1),
            p::bytes(4, &p::buffer(b"next_cursor")),
        ])
        .unwrap();

        let page = decode_sync_response(&sync_resp).unwrap();
        assert!(page.has_more);
        assert_eq!(page.next_cursor, b"next_cursor");
        assert_eq!(page.contacts.len(), 1);
        assert_eq!(page.contacts[0].username, "78813001@openim");
        assert_eq!(page.deleted, vec!["78813002@openim".to_owned()]);

        let stream_req = encode_contact_sync_request(&state, b"cur_a", b"msg_k", true).unwrap();
        let stream_req_fields = p::decode(&stream_req).unwrap();
        assert_eq!(p::scalar(&stream_req_fields, 2).unwrap(), 4);
        assert_eq!(
            p::optional_data(&stream_req_fields, 4).unwrap(),
            Some(b"cur_a".as_slice())
        );
        assert_eq!(
            p::optional_data(&stream_req_fields, 5).unwrap(),
            Some(b"msg_k".as_slice())
        );

        let item1 = p::message(&[p::uint(1, 400), p::bytes(2, &p::buffer(&contact))]).unwrap();
        let item2 = p::message(&[p::uint(1, 402), p::bytes(2, &del)]).unwrap();
        let stream_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::uint(2, 1),
            p::bytes(3, b"next_reliable"),
            p::bytes(4, &item1),
            p::bytes(4, &item2),
        ])
        .unwrap();
        let stream_page = decode_contact_sync_response(&stream_resp).unwrap();
        assert!(stream_page.has_more);
        assert_eq!(stream_page.next_cursor, b"next_reliable");
        assert_eq!(stream_page.contacts.len(), 1);
        assert_eq!(stream_page.contacts[0].username, "78813001@openim");
        assert_eq!(stream_page.deleted, vec!["78813002@openim".to_owned()]);
    }

    #[test]
    fn resource_request_matches_literal_wire_bytes() {
        // field 1: "zh_CN", field 2: "app1", field 3: "w1"
        let expected = hex::decode("0a057a685f434e1204617070311a027731").unwrap();
        assert_eq!(
            encode_resource_request("zh_CN", "app1", &["w1"]).unwrap(),
            expected
        );
    }
}
