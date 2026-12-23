//! Contact remark card images (575/576), `generalset` (177), privacy function switches,
//! and oplog payload builders (cmdIds 23, 31, 39, 51, 52, 54, 60, 65, 72, 75).

use super::{check_contact_base, opt_str};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};

/// CGI number for `uploadcardimg`.
pub const UPLOAD_CARD_IMG_CGI: u16 = 575;
/// Short-link path for `uploadcardimg`.
pub const UPLOAD_CARD_IMG_PATH: &str = "/cgi-bin/micromsg-bin/uploadcardimg";

/// CGI number for `deletecardimg`.
pub const DELETE_CARD_IMG_CGI: u16 = 576;
/// Short-link path for `deletecardimg`.
pub const DELETE_CARD_IMG_PATH: &str = "/cgi-bin/micromsg-bin/deletecardimg";

/// CGI number for `generalset`.
pub const GENERAL_SET_CGI: u16 = 177;
/// Short-link path for `generalset`.
pub const GENERAL_SET_PATH: &str = "/cgi-bin/micromsg-bin/generalset";

/// Oplog cmdId for `FunctionSwitch`.
pub const MOD_FUNCTION_SWITCH_CMD_ID: u32 = 23;
/// Oplog cmdId for `ModDisturbSetting`.
pub const MOD_DISTURB_SETTING_CMD_ID: u32 = 31;
/// Oplog cmdId for `ModPluginInstall`.
pub const MOD_PLUGIN_INSTALL_CMD_ID: u32 = 39;
/// Oplog cmdId for `ModSnsUserInfo`.
pub const MOD_SNS_USER_INFO_CMD_ID: u32 = 51;
/// Oplog cmdId for `ModSnsBlacklist`.
pub const MOD_SNS_BLACKLIST_CMD_ID: u32 = 52;
/// Oplog cmdId for `ModDescription`.
pub const MOD_DESCRIPTION_CMD_ID: u32 = 54;
/// Oplog cmdId for `ModPhoneNumList`.
pub const MOD_PHONE_NUM_LIST_CMD_ID: u32 = 60;
/// Oplog cmdId for `ModSnsNotInterest`.
pub const MOD_SNS_NOT_INTEREST_CMD_ID: u32 = 65;
/// Oplog cmdId for `ModSocialBlacklist`.
pub const MOD_SOCIAL_BLACKLIST_CMD_ID: u32 = 72;
/// Oplog cmdId for `ModDiscoveryCtrl`.
pub const MOD_DISCOVERY_CTRL_CMD_ID: u32 = 75;

/// Resolve `FunctionSwitch` (oplog cmdId 23) `(function_id, switch_value)` pairs for
/// privacy, add-me-way, and Discover-tab entrance toggles.
///
/// Switch value `1` sets the bit and `2` clears the bit.
pub fn resolve_privacy_function_switches(
    op: &str,
    enabled: bool,
    function_id: u32,
) -> Option<Vec<(u32, u64)>> {
    let direct = if enabled { 1u64 } else { 2u64 };
    let inverted = if enabled { 2u64 } else { 1u64 };
    match op {
        "need_verify_friend" => Some(vec![(4, direct)]),
        "find_by_wechat_id" => Some(vec![(25, inverted)]),
        "find_by_phone" => Some(vec![(8, inverted)]),
        "find_by_qq" => Some(vec![(2, inverted), (3, inverted)]),
        "add_by_group" => Some(vec![(38, inverted)]),
        "add_by_qrcode" => Some(vec![(39, inverted)]),
        "add_by_card" => Some(vec![(40, inverted)]),
        "add_by_other" => Some(vec![(105, inverted)]),
        "recommend_phone_contacts" => Some(vec![(7, inverted)]),
        "discover_scan" => Some(vec![(43, direct)]),
        "discover_search" => Some(vec![(44, direct)]),
        "discover_appbrand" => Some(vec![(47, direct)]),
        "discover_wesee" => Some(vec![(49, direct)]),
        "discover_finder" => Some(vec![(50, direct)]),
        "discover_finder_live" => Some(vec![(55, direct)]),
        "function_switch" => Some(vec![(function_id, direct)]),
        _ => None,
    }
}

/// Encode one chunk of `UploadCardImgRequest` (`uploadcardimg`, CGI 575) using a
/// caller-supplied `client_id` so encoding remains sans-I/O.
pub fn encode_upload_card_img_request(
    state: &AccountState,
    username: &str,
    client_id: &str,
    total_len: usize,
    start_pos: usize,
    chunk: &[u8],
) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    ensure!(!client_id.trim().is_empty(), "Client ID must not be empty");
    ensure!(!chunk.is_empty(), "Image chunk must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, client_id.trim().as_bytes()),
        p::uint(3, total_len as u64),
        p::uint(4, start_pos as u64),
        p::uint(5, chunk.len() as u64),
        p::bytes(6, &p::buffer(chunk)),
        p::bytes(7, uname.as_bytes()),
    ])
}

/// Decode `UploadCardImgResponse` (`uploadcardimg`, CGI 575), returning `card_img_url`.
pub fn decode_upload_card_img_response(raw: &[u8]) -> Result<Option<String>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)?;
    Ok(opt_str(&fields, 5)?.filter(|s| !s.is_empty()))
}

/// Encode `DeleteCardImgRequest` (`deletecardimg`, CGI 576).
pub fn encode_delete_card_img_request(state: &AccountState, username: &str) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, uname.as_bytes())])
}

/// Decode `DeleteCardImgResponse` (`deletecardimg`, CGI 576).
pub fn decode_delete_card_img_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)
}

/// Encode `GeneralSetRequest` (`generalset`, CGI 177).
pub fn encode_general_set_request(
    state: &AccountState,
    set_type: u32,
    set_value: &str,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(set_type)),
        p::bytes(3, set_value.as_bytes()),
    ])
}

/// Decode `GeneralSetResponse` (`generalset`, CGI 177).
pub fn decode_general_set_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)
}

/// Build an oplog cmdId `23` (`FunctionSwitch`) payload.
pub fn encode_oplog_function_switch(function_id: u32, switch_value: u64) -> Result<Vec<u8>> {
    ensure!(function_id > 0, "Function switch ID must be positive");
    p::message(&[p::uint(1, u64::from(function_id)), p::uint(2, switch_value)])
}

/// Build an oplog cmdId `31` (`ModDisturbSetting`) payload.
pub fn encode_oplog_disturb_setting(
    enabled: bool,
    begin_min: u32,
    end_min: u32,
) -> Result<Vec<u8>> {
    let span = p::message(&[
        p::uint(1, u64::from(begin_min)),
        p::uint(2, u64::from(end_min)),
    ])?;
    let ds = p::message(&[
        p::uint(1, u64::from(enabled)),
        p::bytes(2, &span),
        p::uint(3, 0),
    ])?;
    p::message(&[p::bytes(1, &ds)])
}

/// Build an oplog cmdId `39` (`ModPluginInstall`) payload.
pub fn encode_oplog_plugin_install(plugin_bit: u64, installed: bool) -> Result<Vec<u8>> {
    let is_uninstall = u64::from(!installed);
    p::message(&[p::uint(1, plugin_bit), p::uint(2, is_uninstall)])
}

/// Build an oplog cmdId `51` (`ModSnsUserInfo`) payload for recent-post visibility windows.
pub fn encode_oplog_sns_user_info(
    sns_flag: u32,
    sns_bgimg_id: &str,
    sns_bgobject_id: u64,
    sns_flag_ex: u32,
    recent_hours: u32,
) -> Result<Vec<u8>> {
    ensure!(
        matches!(recent_hours, 0 | 72 | 720 | 4320),
        "Recent visibility window must be 0, 72, 720, or 4320 hours"
    );
    let new_flag_ex = if recent_hours > 0 {
        sns_flag_ex | 0x200
    } else {
        sns_flag_ex & !0x200
    };
    let mut fields = vec![p::uint(1, u64::from(sns_flag))];
    let bg = sns_bgimg_id.trim();
    if !bg.is_empty() {
        fields.push(p::bytes(2, bg.as_bytes()));
    }
    if sns_bgobject_id != 0 {
        fields.push(p::uint(3, sns_bgobject_id));
    }
    fields.push(p::uint(4, u64::from(new_flag_ex)));
    fields.push(p::uint(5, u64::from(recent_hours)));
    p::message(&fields)
}

/// Build an oplog cmdId `52` (`ModSnsBlacklist`) payload.
pub fn encode_oplog_sns_blacklist(username: &str, enabled: bool) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    p::message(&[
        p::bytes(1, uname.as_bytes()),
        p::uint(2, if enabled { 1 } else { 2 }),
    ])
}

/// Build an oplog cmdId `54` (`ModDescription`) payload.
pub fn encode_oplog_description(username: &str, description: &str) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    p::message(&[
        p::bytes(1, uname.as_bytes()),
        p::bytes(2, description.trim().as_bytes()),
    ])
}

/// Build an oplog cmdId `60` (`ModPhoneNumList`) payload.
pub fn encode_oplog_phone_num_list(username: &str, phones: &[String]) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    let mut list_fields = vec![p::uint(1, phones.len() as u64)];
    for phone in phones {
        let item = p::message(&[p::bytes(1, phone.trim().as_bytes())])?;
        list_fields.push(p::bytes(2, &item));
    }
    let info = p::message(&list_fields)?;
    p::message(&[p::bytes(1, uname.as_bytes()), p::bytes(2, &info)])
}

/// Build an oplog cmdId `65` (`ModSnsNotInterest`) payload.
pub fn encode_oplog_sns_not_interest(username: &str, enabled: bool) -> Result<Vec<u8>> {
    encode_oplog_sns_blacklist(username, enabled)
}

/// Build an oplog cmdId `72` (`ModSocialBlacklist`) payload.
pub fn encode_oplog_social_blacklist(username: &str, enabled: bool) -> Result<Vec<u8>> {
    encode_oplog_sns_blacklist(username, enabled)
}

/// Build an oplog cmdId `75` (`ModDiscoveryCtrl`) payload.
pub fn encode_oplog_discovery_ctrl(mask: u64, flag_value: u64) -> Result<Vec<u8>> {
    p::message(&[p::uint(1, mask), p::uint(2, flag_value)])
}
