//! Mobile contact matching (133/142/431) and radar friend search (425) codecs.

use super::{check_contact_base, opt_str, opt_u64, repeated_bytes};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `uploadmcontact`.
pub const UPLOAD_MCONTACT_CGI: u16 = 133;
/// Short-link path for `uploadmcontact`.
pub const UPLOAD_MCONTACT_PATH: &str = "/cgi-bin/micromsg-bin/uploadmcontact";

/// CGI number for `getmfriend`.
pub const GET_MFRIEND_CGI: u16 = 142;
/// Short-link path for `getmfriend`.
pub const GET_MFRIEND_PATH: &str = "/cgi-bin/micromsg-bin/getmfriend";

/// CGI number for `listmfriend`.
pub const LIST_MFRIEND_CGI: u16 = 431;
/// Short-link path for `listmfriend`.
pub const LIST_MFRIEND_PATH: &str = "/cgi-bin/micromsg-bin/listmfriend";

/// CGI number for `mmradarsearch`.
pub const RADAR_SEARCH_CGI: u16 = 425;
/// Short-link path for `mmradarsearch`.
pub const RADAR_SEARCH_PATH: &str = "/cgi-bin/micromsg-bin/mmradarsearch";

/// One nearby peer entry returned by `mmradarsearch` (CGI 425).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RadarMemberSummary {
    /// Peer username, if exposed.
    pub username: String,
    /// Approximate distance reported by the server.
    pub distance: u32,
    /// Display nickname.
    pub nickname: String,
    /// Small avatar URL.
    pub small_img_url: String,
    /// Encoded username handle.
    pub encode_username: String,
    /// Anti-spam ticket for follow-up friend requests.
    pub antispam_ticket: String,
}

/// Decoded reply from `mmradarsearch` (CGI 425).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RadarSearchReply {
    /// Optional session ticket echoed by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// Echoed operation code.
    pub op_code: u32,
    /// Matching nearby peers.
    #[serde(default)]
    pub members: Vec<RadarMemberSummary>,
}

/// One matched address-book contact returned by `getmfriend` (142) or `listmfriend` (431).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MobileFriendSummary {
    /// Contact username.
    pub username: String,
    /// Display nickname.
    pub nickname: String,
    /// Lowercase hex MD5 digest of the matched mobile number.
    pub mobile_md5: String,
    /// Public alias / WeChat ID.
    pub alias: String,
    /// Contact signature text.
    pub signature: String,
    /// Large avatar URL.
    pub big_head_img_url: String,
    /// Small avatar URL.
    pub small_head_img_url: String,
    /// Anti-spam ticket for follow-up friend requests.
    pub antispam_ticket: String,
}

/// Decoded reply from `getmfriend` (CGI 142) or `listmfriend` (CGI 431).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MobileContactsReply {
    /// Incremental MD5 cursor returned by `getmfriend`, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    /// Matched mobile contacts.
    #[serde(default)]
    pub friends: Vec<MobileFriendSummary>,
}

fn float_field(tag: u32, value: f32) -> Vec<u8> {
    let mut out = p::varint((u64::from(tag) << 3) | 5);
    out.extend_from_slice(&value.to_le_bytes());
    out
}

/// Normalize mobile numbers or pre-hashed 32-hex MD5 strings into lowercase MD5 digests.
///
/// Strips non-digits and a leading `"86"` prefix on 13-digit mainland numbers, drops entries
/// shorter than 7 digits, and caps the output at 500 entries.
pub fn normalize_mobile_entries(inputs: &[String]) -> Vec<String> {
    inputs
        .iter()
        .filter_map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            if trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(trimmed.to_ascii_lowercase());
            }
            let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
            let stripped = digits
                .strip_prefix("86")
                .filter(|s| s.len() == 11)
                .unwrap_or(&digits);
            if stripped.len() < 7 {
                return None;
            }
            Some(hex::encode(crate::crypto::md5(stripped.as_bytes())))
        })
        .take(500)
        .collect()
}

/// Encode `UploadMContactRequest` (`uploadmcontact`, CGI 133).
pub fn encode_upload_mcontact_request(
    state: &AccountState,
    mobile_md5s: &[String],
) -> Result<Vec<u8>> {
    ensure!(
        !mobile_md5s.is_empty(),
        "Mobile contact list must not be empty"
    );
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut out = vec![
        p::bytes(1, &base),
        p::bytes(2, state.own_username.as_bytes()),
        p::int32(3, 1),
        p::bytes(4, b""),
        p::int32(5, mobile_md5s.len() as i32),
    ];
    for md5 in mobile_md5s {
        let mm = p::message(&[p::bytes(1, md5.as_bytes())])?;
        out.push(p::bytes(6, &mm));
    }
    p::message(&out)
}

/// Decode `UploadMContactResponse` (`uploadmcontact`, CGI 133).
pub fn decode_upload_mcontact_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)
}

/// Encode `GetMFriendRequest` (`getmfriend`, CGI 142).
pub fn encode_get_mfriend_request(
    state: &AccountState,
    mobile_md5s: &[String],
    md5_cursor: Option<&str>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut out = vec![p::bytes(1, &base), p::uint(2, 0)];
    if let Some(cursor) = md5_cursor.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(p::bytes(3, cursor.as_bytes()));
    }
    out.push(p::int32(4, mobile_md5s.len() as i32));
    for md5 in mobile_md5s {
        let mm = p::message(&[p::bytes(1, md5.as_bytes())])?;
        out.push(p::bytes(5, &mm));
    }
    out.push(p::uint(8, 1));
    p::message(&out)
}

/// Decode `GetMFriendResponse` (`getmfriend`, CGI 142).
pub fn decode_get_mfriend_response(raw: &[u8]) -> Result<MobileContactsReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)?;
    let md5 = opt_str(&fields, 4)?.filter(|s| !s.is_empty());
    let mut friends = Vec::new();
    for mb in repeated_bytes(&fields, 3) {
        if let Ok(mf) = p::decode(mb) {
            let username = opt_str(&mf, 1)?.unwrap_or_default();
            if username.is_empty() {
                continue;
            }
            friends.push(MobileFriendSummary {
                username,
                nickname: opt_str(&mf, 2)?.unwrap_or_default(),
                mobile_md5: opt_str(&mf, 3)?.unwrap_or_default(),
                signature: opt_str(&mf, 7)?.unwrap_or_default(),
                alias: opt_str(&mf, 9)?.unwrap_or_default(),
                big_head_img_url: opt_str(&mf, 18)?.unwrap_or_default(),
                small_head_img_url: opt_str(&mf, 19)?.unwrap_or_default(),
                antispam_ticket: opt_str(&mf, 20)?.unwrap_or_default(),
            });
        }
    }
    Ok(MobileContactsReply { md5, friends })
}

/// Encode `ListMFriendRequest` (`listmfriend`, CGI 431).
pub fn encode_list_mfriend_request(
    state: &AccountState,
    mobile_md5s: &[String],
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut out = vec![p::bytes(1, &base), p::uint(3, mobile_md5s.len() as u64)];
    for md5 in mobile_md5s {
        let mm = p::message(&[p::bytes(1, md5.as_bytes())])?;
        out.push(p::bytes(4, &mm));
    }
    p::message(&out)
}

/// Decode `ListMFriendResponse` (`listmfriend`, CGI 431).
pub fn decode_list_mfriend_response(raw: &[u8]) -> Result<MobileContactsReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)?;
    let mut friends = Vec::new();
    for mb in repeated_bytes(&fields, 4) {
        if let Ok(mf) = p::decode(mb) {
            let username = opt_str(&mf, 1)?.unwrap_or_default();
            if !username.is_empty() {
                friends.push(MobileFriendSummary {
                    username,
                    nickname: opt_str(&mf, 2)?.unwrap_or_default(),
                    mobile_md5: opt_str(&mf, 3)?.unwrap_or_default(),
                    small_head_img_url: opt_str(&mf, 4)?.unwrap_or_default(),
                    ..Default::default()
                });
            }
        }
    }
    Ok(MobileContactsReply { md5: None, friends })
}

/// Encode `RadarSearchRequest` (`mmradarsearch`, CGI 425).
pub fn encode_radar_search_request(
    state: &AccountState,
    op_code: u32,
    longitude: f32,
    latitude: f32,
    precision: i32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(op_code)),
        float_field(3, longitude),
        float_field(4, latitude),
        p::int32(5, precision),
        p::int32(8, 1),
    ])
}

/// Decode `RadarSearchResponse` (`mmradarsearch`, CGI 425).
pub fn decode_radar_search_response(raw: &[u8]) -> Result<RadarSearchReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Contact reply too large");
    let fields = p::decode(raw)?;
    check_contact_base(&fields)?;
    let ticket = opt_str(&fields, 2)?.filter(|s| !s.is_empty());
    let op_code = opt_u64(&fields, 3)?.unwrap_or(0) as u32;
    let mut members = Vec::new();
    for mb in repeated_bytes(&fields, 5) {
        if let Ok(mf) = p::decode(mb) {
            let username = opt_str(&mf, 1)?.unwrap_or_default();
            let encode_username = opt_str(&mf, 5)?.unwrap_or_default();
            if !username.is_empty() || !encode_username.is_empty() {
                members.push(RadarMemberSummary {
                    username,
                    distance: opt_u64(&mf, 2)?.unwrap_or(0) as u32,
                    nickname: opt_str(&mf, 3)?.unwrap_or_default(),
                    small_img_url: opt_str(&mf, 4)?.unwrap_or_default(),
                    encode_username,
                    antispam_ticket: opt_str(&mf, 6)?.unwrap_or_default(),
                });
            }
        }
    }
    Ok(RadarSearchReply {
        ticket,
        op_code,
        members,
    })
}
