//! Official Account custom menu click (`clickcommand`, CGI 359) and read-only
//! subscribe-message settings (`subscribemsg`, CGI 2920) codecs.
//!
//! Only Linux-verified read-only `subscribemsg` actions (`Settings = 2`,
//! `UiList = 3`, `BatchSync = 5`) are supported here; write toggles are
//! intentionally omitted until proven end-to-end.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, ContactRpc, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for Official Account custom menu clicks (`clickcommand`).
pub const CLICK_COMMAND_CGI: u16 = 359;
/// Short-link path for Official Account custom menu clicks (`clickcommand`).
pub const CLICK_COMMAND_PATH: &str = "/cgi-bin/micromsg-bin/clickcommand";
/// CGI number for Official Account subscribe-message queries (`subscribemsg`).
pub const SUBSCRIBE_MSG_CGI: u16 = 2920;
/// Short-link path for Official Account subscribe-message queries (`subscribemsg`).
pub const SUBSCRIBE_MSG_PATH: &str = "/cgi-bin/mmbiz-bin/bizattr/subscribemsg";

const MAX_BIZ_USERNAME_BYTES: usize = 256;
const MAX_MENU_KEY_BYTES: usize = 1024;
const MAX_SUBSCRIBE_ITEMS: usize = 128;

/// Read-only `actionType` values used by the Linux client for `subscribemsg` (CGI 2920).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscribeMsgReadAction {
    /// Query one Official Account's subscribe-message settings (`actionType = 2`).
    #[default]
    Settings = 2,
    /// Query the UI list representation for one Official Account (`actionType = 3`).
    UiList = 3,
    /// Batch-sync query for subscribe-message settings (`actionType = 5`).
    BatchSync = 5,
}

impl SubscribeMsgReadAction {
    /// Wire integer value encoded into `SubscribeMsgReq` field 3.
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// One subscribe-message notification template returned by `subscribemsg` (CGI 2920).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeMsgItem {
    /// Server-assigned template identifier (`field 1`).
    pub template_id: String,
    /// Human-readable template title (`field 4`).
    pub title: String,
    /// Raw server setting status code (`field 6`).
    pub setting_status: u32,
    /// True when notifications for this template are enabled (`field 8 != 0`).
    pub is_open: bool,
    /// True when this template is banned (`field 9 != 0`).
    pub is_ban: bool,
}

/// Decoded read-only reply from `subscribemsg` (CGI 2920).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeMsgReply {
    /// Master subscribe-message open state from wire field 11 (`f11 != 0`).
    pub is_open: bool,
    /// Localized wording returned by WeChat (`field 3`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wording: Option<String>,
    /// Official Account display name returned in the reply (`field 4`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    /// Official Account icon URL returned in the reply (`field 5`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_icon_url: Option<String>,
    /// Raw notify switch status (`field 22`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_switch_status: Option<u32>,
    /// Authorized subscribe-message templates for this account (`repeated field 2`).
    pub items: Vec<SubscribeMsgItem>,
}

fn validate_biz_username(username: &str) -> Result<&str> {
    ensure!(
        !username.is_empty()
            && username.len() <= MAX_BIZ_USERNAME_BYTES
            && !username.contains('@')
            && !username.chars().any(char::is_whitespace)
            && !username.chars().any(char::is_control),
        "Invalid Official Account username"
    );
    Ok(username)
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn opt_utf8(
    fields: &[p::Field],
    number: u32,
    max: usize,
    allow_newlines: bool,
) -> Result<Option<String>> {
    let Some(bytes) = p::optional_data(fields, number)? else {
        return Ok(None);
    };
    if bytes.is_empty() || bytes.len() > max {
        return Ok(None);
    }
    Ok(std::str::from_utf8(bytes)
        .ok()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_control() && !(allow_newlines && matches!(c, '\n' | '\r' | '\t')))
        })
        .map(str::to_owned))
}

fn opt_u32(fields: &[p::Field], number: u32) -> Result<Option<u32>> {
    let Some(_) = p::optional(fields, number)? else {
        return Ok(None);
    };
    let raw = p::scalar(fields, number)?;
    Ok(u32::try_from(raw).ok())
}

/// Build an Official Account custom menu click RPC (`clickcommand`, CGI 359).
///
/// Encodes the Linux `#bizmenu#<info>...</info>` payload with XML-escaped `key`
/// and `clickType = 1`, `scene = 1`.
pub fn click_official_account_menu_request(
    state: &AccountState,
    biz_username: &str,
    button_id: u32,
    key: &str,
) -> Result<ContactRpc> {
    let user = validate_biz_username(biz_username)?;
    let trimmed_key = key.trim();
    ensure!(
        !trimmed_key.is_empty()
            && trimmed_key.len() <= MAX_MENU_KEY_BYTES
            && !trimmed_key.chars().any(char::is_control),
        "Invalid Official Account menu key"
    );
    let click_info = format!(
        "#bizmenu#<info><id>{button_id}</id><key>{}</key><status>0</status><content></content></info>",
        xml_escape(trimmed_key)
    );
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let body = p::message(&[
        p::bytes(1, &base),
        p::uint(2, 1),
        p::bytes(3, click_info.as_bytes()),
        p::bytes(4, user.as_bytes()),
        p::uint(7, 1),
    ])?;
    Ok(ContactRpc {
        cgi: CLICK_COMMAND_CGI,
        path: CLICK_COMMAND_PATH.into(),
        body,
    })
}

/// Decode a `ClickCommandResponse` (CGI 359), validating `BaseResponse.Ret`
/// against the `Service::Biz` boundary (preserving session rejection on `-13`)
/// and mapping malformed wire bytes to [`super::BizReplyInvalid`].
pub fn decode_click_official_account_menu(reply: &[u8]) -> Result<()> {
    decode_click_inner(reply).map_err(|error| {
        if ServiceRejected::find(&error).is_some() {
            error
        } else {
            anyhow::Error::new(super::BizReplyInvalid)
        }
    })
}

fn decode_click_inner(reply: &[u8]) -> Result<()> {
    ensure!(
        reply.len() <= MAX_MESSAGE_BYTES,
        "Click command reply too large"
    );
    let fields = p::decode(reply)?;
    ServiceRejected::check(Service::Biz, p::base_code(&fields)?)
}

/// Encode a read-only `SubscribeMsgReq` (CGI 2920) body for one Official Account.
pub fn encode_official_account_notices_request(
    state: &AccountState,
    biz_username: &str,
    action: SubscribeMsgReadAction,
) -> Result<Vec<u8>> {
    let user = validate_biz_username(biz_username)?;
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, user.as_bytes()),
        p::uint(3, u64::from(action.as_u32())),
    ])
}

/// Decode a read-only `SubscribeMsgResp` (CGI 2920) reply.
///
/// Reads the master open switch from wire field 11 (`f11 != 0`), wording from
/// field 3, account metadata from fields 4/5, and bounded template items from
/// repeated field 2. Non-zero service status stays [`ServiceRejected`]; wire
/// decode failures map to [`super::BizReplyInvalid`].
pub fn decode_official_account_notices_reply(reply: &[u8]) -> Result<SubscribeMsgReply> {
    decode_notices_inner(reply).map_err(|error| {
        if ServiceRejected::find(&error).is_some() {
            error
        } else {
            anyhow::Error::new(super::BizReplyInvalid)
        }
    })
}

fn decode_notices_inner(reply: &[u8]) -> Result<SubscribeMsgReply> {
    ensure!(
        reply.len() <= MAX_MESSAGE_BYTES,
        "Subscribe message reply too large"
    );
    let fields = p::decode(reply)?;
    ServiceRejected::check(Service::Biz, p::base_code(&fields)?)?;
    let is_open = opt_u32(&fields, 11)?.unwrap_or(0) != 0;
    let wording = opt_utf8(&fields, 3, 2048, true)?;
    let account_name = opt_utf8(&fields, 4, 256, false)?;
    let account_icon_url = opt_utf8(&fields, 5, 4096, false)?;
    let notify_switch_status = opt_u32(&fields, 22)?;
    let mut items = Vec::new();
    for field in fields.iter().filter(|f| f.number == 2) {
        if items.len() >= MAX_SUBSCRIBE_ITEMS {
            break;
        }
        let p::Value::Bytes(raw_item) = &field.value else {
            continue;
        };
        let Ok(entry) = p::decode(raw_item) else {
            continue;
        };
        let template_id = opt_utf8(&entry, 1, 256, false)?.unwrap_or_default();
        let title = opt_utf8(&entry, 4, 512, false)?.unwrap_or_default();
        if template_id.is_empty() && title.is_empty() {
            continue;
        }
        items.push(SubscribeMsgItem {
            template_id,
            title,
            setting_status: opt_u32(&entry, 6)?.unwrap_or(0),
            is_open: opt_u32(&entry, 8)?.unwrap_or(0) != 0,
            is_ban: opt_u32(&entry, 9)?.unwrap_or(0) != 0,
        });
    }
    Ok(SubscribeMsgReply {
        is_open,
        wording,
        account_name,
        account_icon_url,
        notify_switch_status,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> AccountState {
        super::super::tests::test_state()
    }

    #[test]
    fn menu_click_encodes_bizmenu_prefix_and_xml_escapes_key() {
        let rpc = click_official_account_menu_request(
            &test_state(),
            "gh_synthetic_oa",
            101,
            "rselfmenu_0_1&<\"'>",
        )
        .unwrap();
        assert_eq!(rpc.cgi, 359);
        assert_eq!(rpc.path, "/cgi-bin/micromsg-bin/clickcommand");
        crate::client::contact_requests::validate_contact_rpc(&rpc).unwrap();
        let mut bad_path = rpc.clone();
        bad_path.path = "/cgi-bin/micromsg-bin/other".into();
        assert!(crate::client::contact_requests::validate_contact_rpc(&bad_path).is_err());
        let fields = p::decode(&rpc.body).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
        assert_eq!(p::scalar(&fields, 7).unwrap(), 1);
        assert_eq!(
            std::str::from_utf8(p::optional_data(&fields, 4).unwrap().unwrap()).unwrap(),
            "gh_synthetic_oa"
        );
        let click_info =
            std::str::from_utf8(p::optional_data(&fields, 3).unwrap().unwrap()).unwrap();
        assert_eq!(
            click_info,
            "#bizmenu#<info><id>101</id><key>rselfmenu_0_1&amp;&lt;&quot;&apos;&gt;</key><status>0</status><content></content></info>"
        );

        // Rejects @-domain usernames, surrounding whitespace, and control characters in key.
        assert!(
            click_official_account_menu_request(&test_state(), "room@chatroom", 1, "k").is_err()
        );
        assert!(
            click_official_account_menu_request(&test_state(), " gh_synthetic_oa ", 1, "k")
                .is_err()
        );
        assert!(
            click_official_account_menu_request(&test_state(), "gh_valid", 1, "bad\nkey").is_err()
        );
    }

    #[test]
    fn decodes_independent_click_command_wire_bytes_and_session_rejection() {
        // Hand-encoded protobuf (not produced by our encoder):
        // f1 (BaseResponse) = 0a 02 08 00 (Ret = 0)
        let ok_wire = [0x0au8, 0x02, 0x08, 0x00];
        decode_click_official_account_menu(&ok_wire).unwrap();

        // Hand-encoded BaseResponse with Ret = -13 (two's-complement 10-byte int32 varint):
        // -13i64 as u64 varint = f3 ff ff ff ff ff ff ff ff 01
        let auth_wire = [
            0x0au8, 0x0b, 0x08, 0xf3, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        let err = decode_click_official_account_menu(&auth_wire).unwrap_err();
        let rejected = ServiceRejected::find(&err).expect("ServiceRejected");
        assert_eq!(rejected.service, Service::Biz);
        assert_eq!(rejected.code, -13);
        assert!(rejected.is_session_rejected());
    }

    #[test]
    fn subscribemsg_encodes_read_actions_and_decodes_independent_wire_from_f11() {
        let req = encode_official_account_notices_request(
            &test_state(),
            "gh_synthetic_oa",
            SubscribeMsgReadAction::Settings,
        )
        .unwrap();
        let fields = p::decode(&req).unwrap();
        assert_eq!(
            std::str::from_utf8(p::optional_data(&fields, 2).unwrap().unwrap()).unwrap(),
            "gh_synthetic_oa"
        );
        assert_eq!(p::scalar(&fields, 3).unwrap(), 2);

        // Hand-encoded SubscribeMsgResp (not produced by our encoder):
        //   f1 (BaseResponse): 0a 02 08 00 (Ret = 0)
        //   f2 (item):         12 13 (19 bytes) [f1="tpl1", f4="Alert", f6=1, f8=1, f9=0]
        //   f3 (wording):      1a 04 "Note" (4e 6f 74 65)
        //   f4 (accountName):  22 04 "Demo" (44 65 6d 6f)
        //   f5 (iconUrl):      2a 0b "https://a/b" (11 bytes)
        //   f9 = 0 (48 00)     -- intentionally 0 to verify decoder reads f11, NOT f9
        //   f11 = 1 (58 01)    -- master is_open = true
        //   f22 = 2 (b0 01 02) -- notify_switch_status = 2
        let wire: &[u8] = &[
            0x0a, 0x02, 0x08, 0x00, // f1 BaseResponse Ret=0
            0x12, 0x13, // f2 item (19 bytes)
            0x0a, 0x04, b't', b'p', b'l', b'1', // item.f1 template_id
            0x22, 0x05, b'A', b'l', b'e', b'r', b't', // item.f4 title
            0x30, 0x01, // item.f6 setting_status=1
            0x40, 0x01, // item.f8 is_open=1
            0x48, 0x00, // item.f9 is_ban=0
            0x1a, 0x04, b'N', b'o', b't', b'e', // f3 wording
            0x22, 0x04, b'D', b'e', b'm', b'o', // f4 account_name
            0x2a, 0x0b, b'h', b't', b't', b'p', b's', b':', b'/', b'/', b'a', b'/',
            b'b', // f5 icon
            0x48, 0x00, // f9 = 0 (must not override f11)
            0x58, 0x01, // f11 = 1 (is_open = true)
            0xb0, 0x01, 0x02, // f22 = 2 (notify_switch_status)
        ];
        let decoded = decode_official_account_notices_reply(wire).unwrap();
        assert!(decoded.is_open);
        assert_eq!(decoded.wording.as_deref(), Some("Note"));
        assert_eq!(decoded.account_name.as_deref(), Some("Demo"));
        assert_eq!(decoded.account_icon_url.as_deref(), Some("https://a/b"));
        assert_eq!(decoded.notify_switch_status, Some(2));
        assert_eq!(decoded.items.len(), 1);
        assert_eq!(decoded.items[0].template_id, "tpl1");
        assert_eq!(decoded.items[0].title, "Alert");
        assert_eq!(decoded.items[0].setting_status, 1);
        assert!(decoded.items[0].is_open);
        assert!(!decoded.items[0].is_ban);

        // When f11 = 0 even if f9 = 1, is_open is false.
        let closed_wire: &[u8] = &[0x0a, 0x02, 0x08, 0x00, 0x48, 0x01, 0x58, 0x00];
        let closed = decode_official_account_notices_reply(closed_wire).unwrap();
        assert!(!closed.is_open);

        // Malformed wire bytes map to BizReplyInvalid on both decoders.
        let malformed: &[u8] = &[0xff, 0xff, 0xff];
        assert!(decode_click_official_account_menu(malformed)
            .unwrap_err()
            .downcast_ref::<super::super::BizReplyInvalid>()
            .is_some());
        assert!(decode_official_account_notices_reply(malformed)
            .unwrap_err()
            .downcast_ref::<super::super::BizReplyInvalid>()
            .is_some());
    }
}
