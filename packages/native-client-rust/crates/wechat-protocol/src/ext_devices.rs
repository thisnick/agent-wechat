//! Online external device management and desktop login confirmation codecs.

use crate::client::AccountState;
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `getonlineinfo` (526).
pub const GET_ONLINE_INFO_CGI: u16 = 526;
/// Short-link path for `getonlineinfo`.
pub const GET_ONLINE_INFO_PATH: &str = "/cgi-bin/micromsg-bin/getonlineinfo";
/// CGI number for `getextdeviceinfo` (17692).
pub const GET_EXT_DEVICE_INFO_CGI: u16 = 17692;
/// Short-link path for `getextdeviceinfo`.
pub const GET_EXT_DEVICE_INFO_PATH: &str = "/cgi-bin/micromsg-bin/getextdeviceinfo";
/// CGI number for `logoutwebwx` (281).
pub const LOGOUT_WEB_WX_CGI: u16 = 281;
/// Short-link path for `logoutwebwx`.
pub const LOGOUT_WEB_WX_PATH: &str = "/cgi-bin/micromsg-bin/logoutwebwx";
/// CGI number for `extdevicecontrol` (792).
pub const EXT_DEVICE_CONTROL_CGI: u16 = 792;
/// Short-link path for `extdevicecontrol`.
pub const EXT_DEVICE_CONTROL_PATH: &str = "/cgi-bin/micromsg-bin/extdevicecontrol";
/// CGI number for `extdeviceoplog` (4048).
pub const EXT_DEVICE_OPLOG_CGI: u16 = 4048;
/// Short-link path for `extdeviceoplog`.
pub const EXT_DEVICE_OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/extdeviceoplog";
/// CGI number for `extdeviceloginconfirmget` (971).
pub const EXT_DEVICE_LOGIN_CONFIRM_GET_CGI: u16 = 971;
/// Short-link path for `extdeviceloginconfirmget`.
pub const EXT_DEVICE_LOGIN_CONFIRM_GET_PATH: &str =
    "/cgi-bin/micromsg-bin/extdeviceloginconfirmget";
/// CGI number for `extdeviceloginconfirmok` (972).
pub const EXT_DEVICE_LOGIN_CONFIRM_OK_CGI: u16 = 972;
/// Short-link path for `extdeviceloginconfirmok`.
pub const EXT_DEVICE_LOGIN_CONFIRM_OK_PATH: &str = "/cgi-bin/micromsg-bin/extdeviceloginconfirmok";
/// CGI number for `extdeviceloginconfirmcancel` (973).
pub const EXT_DEVICE_LOGIN_CONFIRM_CANCEL_CGI: u16 = 973;
/// Short-link path for `extdeviceloginconfirmcancel`.
pub const EXT_DEVICE_LOGIN_CONFIRM_CANCEL_PATH: &str =
    "/cgi-bin/micromsg-bin/extdeviceloginconfirmcancel";
/// CGI number for `oplog` (681).
pub const OPLOG_CGI: u16 = 681;
/// Short-link path for `oplog`.
pub const OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/oplog";
/// Oplog command ID for `FunctionSwitch`.
pub const MOD_FUNCTION_SWITCH_CMD_ID: u32 = 23;
/// `FunctionSwitch` ID toggling phone push mute while a desktop session is online.
pub const FUNCTION_SWITCH_ONLINE_PUSH_MUTE: u32 = 18;

#[cfg(test)]
#[path = "ext_devices_tests.rs"]
mod tests;

/// One active linked device entry returned by `getonlineinfo` (CGI 526).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OnlineDeviceEntry {
    /// Device type code reported by the server.
    pub device_type: u32,
    /// Status bitmask (bit 2 indicates locked state).
    pub online_status: u32,
    /// Linked client version integer.
    pub client_version: u32,
    /// Server icon type code.
    pub icon_type: u32,
    /// Resolved display label for the device.
    pub device_name: String,
    /// Descriptive wording or host summary.
    pub wording: String,
    /// Session UUID used for lock/logout/detail requests.
    pub uuid: Option<String>,
    /// Reported host name from wording XML, if present.
    pub device_host_name: Option<String>,
    /// Raw device ID bytes, if present.
    pub device_id: Option<Vec<u8>>,
    /// Per-device capability flag bitmask.
    pub flag: u32,
    /// Sub-type reported by the server.
    pub stype: u32,
    /// Whether the linked device is currently locked.
    pub is_locked: bool,
    /// Whether the UI may expose auto-login toggling (flag bit 11).
    pub show_auto_login: bool,
    /// Whether auto-login is currently enabled (flag bit 12 when shown).
    pub auto_login_enabled: bool,
    /// Banner title derived from summary text or device name.
    pub banner_title: String,
}

/// Decoded response from `getonlineinfo` (CGI 526).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OnlineDevicesReply {
    /// Count of online linked sessions.
    pub online_count: u32,
    /// Parsed linked device entries.
    pub devices: Vec<OnlineDeviceEntry>,
    /// Raw summary XML string, if supplied.
    pub summary_xml: Option<String>,
    /// Response-level capability flag bitmask.
    pub flag: u32,
    /// Extracted plain summary text, if available.
    pub summary_text: Option<String>,
}

/// Detailed linked device record returned by `getextdeviceinfo` (CGI 17692).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtDeviceDetailInfo {
    /// Device display name.
    pub ext_device_name: String,
    /// Device type label.
    pub ext_device_type: String,
    /// Whether the device is currently online.
    pub ext_device_online: bool,
    /// Whether auto-login is enabled for this device.
    pub enable_ext_device_auto_login: bool,
    /// Last login timestamp in Unix seconds.
    pub ext_device_last_login_time: u64,
    /// Reported client version integer.
    pub ext_device_client_version: u32,
    /// Whether this device supports auto-login.
    pub support_ext_device_auto_login: bool,
    /// Unique external device UUID.
    pub ext_device_uuid: String,
    /// Optional descriptive wording.
    pub wording: String,
}

/// Decoded reply from `extdeviceloginconfirmget` / `ok` / `cancel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtDeviceLoginConfirmReply {
    /// Operation name (`get`, `ok`, or `cancel`).
    pub op: String,
    /// Whether the operation succeeded without error or expiration.
    pub ok: bool,
    /// Target device display name.
    pub device_name: String,
    /// Prompt or status title.
    pub title: String,
    /// Prompt or status body text.
    pub content: String,
    /// Optional security warning text.
    pub warning: String,
    /// Primary confirmation button label.
    pub button_ok: String,
    /// Secondary cancel button label.
    pub button_cancel: String,
    /// Optional tip explaining auto-login behavior.
    pub auto_login_tip: String,
    /// Whether a message-sync option should be presented.
    pub need_show_sync_msg_button: bool,
    /// Target desktop client version integer.
    pub login_client_version: u32,
    /// Icon type code.
    pub icon_type: u32,
    /// Whether the login QR challenge has expired.
    pub expired: bool,
    /// Error message when rejected or expired, if any.
    pub error_message: Option<String>,
    /// Optional spam verification URL returned by the server.
    pub spam_verify_url: Option<String>,
}

fn opt_bytes(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    opt_bytes(fields, number)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 * 1024)
        .map(str::to_owned)
}

fn opt_u64(fields: &[p::Field], number: u32) -> Option<u64> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v),
            _ => None,
        })
}

fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    opt_u64(fields, number).map(|v| v as u32)
}

fn repeated_bytes(fields: &[p::Field], number: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::ExternalDevice, p::base_code(fields)?)
}

fn device_type_label(device_type: u32, icon_type: u32, client_version: u32) -> &'static str {
    let ver_hi = client_version >> 24;
    if ver_hi == 0xF2 || matches!(device_type, 14 | 15 | 20) {
        return "Linux Desktop";
    }
    match (device_type, icon_type) {
        (1, _) | (_, 1) => "Windows Desktop",
        (2, _) | (_, 2) => "Mac Desktop",
        (3, _) | (_, 3) => "iPad",
        (4, _) | (_, 4) => "WeChat Web",
        (5, _) | (_, 5) => "Apple Watch",
        (6, _) | (7, _) => "Desktop",
        _ => "Computer",
    }
}

fn extract_xml_tag(xml: &str, tag_name: &str) -> Option<String> {
    if !xml.contains('<') {
        return None;
    }
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 1024,
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()
    .and_then(|doc| {
        doc.descendants()
            .find(|n| n.tag_name().name() == tag_name)
            .and_then(|n| n.text())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

/// Encode a `getonlineinfo` (CGI 526) request payload.
pub fn encode_get_online_info(state: &AccountState, language: &str) -> Result<Vec<u8>> {
    let lang = if language.trim().is_empty() {
        "en"
    } else {
        language.trim()
    };
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, lang.as_bytes()),
        p::uint(3, 0),
    ])
}

/// Decode a `getonlineinfo` (CGI 526) response payload.
pub fn decode_get_online_info(raw: &[u8]) -> Result<OnlineDevicesReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Online info response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let online_count = opt_u32(&f, 2).unwrap_or(0);
    let summary_xml = opt_str(&f, 4);
    let reply_flag = opt_u32(&f, 5).unwrap_or(0);
    let summary_text = summary_xml.as_deref().and_then(|xml| {
        extract_xml_tag(xml, "summary").or_else(|| (!xml.contains('<')).then(|| xml.to_owned()))
    });
    let mut devices = Vec::new();
    for entry in repeated_bytes(&f, 3) {
        let df = p::decode(entry)?;
        let device_type = opt_u32(&df, 1).unwrap_or(0);
        let device_id = opt_bytes(&df, 2)
            .filter(|b| !b.is_empty())
            .map(|b| b.to_vec());
        let wording_xml = opt_str(&df, 3).unwrap_or_default();
        let online_status = opt_u32(&df, 5).unwrap_or(0);
        let client_version = opt_u32(&df, 7).unwrap_or(0);
        let icon_type = opt_u32(&df, 8).unwrap_or(0);
        let flag = opt_u32(&df, 9).unwrap_or(reply_flag);
        let uuid = opt_str(&df, 10);
        let stype = opt_u32(&df, 11).unwrap_or(0);

        let xml_title = extract_xml_tag(&wording_xml, "title");
        let xml_host = extract_xml_tag(&wording_xml, "device_name");
        let xml_summary = extract_xml_tag(&wording_xml, "summary");
        let device_name = xml_title.unwrap_or_else(|| {
            device_type_label(device_type, icon_type, client_version).to_owned()
        });
        let wording = xml_summary
            .clone()
            .or_else(|| xml_host.clone())
            .or_else(|| {
                (!wording_xml.is_empty() && !wording_xml.contains('<')).then(|| wording_xml.clone())
            })
            .unwrap_or_else(|| device_name.clone());

        let is_locked = ((online_status >> 2) & 1) != 0;
        let show_auto_login = ((flag >> 11) & 1) != 0;
        let auto_login_enabled = show_auto_login && (((flag >> 12) & 1) != 0);
        let banner_title = summary_text
            .clone()
            .or(xml_summary)
            .unwrap_or_else(|| format!("Signed in on {device_name}"));

        devices.push(OnlineDeviceEntry {
            device_type,
            online_status,
            client_version,
            icon_type,
            device_name,
            wording,
            uuid,
            device_host_name: xml_host,
            device_id,
            flag,
            stype,
            is_locked,
            show_auto_login,
            auto_login_enabled,
            banner_title,
        });
    }
    Ok(OnlineDevicesReply {
        online_count,
        devices,
        summary_xml,
        flag: reply_flag,
        summary_text,
    })
}

/// Encode a `getextdeviceinfo` (CGI 17692) request payload.
pub fn encode_get_ext_device_info(state: &AccountState, uuid: &str) -> Result<Vec<u8>> {
    let uuid = uuid.trim();
    ensure!(!uuid.is_empty(), "Device UUID must not be empty");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, uuid.as_bytes()),
    ])
}

/// Decode a `getextdeviceinfo` (CGI 17692) response payload.
pub fn decode_get_ext_device_info(raw: &[u8]) -> Result<ExtDeviceDetailInfo> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "External device info exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(ExtDeviceDetailInfo {
        ext_device_name: opt_str(&f, 2).unwrap_or_default(),
        ext_device_type: opt_str(&f, 3).unwrap_or_default(),
        ext_device_online: opt_u32(&f, 4).unwrap_or(0) != 0,
        enable_ext_device_auto_login: opt_u32(&f, 5).unwrap_or(0) != 0,
        ext_device_last_login_time: opt_u64(&f, 6).unwrap_or(0),
        ext_device_client_version: opt_u32(&f, 7).unwrap_or(0),
        support_ext_device_auto_login: opt_u32(&f, 8).unwrap_or(0) != 0,
        ext_device_uuid: opt_str(&f, 9).unwrap_or_default(),
        wording: opt_str(&f, 10).unwrap_or_default(),
    })
}

/// Encode a `logoutwebwx` (CGI 281) request payload.
pub fn encode_logout_ext_device(
    state: &AccountState,
    device_type: u32,
    client_version: u32,
    uuid: Option<&str>,
) -> Result<Vec<u8>> {
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::uint(3, u64::from(device_type)),
        p::uint(4, u64::from(client_version)),
    ];
    if let Some(u) = uuid.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(5, u.as_bytes()));
    }
    p::message(&fields)
}

/// Encode an `extdevicecontrol` (CGI 792) lock/unlock request (note: no `BaseRequest`).
pub fn encode_ext_device_control(
    lock: bool,
    device_type: u32,
    uuid: Option<&str>,
) -> Result<Vec<u8>> {
    let mut fields = vec![
        p::uint(1, if lock { 1 } else { 2 }),
        p::uint(2, u64::from(device_type)),
    ];
    if let Some(u) = uuid.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(3, u.as_bytes()));
    }
    fields.push(p::uint(4, 1));
    p::message(&fields)
}

/// Encode an `extdeviceoplog` (CGI 4048) auto-login toggle request.
pub fn encode_ext_device_oplog(
    state: &AccountState,
    device_id: Option<&[u8]>,
    client_version: u32,
    uuid: Option<&str>,
    enabled: bool,
) -> Result<Vec<u8>> {
    let mut fields = vec![p::bytes(
        1,
        &wire::base_request(&state.device, state.uin, 0)?,
    )];
    if let Some(b) = device_id.filter(|b| !b.is_empty()) {
        fields.push(p::bytes(2, b));
    }
    fields.push(p::uint(3, u64::from(client_version)));
    fields.push(p::uint(4, 1));
    fields.push(p::uint(5, u64::from(enabled)));
    if let Some(u) = uuid.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(6, u.as_bytes()));
    }
    p::message(&fields)
}

/// Encode an `oplog` (CGI 681, cmdId 23, fnId 18) request muting phone push while online.
pub fn encode_online_push_mute_oplog(muted: bool) -> Result<Vec<u8>> {
    let buf = p::message(&[
        p::uint(1, u64::from(FUNCTION_SWITCH_ONLINE_PUSH_MUTE)),
        p::uint(2, if muted { 2 } else { 1 }),
    ])?;
    let item = p::message(&[
        p::uint(1, u64::from(MOD_FUNCTION_SWITCH_CMD_ID)),
        p::bytes(2, &p::buffer(&buf)),
    ])?;
    let list = p::message(&[p::uint(1, 1), p::bytes(2, &item)])?;
    p::message(&[p::bytes(1, &list)])
}

/// Decode a `BaseResponse`-only external device reply.
pub fn decode_ext_device_ok(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "External device response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)
}

/// Decode a CGI 681 (`oplog`) reply for online push mute.
pub fn decode_ext_device_oplog_ok(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Oplog response exceeds limit"
    );
    let fields = p::decode(raw)?;
    if let Some(outer) = opt_u32(&fields, 1).map(|v| v as i32) {
        ServiceRejected::check(Service::ExternalDevice, outer)?;
    }
    if let Some(list_bytes) = opt_bytes(&fields, 2) {
        let list_fields = p::decode(list_bytes)?;
        for f in list_fields.iter().filter(|f| f.number == 2) {
            match &f.value {
                p::Value::Varint(v) => {
                    ServiceRejected::check(Service::ExternalDevice, *v as i32)?;
                }
                p::Value::Bytes(bytes) => {
                    let mut at = 0;
                    while at < bytes.len() {
                        let code = p::read_varint(bytes, &mut at)? as i32;
                        ServiceRejected::check(Service::ExternalDevice, code)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn validate_login_url(login_url: &str) -> Result<&str> {
    let url = login_url.trim();
    ensure!(
        !url.is_empty() && url.len() <= 2048,
        "Invalid login confirmation URL"
    );
    Ok(url)
}

/// Encode an `extdeviceloginconfirmget` (CGI 971) request (no `BaseRequest`).
pub fn encode_ext_device_login_confirm_get(login_url: &str, device_name: &str) -> Result<Vec<u8>> {
    let url = validate_login_url(login_url)?;
    let name = if device_name.trim().is_empty() {
        "Mobile"
    } else {
        device_name.trim()
    };
    p::message(&[p::bytes(1, url.as_bytes()), p::bytes(2, name.as_bytes())])
}

/// Decode an `extdeviceloginconfirmget` (CGI 971) response payload.
pub fn decode_ext_device_login_confirm_get(raw: &[u8]) -> Result<ExtDeviceLoginConfirmReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Login confirmation response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;

    let device_name = opt_str(&f, 5).unwrap_or_default();
    let login_client_version = opt_u32(&f, 6).unwrap_or(0);
    let auto_login_tip = opt_str(&f, 8).unwrap_or_default();
    let need_show_sync_msg_button = opt_u32(&f, 9).unwrap_or(0) != 0;

    if let Some(ok_bytes) = opt_bytes(&f, 2) {
        let okf = p::decode(ok_bytes)?;
        let title = opt_str(&okf, 8).unwrap_or_else(|| {
            if device_name.is_empty() {
                "Confirm Sign-In".to_owned()
            } else {
                format!("Confirm sign-in on {device_name}")
            }
        });
        return Ok(ExtDeviceLoginConfirmReply {
            op: "get".to_owned(),
            ok: true,
            device_name,
            title,
            content: opt_str(&okf, 2).unwrap_or_default(),
            warning: opt_str(&okf, 9).unwrap_or_default(),
            button_ok: opt_str(&okf, 3).unwrap_or_else(|| "Sign In".to_owned()),
            button_cancel: opt_str(&okf, 4).unwrap_or_else(|| "Cancel".to_owned()),
            auto_login_tip,
            need_show_sync_msg_button,
            login_client_version,
            icon_type: opt_u32(&okf, 1).unwrap_or(0),
            expired: false,
            error_message: None,
            spam_verify_url: opt_str(&okf, 11),
        });
    }

    if let Some(err_bytes) = opt_bytes(&f, 3) {
        let ef = p::decode(err_bytes)?;
        let content = opt_str(&ef, 2).unwrap_or_default();
        let title = opt_str(&ef, 3).unwrap_or_else(|| "Unable to Confirm Sign-In".to_owned());
        return Ok(ExtDeviceLoginConfirmReply {
            op: "get".to_owned(),
            ok: false,
            device_name,
            title: title.clone(),
            content: content.clone(),
            warning: String::new(),
            button_ok: opt_str(&ef, 4).unwrap_or_default(),
            button_cancel: String::new(),
            auto_login_tip,
            need_show_sync_msg_button: false,
            login_client_version,
            icon_type: opt_u32(&ef, 1).unwrap_or(0),
            expired: false,
            error_message: Some(if content.is_empty() { title } else { content }),
            spam_verify_url: None,
        });
    }

    let expired = opt_bytes(&f, 4).is_some();
    Ok(ExtDeviceLoginConfirmReply {
        op: "get".to_owned(),
        ok: !expired,
        device_name,
        title: if expired {
            "QR Code Expired".to_owned()
        } else {
            "Confirm Sign-In".to_owned()
        },
        content: if expired {
            "The desktop login QR code has expired. Refresh and try again.".to_owned()
        } else {
            String::new()
        },
        warning: String::new(),
        button_ok: "Sign In".to_owned(),
        button_cancel: "Cancel".to_owned(),
        auto_login_tip,
        need_show_sync_msg_button,
        login_client_version,
        icon_type: 0,
        expired,
        error_message: expired.then(|| "QR code expired".to_owned()),
        spam_verify_url: None,
    })
}

/// Encode an `extdeviceloginconfirmok` (CGI 972) request (no `BaseRequest`).
pub fn encode_ext_device_login_confirm_ok(
    login_url: &str,
    sync_msg: bool,
    enable_auto_login: bool,
) -> Result<Vec<u8>> {
    let url = validate_login_url(login_url)?;
    p::message(&[
        p::bytes(1, url.as_bytes()),
        p::uint(4, u64::from(sync_msg)),
        p::uint(5, 0),
        p::uint(7, u64::from(enable_auto_login)),
        p::uint(8, u64::from(sync_msg)),
    ])
}

/// Encode an `extdeviceloginconfirmcancel` (CGI 973) request (no `BaseRequest`).
pub fn encode_ext_device_login_confirm_cancel(login_url: &str) -> Result<Vec<u8>> {
    let url = validate_login_url(login_url)?;
    p::message(&[p::bytes(1, url.as_bytes())])
}
