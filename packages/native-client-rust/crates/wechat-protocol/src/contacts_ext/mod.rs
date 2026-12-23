//! Extended contact protocol codecs: remark card images, privacy/display oplogs,
//! `generalset`, mobile contact matching, and radar friend search.
//!
//! Contact privacy mask updates (`batchmodcontacttype`, CGI 3990) already live in
//! [`crate::contact_privacy`].

use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use anyhow::{ensure, Result};

mod discovery;
mod remark_privacy;

#[cfg(test)]
mod tests;

pub use discovery::{
    decode_get_mfriend_response, decode_list_mfriend_response, decode_radar_search_response,
    decode_upload_mcontact_response, encode_get_mfriend_request, encode_list_mfriend_request,
    encode_radar_search_request, encode_upload_mcontact_request, normalize_mobile_entries,
    MobileContactsReply, MobileFriendSummary, RadarMemberSummary, RadarSearchReply,
    GET_MFRIEND_CGI, GET_MFRIEND_PATH, LIST_MFRIEND_CGI, LIST_MFRIEND_PATH, RADAR_SEARCH_CGI,
    RADAR_SEARCH_PATH, UPLOAD_MCONTACT_CGI, UPLOAD_MCONTACT_PATH,
};
pub use remark_privacy::{
    decode_delete_card_img_response, decode_general_set_response, decode_upload_card_img_response,
    encode_delete_card_img_request, encode_general_set_request, encode_oplog_description,
    encode_oplog_discovery_ctrl, encode_oplog_disturb_setting, encode_oplog_function_switch,
    encode_oplog_phone_num_list, encode_oplog_plugin_install, encode_oplog_sns_blacklist,
    encode_oplog_sns_not_interest, encode_oplog_sns_user_info, encode_oplog_social_blacklist,
    encode_upload_card_img_request, resolve_privacy_function_switches, DELETE_CARD_IMG_CGI,
    DELETE_CARD_IMG_PATH, GENERAL_SET_CGI, GENERAL_SET_PATH, MOD_DESCRIPTION_CMD_ID,
    MOD_DISCOVERY_CTRL_CMD_ID, MOD_DISTURB_SETTING_CMD_ID, MOD_FUNCTION_SWITCH_CMD_ID,
    MOD_PHONE_NUM_LIST_CMD_ID, MOD_PLUGIN_INSTALL_CMD_ID, MOD_SNS_BLACKLIST_CMD_ID,
    MOD_SNS_NOT_INTEREST_CMD_ID, MOD_SNS_USER_INFO_CMD_ID, MOD_SOCIAL_BLACKLIST_CMD_ID,
    UPLOAD_CARD_IMG_CGI, UPLOAD_CARD_IMG_PATH,
};

/// CGI number for `oplog`.
pub const OPLOG_CGI: u16 = 681;
/// Short-link path for `oplog`.
pub const OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/oplog";

/// Wrap one `(cmd_id, payload)` pair in an `OplogRequest` envelope (CGI 681).
pub fn encode_single_oplog_request(cmd_id: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let item = p::message(&[
        p::uint(1, u64::from(cmd_id)),
        p::bytes(2, &p::buffer(payload)),
    ])?;
    let list = p::message(&[p::uint(1, 1), p::bytes(2, &item)])?;
    p::message(&[p::bytes(1, &list)])
}

/// Decode the top-level return code from an `OplogResponse` (CGI 681).
pub fn decode_single_oplog_response(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "Contact oplog reply too large"
    );
    let fields = p::decode(raw)?;
    let code = p::scalar(&fields, 1)? as u32 as i32;
    ServiceRejected::check(Service::Contact, code)
}

pub(crate) fn opt_str(fields: &[p::Field], tag: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, tag)?
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned))
}

pub(crate) fn opt_u64(fields: &[p::Field], tag: u32) -> Result<Option<u64>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

pub(crate) fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

pub(crate) fn check_contact_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::Contact, p::base_code(fields)?)
}
