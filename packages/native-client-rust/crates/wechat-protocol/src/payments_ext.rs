//! Read-only WeChat Pay and Red Packet metadata codecs: group AA detail query (1695),
//! personal red-packet covers (8946), and red-packet story details (3634).

use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `newaaquerydetail`.
pub const AA_QUERY_DETAIL_CGI: u16 = 1695;
/// Short-link path for `newaaquerydetail`.
pub const AA_QUERY_DETAIL_PATH: &str = "/cgi-bin/mmpay-bin/newaaquerydetail";

/// CGI number for `finderfetchmyredpacketcover`.
pub const MY_REDPACKET_COVER_CGI: u16 = 8946;
/// Short-link path for `finderfetchmyredpacketcover`.
pub const MY_REDPACKET_COVER_PATH: &str = "/cgi-bin/micromsg-bin/finderfetchmyredpacketcover";

/// CGI number for `getredpacketstory`.
pub const GET_REDPACKET_STORY_CGI: u16 = 3634;
/// Short-link path for `getredpacketstory`.
pub const GET_REDPACKET_STORY_PATH: &str = "/cgi-bin/micromsg-bin/getredpacketstory";

/// One participant row returned inside a group AA detail reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupAAPayerItem {
    /// Participant username.
    pub payer_username: String,
    /// Total amount paid by this participant (in minor units).
    pub total_pay_amount: u64,
    /// Amount refunded to this participant (in minor units).
    pub refund_amount: u64,
    /// Payment state code.
    pub pay_state: u32,
    /// Optional payment memo.
    pub pay_reason: String,
    /// Optional solitaire content attached to the payment.
    pub solitaire_content: String,
}

/// Decoded reply from `newaaquerydetail` (CGI 1695).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupAADetailReply {
    /// Inner service return code (`0` means success).
    pub retcode: i32,
    /// Inner service message.
    pub retmsg: String,
    /// Bill identifier.
    pub bill_no: String,
    /// Display title of the split bill.
    pub title: String,
    /// Split bill type code.
    pub aa_type: u32,
    /// Launcher username.
    pub launcher_username: String,
    /// Launcher real name, if returned.
    pub launcher_real_name: String,
    /// Planned total amount (in minor units).
    pub plan_amount: u64,
    /// Planned participant count.
    pub plan_num: u32,
    /// Collected total amount (in minor units).
    pub paid_amount: u64,
    /// Number of participants who have paid.
    pub paid_num: u32,
    /// Overall bill state code.
    pub state: u32,
    /// Days before expiry.
    pub overtime_days: u32,
    /// Non-zero when the current account launched the bill.
    pub is_launcher: u32,
    /// Current account role code.
    pub role: u32,
    /// Current account role state code.
    pub role_state: u32,
    /// Current account expected total amount.
    pub role_total_amount: u64,
    /// Current account completed amount.
    pub role_finish_amount: u64,
    /// Current account refunded amount.
    pub role_refund_amount: u64,
    /// Merchant/external trade number.
    pub out_trade_no: String,
    /// Participant payment entries.
    pub payers: Vec<GroupAAPayerItem>,
}

/// Summary of one saved red-packet cover from `finderfetchmyredpacketcover` (CGI 8946).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketCoverSummary {
    /// Derived cover identifier.
    pub cover_id: String,
    /// Cover title (defaults to `"Red Packet Cover"` when absent).
    pub title: String,
    /// Optional thumbnail or cover image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    /// Optional receive or HTML5 landing URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receive_url: Option<String>,
    /// Remaining claim count, if applicable.
    pub remain: u32,
    /// Extracted packet/cover ID used with `getredpacketstory`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packet_id: Option<String>,
    /// Optional CTA button text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_text: Option<String>,
}

/// Decoded story metadata from `getredpacketstory` (CGI 3634).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketStoryInfo {
    /// Story title.
    pub title: String,
    /// Optional brand logo URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_url: Option<String>,
    /// Story description text.
    pub description: String,
    /// Issuing organization name.
    pub corp_name: String,
    /// Packet/cover identifier.
    pub packet_id: String,
    /// Optional action button wording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_button_text: Option<String>,
    /// Optional action target URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_url: Option<String>,
    /// Optional share/receive link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_receive_link: Option<String>,
    /// Unique HTTP(S) media URLs attached to the story.
    pub media_urls: Vec<String>,
}

fn opt_bytes(fields: &[p::Field], tag: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

fn opt_str(fields: &[p::Field], tag: u32) -> String {
    opt_bytes(fields, tag)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .unwrap_or("")
        .to_owned()
}

fn opt_u64(fields: &[p::Field], tag: u32) -> u64 {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v),
            _ => None,
        })
        .unwrap_or(0)
}

fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_payments_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::Payments, p::base_code(fields)?)
}

/// Encode `NewAAQueryDetailRequest` (`newaaquerydetail`, CGI 1695).
pub fn encode_aa_query_detail_request(
    state: &AccountState,
    bill_no: &str,
    group_id: &str,
    scene: u32,
    sign: Option<&str>,
    ver: Option<u32>,
) -> Result<Vec<u8>> {
    ensure!(!bill_no.trim().is_empty(), "Bill number must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut fields = vec![
        p::bytes(1, &base),
        p::bytes(2, bill_no.trim().as_bytes()),
        p::uint(3, u64::from(scene.max(1))),
        p::bytes(4, group_id.trim().as_bytes()),
    ];
    if let Some(sign) = sign.filter(|s| !s.is_empty()) {
        fields.push(p::bytes(5, sign.as_bytes()));
    }
    if let Some(ver) = ver.filter(|&v| v > 0) {
        fields.push(p::uint(6, u64::from(ver)));
    }
    p::message(&fields)
}

/// Decode `NewAAQueryDetailResponse` (`newaaquerydetail`, CGI 1695).
pub fn decode_aa_query_detail_response(raw: &[u8]) -> Result<GroupAADetailReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Payments reply too large");
    let f = p::decode(raw)?;
    check_payments_base(&f)?;
    let payers = repeated_bytes(&f, 22)
        .into_iter()
        .filter_map(|b| p::decode(b).ok())
        .map(|pf| GroupAAPayerItem {
            payer_username: opt_str(&pf, 1),
            total_pay_amount: opt_u64(&pf, 2),
            refund_amount: opt_u64(&pf, 3),
            pay_state: opt_u64(&pf, 4) as u32,
            pay_reason: opt_str(&pf, 5),
            solitaire_content: opt_str(&pf, 6),
        })
        .collect();
    Ok(GroupAADetailReply {
        retcode: opt_u64(&f, 2) as i32,
        retmsg: opt_str(&f, 3),
        bill_no: opt_str(&f, 4),
        title: opt_str(&f, 5),
        aa_type: opt_u64(&f, 6) as u32,
        launcher_username: opt_str(&f, 7),
        plan_amount: opt_u64(&f, 8),
        plan_num: opt_u64(&f, 9) as u32,
        paid_amount: opt_u64(&f, 10),
        paid_num: opt_u64(&f, 11) as u32,
        state: opt_u64(&f, 12) as u32,
        overtime_days: opt_u64(&f, 13) as u32,
        is_launcher: opt_u64(&f, 14) as u32,
        role: opt_u64(&f, 15) as u32,
        role_state: opt_u64(&f, 16) as u32,
        role_total_amount: opt_u64(&f, 17),
        role_finish_amount: opt_u64(&f, 18),
        role_refund_amount: opt_u64(&f, 19),
        out_trade_no: opt_str(&f, 21),
        payers,
        launcher_real_name: opt_str(&f, 29),
    })
}

fn extract_packet_id_and_title(
    receive_url: Option<&str>,
    ext_info: Option<&str>,
) -> (Option<String>, Option<String>) {
    let mut packet_id = None;
    let mut ext_title = None;
    if let Some(raw) = ext_info.map(str::trim).filter(|s| s.starts_with('{')) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
            for key in [
                "packet_id",
                "packetId",
                "cover_id",
                "coverId",
                "material_id",
                "materialId",
                "uri",
                "receiveuri",
            ] {
                if let Some(s) = val
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    packet_id = Some(s.to_owned());
                    break;
                }
            }
            for key in ["title", "name", "corp_name", "corpName"] {
                if let Some(s) = val
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    ext_title = Some(s.to_owned());
                    break;
                }
            }
        }
    }
    if packet_id.is_none() {
        if let Some(url) = receive_url {
            if let Some((_, query)) = url.split_once('?') {
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        let k_low = k.to_ascii_lowercase();
                        if matches!(
                            k_low.as_str(),
                            "packet_id"
                                | "packetid"
                                | "cover_id"
                                | "coverid"
                                | "receiveuri"
                                | "uri"
                        ) {
                            let val = v.trim();
                            if !val.is_empty() {
                                packet_id = Some(val.to_owned());
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    (packet_id, ext_title)
}

/// Encode `FinderFetchMyRedPacketCoverRequest` (`finderfetchmyredpacketcover`, CGI 8946)
/// using a caller-supplied `timestamp_secs` so encoding remains sans-I/O.
pub fn encode_my_red_packet_covers_request(
    state: &AccountState,
    timestamp_secs: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let finder_base = p::message(&[
        p::uint(1, 1),
        p::uint(2, 1),
        p::uint(4, 1),
        p::uint(
            6,
            u64::from(timestamp_secs)
                .saturating_mul(1_000_000)
                .saturating_add(123),
        ),
    ])?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, &finder_base),
        p::bytes(3, state.own_username.as_bytes()),
    ])
}

/// Decode `FinderFetchMyRedPacketCoverResponse` (`finderfetchmyredpacketcover`, CGI 8946).
pub fn decode_my_red_packet_covers_response(raw: &[u8]) -> Result<Vec<RedPacketCoverSummary>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Payments reply too large");
    let fields = p::decode(raw)?;
    check_payments_base(&fields)?;
    let mut covers = Vec::new();
    for (idx, cb) in repeated_bytes(&fields, 2).into_iter().enumerate() {
        let Ok(cf) = p::decode(cb) else { continue };
        let cover_img_url = Some(opt_str(&cf, 1)).filter(|s| !s.is_empty());
        let raw_receive_url = Some(opt_str(&cf, 2)).filter(|s| !s.is_empty());
        let remain = opt_u64(&cf, 3) as u32;

        let mut icon_url = None;
        let mut wording = None;
        let mut ext_info = None;
        let mut html5_url = None;
        let mut jump_id = None;
        let mut button_text = None;

        if let Some(jb) = opt_bytes(&cf, 4) {
            if let Ok(jf) = p::decode(jb) {
                icon_url = Some(opt_str(&jf, 3)).filter(|s| !s.is_empty());
                wording = Some(opt_str(&jf, 4)).filter(|s| !s.is_empty());
                ext_info = Some(opt_str(&jf, 6)).filter(|s| !s.is_empty());
                html5_url = opt_bytes(&jf, 9)
                    .and_then(|b| p::decode(b).ok())
                    .map(|hf| opt_str(&hf, 1))
                    .filter(|s| !s.is_empty());
                jump_id = Some(opt_str(&jf, 19)).filter(|s| !s.is_empty());
                button_text = Some(opt_str(&jf, 39)).filter(|s| !s.is_empty());
            }
        }

        let receive_url = raw_receive_url.or(html5_url);
        let (packet_id, ext_title) =
            extract_packet_id_and_title(receive_url.as_deref(), ext_info.as_deref());
        let thumb_url = cover_img_url.or(icon_url);
        let title = wording
            .or(ext_title)
            .unwrap_or_else(|| "Red Packet Cover".to_owned());
        let cover_id = packet_id
            .clone()
            .or(jump_id)
            .or_else(|| receive_url.clone())
            .or_else(|| thumb_url.clone())
            .unwrap_or_else(|| format!("cover_{idx}"));

        covers.push(RedPacketCoverSummary {
            cover_id,
            title,
            thumb_url,
            receive_url,
            remain,
            packet_id,
            button_text,
        });
    }
    Ok(covers)
}

/// Encode `GetRedPacketStoryRequest` (`getredpacketstory`, CGI 3634).
pub fn encode_red_packet_story_request(state: &AccountState, packet_id: &str) -> Result<Vec<u8>> {
    let trimmed = packet_id.trim();
    ensure!(!trimmed.is_empty(), "Packet ID must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, trimmed.as_bytes())])
}

/// Decode `GetRedPacketStoryResponse` (`getredpacketstory`, CGI 3634).
pub fn decode_red_packet_story_response(raw: &[u8]) -> Result<Option<RedPacketStoryInfo>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Payments reply too large");
    let fields = p::decode(raw)?;
    check_payments_base(&fields)?;
    let Some(info) = opt_bytes(&fields, 2) else {
        return Ok(None);
    };
    let f = p::decode(info)?;
    let mut media_urls = Vec::new();
    for db in repeated_bytes(&f, 10) {
        if let Ok(df) = p::decode(db) {
            for tag in [2u32, 8, 6] {
                let u = opt_str(&df, tag);
                if u.starts_with("http") {
                    if !media_urls.contains(&u) {
                        media_urls.push(u);
                    }
                    break;
                }
            }
        }
    }
    Ok(Some(RedPacketStoryInfo {
        title: opt_str(&f, 1),
        logo_url: Some(opt_str(&f, 2)).filter(|s| !s.is_empty()),
        description: opt_str(&f, 4),
        corp_name: opt_str(&f, 9),
        packet_id: opt_str(&f, 15),
        action_button_text: Some(opt_str(&f, 17)).filter(|s| !s.is_empty()),
        action_url: Some(opt_str(&f, 12)).filter(|s| !s.is_empty()),
        same_receive_link: Some(opt_str(&f, 22)).filter(|s| !s.is_empty()),
        media_urls,
    }))
}
