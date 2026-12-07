//! Read one exact OpenIM contact through the supported native contact operation.
use crate::protobuf as p;
use crate::wire;
#[cfg(not(target_arch = "wasm32"))]
use crate::AccountState;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub(crate) const CGI: u16 = 881;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/getopenimcontact";
pub(crate) const RESOURCE_CGI: u16 = 453;
pub(crate) const RESOURCE_PATH: &str = "/cgi-bin/micromsg-bin/getopenimresource";
pub(crate) const CONTACT_SYNC_CGI: u16 = 15031;
pub(crate) const CONTACT_SYNC_PATH: &str = "/cgi-bin/micromsg-bin/openimcontactsync";
pub(crate) const LEGACY_SYNC_CGI: u16 = 810;
pub(crate) const LEGACY_SYNC_PATH: &str = "/cgi-bin/micromsg-bin/openimsync";
const MAX_ID_BYTES: usize = 256;
const MAX_LABEL_BYTES: usize = 4096;
const MAX_URL_BYTES: usize = 16384;
const MAX_TICKET_BYTES: usize = 16384;
const MAX_CUSTOM_FIELDS: usize = 16;
const MAX_CURSOR_BYTES: usize = 65_536;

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

/// Decode an authenticated OpenIM response and require the exact requested contact identity.
pub fn decode_response(bytes: &[u8], requested_username: &str) -> Result<OpenImContact> {
    ensure!(
        identity(requested_username, "@openim"),
        "Invalid OpenIM identity"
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
    let contact = p::decode(raw_contact.ok_or_else(|| anyhow::anyhow!("Missing OpenIM contact"))?)?;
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

/// Custom enterprise profile field carried on an OpenIM contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImCustomField {
    /// Display label for the custom field.
    pub title: String,
    /// Value text for the custom field.
    pub value: String,
}

/// Extended profile details for an authenticated OpenIM (`@openim`) contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImContactDetail {
    /// Exact OpenIM username (`...@openim`).
    pub username: String,
    /// Contact's nickname, when present.
    pub nickname: Option<String>,
    /// Saved remark, when present.
    pub remark: Option<String>,
    /// Server-advertised large-avatar URL.
    pub large_avatar_url: Option<String>,
    /// Server-advertised small-avatar URL.
    pub small_avatar_url: Option<String>,
    /// OpenIM enterprise application identifier (`app_id`).
    pub app_id: Option<String>,
    /// Resource wording key for the enterprise description.
    pub desc_wording_id: Option<String>,
    /// Gender code (`1` male, `2` female), when supplied.
    pub sex: Option<u32>,
    /// OpenIM contact type value, when supplied.
    pub contact_type: Option<u32>,
    /// Linked Channels/Finder username, when supplied.
    pub finder_username: Option<String>,
    /// Visible custom enterprise profile fields.
    pub custom_info: Vec<OpenImCustomField>,
}

/// Resolved organization wording returned by `/cgi-bin/micromsg-bin/getopenimresource`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImResourceWording {
    /// Organization/company display name, when supplied.
    pub corp_name: Option<String>,
    /// Individual wording strings keyed by wording identifier.
    pub wordings: HashMap<String, String>,
}

/// One page of OpenIM contact sync results from `openimcontactsync` or `openimsync`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImSyncPage {
    /// Added or updated OpenIM contacts in this batch.
    pub contacts: Vec<OpenImContactDetail>,
    /// Deleted OpenIM usernames in this batch.
    pub deleted: Vec<String>,
    /// Opaque sync cursor for the next page.
    pub next_cursor: Vec<u8>,
    /// True when the server indicated more pages remain.
    pub has_more: bool,
}

fn clean_detail_text(raw: &str, max_bytes: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_bytes {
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

fn optional_u32(fields: &[p::Field], number: u32) -> Result<Option<u32>> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(v)) => Ok(u32::try_from(*v).ok()),
        _ => Ok(None),
    }
}

fn parse_custom_info_json(raw: &str) -> Vec<OpenImCustomField> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let items = root
        .get("items")
        .or_else(|| root.get("custom_info"))
        .and_then(Value::as_array);
    let Some(items) = items else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.iter().take(MAX_CUSTOM_FIELDS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = obj
            .get("title")
            .or_else(|| obj.get("key"))
            .and_then(Value::as_str)
            .and_then(|s| clean_detail_text(s, 256));
        let value = obj
            .get("desc")
            .or_else(|| obj.get("value"))
            .or_else(|| obj.get("text"))
            .and_then(Value::as_str)
            .and_then(|s| clean_detail_text(s, 256));
        if let (Some(title), Some(value)) = (title, value) {
            out.push(OpenImCustomField { title, value });
        }
    }
    out
}

/// Decode a standalone `micromsg.OpenIMContact` record into [`OpenImContactDetail`].
pub fn decode_contact_record(raw: &[u8]) -> Result<OpenImContactDetail> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "OpenIM contact record exceeds bound"
    );
    let c = p::decode(raw)?;
    let username = optional_text(&c, 1, MAX_ID_BYTES)?
        .ok_or_else(|| anyhow::anyhow!("Missing OpenIM username"))?;
    ensure!(identity(&username, "@openim"), "Invalid OpenIM identity");
    let custom_info = if let Some(ci_bytes) = p::optional_data(&c, 12)? {
        let ci = p::decode(ci_bytes)?;
        let visible = optional_u32(&ci, 1)?.unwrap_or(1);
        if visible != 0 {
            optional_text(&ci, 2, MAX_LABEL_BYTES)?
                .map(|json_str| parse_custom_info_json(&json_str))
                .unwrap_or_default()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(OpenImContactDetail {
        username,
        nickname: optional_text(&c, 2, MAX_LABEL_BYTES)?,
        contact_type: optional_u32(&c, 3)?,
        remark: optional_text(&c, 4, MAX_LABEL_BYTES)?,
        large_avatar_url: optional_text(&c, 5, MAX_URL_BYTES)?,
        small_avatar_url: optional_text(&c, 6, MAX_URL_BYTES)?,
        app_id: optional_text(&c, 14, 256)?,
        sex: optional_u32(&c, 15)?.filter(|v| matches!(v, 1 | 2)),
        desc_wording_id: optional_text(&c, 16, 256)?,
        finder_username: optional_text(&c, 17, 256)?,
        custom_info,
    })
}

/// Decode a CGI `881` (`getopenimcontact`) response into [`OpenImContactDetail`].
pub fn decode_contact_detail(raw: &[u8], requested_username: &str) -> Result<OpenImContactDetail> {
    ensure!(
        identity(requested_username, "@openim"),
        "Invalid OpenIM identity"
    );
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "OpenIM contact response exceeds bound"
    );
    let top = p::decode(raw)?;
    let raw_code = p::scalar(&top, 1)?;
    let service_code = raw_code as u32 as i32;
    ensure!(
        raw_code <= u64::from(u32::MAX)
            || (service_code < 0 && raw_code == service_code as i64 as u64),
        "Invalid OpenIM service code"
    );
    let raw_contact = p::optional_data(&top, 2)?;
    if service_code != 0 {
        return Err(OpenImServiceError { service_code }.into());
    }
    let detail = decode_contact_record(
        raw_contact.ok_or_else(|| anyhow::anyhow!("Missing OpenIM contact payload"))?,
    )?;
    ensure!(
        detail.username == requested_username,
        "OpenIM contact username mismatch"
    );
    Ok(detail)
}

/// Encode a CGI `453` (`/cgi-bin/micromsg-bin/getopenimresource`) request.
pub fn resource_request(language: &str, app_id: &str, wording_ids: &[&str]) -> Result<Vec<u8>> {
    ensure!(
        !language.trim().is_empty() && language.len() <= 64,
        "Invalid OpenIM resource language"
    );
    ensure!(
        !app_id.trim().is_empty() && app_id.len() <= 256,
        "Invalid OpenIM app_id"
    );
    let mut fields = vec![
        p::bytes(1, language.as_bytes()),
        p::bytes(2, app_id.as_bytes()),
    ];
    for id in wording_ids.iter().take(16) {
        if !id.trim().is_empty() && id.len() <= 256 {
            fields.push(p::bytes(3, id.as_bytes()));
        }
    }
    p::message(&fields)
}

fn decode_wording_resource(bytes: &[u8]) -> Result<(Option<String>, Option<String>)> {
    let f = p::decode(bytes)?;
    Ok((
        optional_text(&f, 1, 256)?.and_then(|s| clean_detail_text(&s, 256)),
        optional_text(&f, 2, MAX_LABEL_BYTES)?.and_then(|s| clean_detail_text(&s, MAX_LABEL_BYTES)),
    ))
}

/// Decode a CGI `453` (`/cgi-bin/micromsg-bin/getopenimresource`) response.
pub fn decode_resource_response(raw: &[u8]) -> Result<OpenImResourceWording> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "OpenIM resource response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, OpenImServiceError { service_code: code });

    let mut corp_name = None;
    if let Some(app_res_bytes) = p::optional_data(&top, 2)? {
        let app_res = p::decode(app_res_bytes)?;
        if let Some(wording_res_bytes) = p::optional_data(&app_res, 2)? {
            let (_, wording) = decode_wording_resource(wording_res_bytes)?;
            corp_name = wording;
        }
    }

    let mut wordings = HashMap::new();
    for field in top.iter().filter(|f| f.number == 4).take(256) {
        if let p::Value::Bytes(bytes) = &field.value {
            if let Ok((Some(id), Some(wording))) = decode_wording_resource(bytes) {
                wordings.insert(id, wording);
            }
        }
    }

    Ok(OpenImResourceWording {
        corp_name,
        wordings,
    })
}

/// Encode a CGI `15031` (`/cgi-bin/micromsg-bin/openimcontactsync`) `ReliableSyncRequest`.
pub fn contact_sync_request(
    state: &AccountState,
    cursor: &[u8],
    message_cursor: &[u8],
    continuation: bool,
) -> Result<Vec<u8>> {
    ensure!(
        cursor.len() <= MAX_CURSOR_BYTES,
        "OpenIM contact cursor exceeds bound"
    );
    ensure!(
        message_cursor.len() <= MAX_CURSOR_BYTES,
        "Message cursor exceeds bound"
    );
    ensure!(
        !cursor.is_empty() || !message_cursor.is_empty(),
        "OpenIM contact sync has no cursor context"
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

/// Decode a CGI `15031` (`/cgi-bin/micromsg-bin/openimcontactsync`) `ReliableSyncResponse`.
pub fn decode_contact_sync_response(raw: &[u8]) -> Result<OpenImSyncPage> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "OpenIM contact sync response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, OpenImServiceError { service_code: code });

    let mut page = OpenImSyncPage::default();
    if let Some(next_cursor) = p::optional_data(&top, 3)? {
        ensure!(
            next_cursor.len() <= MAX_CURSOR_BYTES,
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
                let Some(cmd_id) = optional_u32(&item, 1)? else {
                    continue;
                };
                let Ok(Some(payload)) = p::optional_data(&item, 2) else {
                    continue;
                };
                match cmd_id {
                    400 => {
                        if let Ok(detail) = decode_contact_record(payload) {
                            page.contacts.push(detail);
                        }
                    }
                    402 => {
                        if let Ok(del_fields) = p::decode(payload) {
                            if let Ok(Some(username)) = optional_text(&del_fields, 1, MAX_ID_BYTES)
                            {
                                if identity(&username, "@openim") {
                                    page.deleted.push(username);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(page)
}

/// Encode a legacy CGI `810` (`/cgi-bin/micromsg-bin/openimsync`) `OpenIMSyncRequest`.
pub fn legacy_sync_request(state: &AccountState, selector: u32, cursor: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        cursor.len() <= MAX_CURSOR_BYTES,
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

/// Decode a legacy CGI `810` (`/cgi-bin/micromsg-bin/openimsync`) `OpenIMSyncResponse`.
pub fn decode_legacy_sync_response(raw: &[u8]) -> Result<OpenImSyncPage> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "OpenIM sync response exceeds bound"
    );
    let top = p::decode(raw)?;
    let code = p::base_code(&top)?;
    ensure!(code == 0, OpenImServiceError { service_code: code });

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
            let Some(cmd_id) = optional_u32(&item, 1)? else {
                continue;
            };
            let Ok(Some(buf_bytes)) = p::optional_data(&item, 2) else {
                continue;
            };
            let Ok(payload) = p::unbuffer(buf_bytes) else {
                continue;
            };
            match cmd_id {
                400 => {
                    if let Ok(detail) = decode_contact_record(&payload) {
                        page.contacts.push(detail);
                    }
                }
                402 => {
                    if let Ok(del_fields) = p::decode(&payload) {
                        if let Ok(Some(username)) = optional_text(&del_fields, 1, MAX_ID_BYTES) {
                            if identity(&username, "@openim") {
                                page.deleted.push(username);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    page.has_more = matches!(p::optional(&top, 3)?, Some(p::Value::Varint(v)) if *v != 0);
    if let Some(key_buf) = p::optional_data(&top, 4)? {
        if let Ok(cursor) = p::unbuffer(key_buf) {
            ensure!(
                cursor.len() <= MAX_CURSOR_BYTES,
                "OpenIM sync cursor exceeds bound"
            );
            page.next_cursor = cursor;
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
    fn decodes_contact_detail_resources_and_sync_pages() {
        let custom_json =
            r#"{"items":[{"title":"Department","desc":"Engineering"},{"title":"Role","desc":"Lead"}]}"#
                .as_bytes();
        let custom_msg = p::message(&[p::uint(1, 1), p::bytes(2, custom_json)]).unwrap();
        let contact = p::message(&[
            p::bytes(1, b"123@openim"),
            p::bytes(2, b"Synthetic OpenIM"),
            p::uint(3, 0),
            p::bytes(4, b"Remark"),
            p::bytes(12, &custom_msg),
            p::bytes(14, b"app_123"),
            p::uint(15, 1),
            p::bytes(16, b"w_1"),
            p::bytes(17, b"v2_finder"),
        ])
        .unwrap();
        let resp = p::message(&[p::int32(1, 0), p::bytes(2, &contact)]).unwrap();
        let detail = decode_contact_detail(&resp, "123@openim").unwrap();
        assert_eq!(detail.app_id.as_deref(), Some("app_123"));
        assert_eq!(detail.sex, Some(1));
        assert_eq!(detail.custom_info.len(), 2);
        assert_eq!(detail.custom_info[0].title, "Department");

        let res_req = resource_request("en", "app_123", &["w_1"]).unwrap();
        assert!(!res_req.is_empty());
        let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
        let app_wording =
            p::message(&[p::bytes(1, b"corp"), p::bytes(2, b"Example Corp")]).unwrap();
        let app_res = p::message(&[p::uint(1, 0), p::bytes(2, &app_wording)]).unwrap();
        let item_wording =
            p::message(&[p::bytes(1, b"w_1"), p::bytes(2, b"Example Group")]).unwrap();
        let res_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::bytes(2, &app_res),
            p::bytes(4, &item_wording),
        ])
        .unwrap();
        let wording = decode_resource_response(&res_resp).unwrap();
        assert_eq!(wording.corp_name.as_deref(), Some("Example Corp"));
        assert_eq!(
            wording.wordings.get("w_1").map(String::as_str),
            Some("Example Group")
        );

        let del = p::message(&[p::bytes(1, b"456@openim")]).unwrap();
        let item1 = p::message(&[p::uint(1, 400), p::bytes(2, &contact)]).unwrap();
        let item2 = p::message(&[p::uint(1, 402), p::bytes(2, &del)]).unwrap();
        let stream_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::uint(2, 1),
            p::bytes(3, b"cursor_next"),
            p::bytes(4, &item1),
            p::bytes(4, &item2),
        ])
        .unwrap();
        let page = decode_contact_sync_response(&stream_resp).unwrap();
        assert!(page.has_more);
        assert_eq!(page.next_cursor, b"cursor_next");
        assert_eq!(page.contacts.len(), 1);
        assert_eq!(page.deleted, vec!["456@openim".to_owned()]);

        let cmd1 = p::message(&[p::uint(1, 400), p::bytes(2, &p::buffer(&contact))]).unwrap();
        let cmd_list = p::message(&[p::uint(1, 1), p::bytes(2, &cmd1)]).unwrap();
        let legacy_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::bytes(2, &cmd_list),
            p::uint(3, 0),
            p::bytes(4, &p::buffer(b"legacy_cur")),
        ])
        .unwrap();
        let legacy_page = decode_legacy_sync_response(&legacy_resp).unwrap();
        assert!(!legacy_page.has_more);
        assert_eq!(legacy_page.next_cursor, b"legacy_cur");
        assert_eq!(legacy_page.contacts.len(), 1);
    }
}
