//! Red Packet (`receivewxhb`/`openwxhb`/`qrydetailwxhb`) and Transfer (`tenpay`) RPCs.
//! Transfer signing (`WCPaySign`) uses `DEFAULT_WCPAY_SIGN_KEY` by default unless overridden.
use crate::{protobuf as p, wire, AccountState, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[path = "payments_account.rs"]
mod account;

/// Default hex-encoded 2-key 3DES key used to compute `WCPaySign` for TenPay transfer RPCs.
pub const DEFAULT_WCPAY_SIGN_KEY: &str = "3ECA2F6FFA6D4952ABBACA5A7B067D23";

const MAX_BODY: usize = 256 * 1024;

pub(crate) fn is_allowed_short_route(path: &str) -> bool {
    matches!(
        path,
        "/cgi-bin/mmpay-bin/receivewxhb"
            | "/cgi-bin/mmpay-bin/openwxhb"
            | "/cgi-bin/mmpay-bin/qrydetailwxhb"
    )
}

/// URL-encode one form parameter value (`application/x-www-form-urlencoded` / RFC 3986 unreserved).
fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(char::from(b"0123456789ABCDEF"[(byte >> 4) as usize]));
                out.push(char::from(b"0123456789ABCDEF"[(byte & 0xF) as usize]));
            }
        }
    }
    out
}

fn form_query(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Decoded `RetText` JSON from `HongBaoRes` or `TenPayResponse`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaymentJsonReply {
    /// Service return code from `BaseResponse`.
    pub service_code: i32,
    /// Decoded JSON payload returned in `RetText`.
    pub json: Value,
}

fn encode_pay_req(state: &AccountState, cgi_cmd: u32, req_text: &str) -> Result<Vec<u8>> {
    ensure!(req_text.len() <= 32 * 1024, "payment_request_too_large");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let sk_buf = p::message(&[
        p::uint(1, req_text.len() as u64),
        p::bytes(2, req_text.as_bytes()),
    ])?;
    let body = p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(cgi_cmd)),
        p::uint(3, 1),
        p::bytes(4, &sk_buf),
    ])?;
    ensure!(body.len() <= MAX_BODY, "payment_body_too_large");
    Ok(body)
}

fn decode_pay_res(raw: &[u8]) -> Result<PaymentJsonReply> {
    ensure!(raw.len() <= MAX_BODY, "payment_response_too_large");
    let fields = p::decode(raw)?;
    let service_code = p::base_code(&fields)?;
    ServiceRejected::check(Service::NativeEnvelope, service_code)?;
    let ret_bytes: Vec<u8> = p::optional_data(&fields, 2)?
        .and_then(|buf| p::decode(buf).ok())
        .and_then(|ret_buf| {
            p::optional_data(&ret_buf, 2)
                .ok()
                .flatten()
                .map(|b| b.to_vec())
        })
        .unwrap_or_default();
    let plat_ret = match p::optional(&fields, 3)? {
        Some(p::Value::Varint(v)) => *v as i32,
        _ => 0,
    };
    let plat_msg = p::optional_data(&fields, 4)?
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or("")
        .to_owned();
    let error_type = match p::optional(&fields, 6)? {
        Some(p::Value::Varint(v)) => *v as i32,
        _ => 0,
    };
    let error_msg = p::optional_data(&fields, 7)?
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or("")
        .to_owned();
    let json = if ret_bytes.is_empty() {
        let code = if plat_ret != 0 { plat_ret } else { error_type };
        let msg = if !plat_msg.is_empty() {
            plat_msg
        } else {
            error_msg
        };
        if code != 0 || !msg.is_empty() {
            serde_json::json!({ "retcode": code, "retmsg": msg })
        } else {
            Value::Object(Default::default())
        }
    } else if let Ok(parsed) = serde_json::from_slice::<Value>(&ret_bytes) {
        parsed
    } else {
        let text = String::from_utf8_lossy(&ret_bytes).into_owned();
        let fallback_msg = if !plat_msg.is_empty() {
            plat_msg
        } else {
            error_msg
        };
        serde_json::json!({ "retcode": plat_ret, "retmsg": if text.is_empty() { fallback_msg } else { text } })
    };
    Ok(PaymentJsonReply { service_code, json })
}

/// Build `HongBaoReq` for `/cgi-bin/mmpay-bin/receivewxhb` (CGI 1581, CgiCmd 3).
pub fn hongbao_receive_request(
    state: &AccountState,
    send_id: &str,
    channel_id: &str,
    native_url: &str,
    session_username: &str,
    group_name: Option<&str>,
) -> Result<Vec<u8>> {
    let group_opt = group_name.filter(|g| !g.is_empty());
    let in_way = if group_opt.is_some() { "1" } else { "0" };
    let mut pairs = vec![
        ("msgType", "1"),
        ("sendId", send_id),
        ("channelId", channel_id),
        ("nativeUrl", native_url),
        ("sessionUserName", session_username),
        ("inWay", in_way),
        ("agreeDuty", "0"),
        ("union_source", "0"),
    ];
    if let Some(group) = group_opt {
        pairs.push(("group_name", group));
    }
    encode_pay_req(state, 3, &form_query(&pairs))
}

/// Build `HongBaoReq` for `/cgi-bin/mmpay-bin/openwxhb` (CGI 1685, CgiCmd 4).
pub fn hongbao_open_request(
    state: &AccountState,
    send_id: &str,
    channel_id: &str,
    native_url: &str,
    session_username: &str,
    timing_identifier: &str,
) -> Result<Vec<u8>> {
    ensure!(
        !timing_identifier.trim().is_empty(),
        "missing_timing_identifier"
    );
    let pairs = [
        ("msgType", "1"),
        ("sendId", send_id),
        ("channelId", channel_id),
        ("nativeUrl", native_url),
        ("sessionUserName", session_username),
        ("timingIdentifier", timing_identifier),
        ("headImg", ""),
        ("nickName", ""),
    ];
    encode_pay_req(state, 4, &form_query(&pairs))
}

/// Build `HongBaoReq` for `/cgi-bin/mmpay-bin/qrydetailwxhb` (CGI 1585, CgiCmd 5).
pub fn hongbao_detail_request(
    state: &AccountState,
    send_id: &str,
    channel_id: &str,
    native_url: &str,
) -> Result<Vec<u8>> {
    let pairs = [
        ("sendId", send_id),
        ("channelId", channel_id),
        ("nativeUrl", native_url),
        ("limit", "11"),
        ("offset", "0"),
        ("union_source", "0"),
    ];
    encode_pay_req(state, 5, &form_query(&pairs))
}

/// Decode a `HongBaoRes` protobuf envelope and its embedded JSON `RetText`.
pub fn decode_hongbao_response(raw: &[u8]) -> Result<PaymentJsonReply> {
    decode_pay_res(raw)
}

/// Build `TenPayRequest` for `/cgi-bin/micromsg-bin/tenpay` (CGI 385, CgiCmd 84 = query).
pub fn tenpay_transfer_query_request(
    state: &AccountState,
    trans_id: &str,
    invalid_time: u64,
    group_username: Option<&str>,
    transfer_attach: Option<&str>,
    signing_key_hex: &str,
) -> Result<Vec<u8>> {
    let invalid_s = (invalid_time > 0).then(|| invalid_time.to_string());
    let mut pairs = vec![("trans_id", trans_id)];
    if let Some(inv) = invalid_s.as_deref() {
        pairs.push(("invalid_time", inv));
    }
    if let Some(group) = group_username.filter(|g| !g.is_empty()) {
        pairs.push(("group_username", group));
    }
    if let Some(attach) = transfer_attach.filter(|a| !a.is_empty()) {
        pairs.push(("transfer_attach", attach));
    }
    pairs.retain(|(k, v)| !k.is_empty() && !v.is_empty());
    pairs.sort_by_key(|(k, _)| *k);
    let unsigned = form_query(&pairs);
    let sign = wcpay_sign(&unsigned, signing_key_hex)?;
    let signed = format!("{unsigned}&WCPaySign={sign}");
    encode_pay_req(state, 84, &signed)
}

/// Transfer action operation (`confirm` = accept, `refuse` = return).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferActionOp {
    /// Confirm and collect the pending transfer.
    Confirm,
    /// Refuse and return the pending transfer.
    Refuse,
}

/// Build `TenPayRequest` for `/cgi-bin/micromsg-bin/tenpay` (CGI 385, CgiCmd 85 = confirm/refuse).
#[allow(clippy::too_many_arguments)]
pub fn tenpay_transfer_action_request(
    state: &AccountState,
    trans_id: &str,
    invalid_time: u64,
    self_username: &str,
    group_username: Option<&str>,
    transfer_attach: Option<&str>,
    op: TransferActionOp,
    signing_key_hex: &str,
) -> Result<Vec<u8>> {
    let invalid_s = (invalid_time > 0).then(|| invalid_time.to_string());
    let op_str = match op {
        TransferActionOp::Confirm => "confirm",
        TransferActionOp::Refuse => "refuse",
    };
    let mut pairs = vec![
        ("trans_id", trans_id),
        ("username", self_username),
        ("op", op_str),
    ];
    if let Some(inv) = invalid_s.as_deref() {
        pairs.push(("invalid_time", inv));
    }
    if let Some(group) = group_username.filter(|g| !g.is_empty()) {
        pairs.push(("group_username", group));
    }
    if op == TransferActionOp::Confirm {
        if let Some(attach) = transfer_attach.filter(|a| !a.is_empty()) {
            pairs.push(("transfer_attach", attach));
        }
    }
    pairs.retain(|(k, v)| !k.is_empty() && !v.is_empty());
    pairs.sort_by_key(|(k, _)| *k);
    let unsigned = form_query(&pairs);
    let sign = wcpay_sign(&unsigned, signing_key_hex)?;
    let signed = format!("{unsigned}&WCPaySign={sign}");
    encode_pay_req(state, 85, &signed)
}

/// Decode a `TenPayResponse` protobuf envelope and its embedded JSON `RetText`.
pub fn decode_tenpay_response(raw: &[u8]) -> Result<PaymentJsonReply> {
    decode_pay_res(raw)
}

/// Compute `WCPaySign`: uppercase hex MD5 of `params`, encrypted with 2-key 3DES-EDE-ECB
/// using the 32-hex (16-byte) key, formatted as 64 uppercase hex chars.
pub fn wcpay_sign(params: &str, key_hex: &str) -> Result<String> {
    let key_hex = key_hex.trim();
    if key_hex.is_empty() {
        bail!("signing_key_not_configured");
    }
    ensure!(
        key_hex.len() == 32 && key_hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid_signing_key"
    );
    let mut key_bytes = [0u8; 16];
    for (i, slot) in key_bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&key_hex[i * 2..i * 2 + 2], 16)?;
    }
    let ([k1_bytes, k2_bytes], _) = key_bytes.as_chunks::<8>() else {
        bail!("invalid_signing_key");
    };
    let k1 = u64::from_be_bytes(*k1_bytes);
    let k2 = u64::from_be_bytes(*k2_bytes);
    let md5 = crate::crypto::md5_array(params.as_bytes());
    let mut md5_hex = [0u8; 32];
    for (i, byte) in md5.iter().enumerate() {
        let upper = b"0123456789ABCDEF";
        md5_hex[i * 2] = upper[(byte >> 4) as usize];
        md5_hex[i * 2 + 1] = upper[(byte & 0xF) as usize];
    }
    let mut out = String::with_capacity(64);
    for chunk in md5_hex.as_chunks::<8>().0 {
        let block = u64::from_be_bytes(*chunk);
        let enc = des3_ede_ecb_block(block, k1, k2, k1, true);
        for b in enc.to_be_bytes() {
            let upper = b"0123456789ABCDEF";
            out.push(char::from(upper[(b >> 4) as usize]));
            out.push(char::from(upper[(b & 0xF) as usize]));
        }
    }
    Ok(out)
}

// --- Pure-Rust FIPS 46-3 DES & 3DES-EDE block cipher (no external crate deps) ---

const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61,
    53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];
const E_BIT: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18,
    19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const P_BOX: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
const SBOX: [[[u8; 16]; 4]; 8] = [
    [
        [14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7],
        [0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8],
        [4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0],
        [15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13],
    ],
    [
        [15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10],
        [3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1, 10, 6, 9, 11, 5],
        [0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15],
        [13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9],
    ],
    [
        [10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8],
        [13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1],
        [13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7],
        [1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12],
    ],
    [
        [7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15],
        [13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9],
        [10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4],
        [3, 15, 0, 6, 10, 1, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14],
    ],
    [
        [2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9],
        [14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6],
        [4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14],
        [11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3],
    ],
    [
        [12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11],
        [10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8],
        [9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6],
        [4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13],
    ],
    [
        [4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1],
        [13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6],
        [1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2],
        [6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12],
    ],
    [
        [13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7],
        [1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2],
        [7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8],
        [2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11],
    ],
];

fn permute(input: u64, src_bits: usize, table: &[u8]) -> u64 {
    let mut out = 0u64;
    for &pos in table {
        out = (out << 1) | ((input >> (src_bits - pos as usize)) & 1);
    }
    out
}

fn des_subkeys(key: u64) -> [u64; 16] {
    let permuted = permute(key, 64, &PC1);
    let mut c = ((permuted >> 28) as u32) & 0x0FFF_FFFF;
    let mut d = (permuted as u32) & 0x0FFF_FFFF;
    let mut keys = [0u64; 16];
    for i in 0..16 {
        let s = SHIFTS[i] as u32;
        c = ((c << s) | (c >> (28 - s))) & 0x0FFF_FFFF;
        d = ((d << s) | (d >> (28 - s))) & 0x0FFF_FFFF;
        let cd = (u64::from(c) << 28) | u64::from(d);
        keys[i] = permute(cd, 56, &PC2);
    }
    keys
}

fn des_feistel(r: u32, subkey: u64) -> u32 {
    let expanded = permute(u64::from(r), 32, &E_BIT) ^ subkey;
    let mut s_out = 0u32;
    for (box_idx, sbox) in SBOX.iter().enumerate() {
        let six = ((expanded >> (42 - box_idx * 6)) & 0x3F) as usize;
        let row = ((six & 0x20) >> 4) | (six & 1);
        let col = (six >> 1) & 0xF;
        s_out = (s_out << 4) | u32::from(sbox[row][col]);
    }
    permute(u64::from(s_out), 32, &P_BOX) as u32
}

fn des_block(block: u64, key: u64, encrypt: bool) -> u64 {
    let subkeys = des_subkeys(key);
    let init = permute(block, 64, &IP);
    let mut l = (init >> 32) as u32;
    let mut r = init as u32;
    for i in 0..16 {
        let k = if encrypt { subkeys[i] } else { subkeys[15 - i] };
        let next_r = l ^ des_feistel(r, k);
        l = r;
        r = next_r;
    }
    let pre = (u64::from(r) << 32) | u64::from(l);
    permute(pre, 64, &FP)
}

fn des3_ede_ecb_block(block: u64, k1: u64, k2: u64, k3: u64, encrypt: bool) -> u64 {
    if encrypt {
        des_block(des_block(des_block(block, k1, true), k2, false), k3, true)
    } else {
        des_block(des_block(des_block(block, k3, false), k2, true), k1, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des_and_3des_match_nist_known_answer_vectors() {
        // FIPS 46-3 / NIST SP 800-67 standard DES known-answer test vector:
        let key = 0x0E329232EA6D0D73u64;
        let pt = 0x8787878787878787u64;
        let ct = des_block(pt, key, true);
        assert_eq!(ct, 0x0000000000000000u64);
        assert_eq!(des_block(ct, key, false), pt);

        // NIST 2-key 3DES-EDE round trip
        let k1 = 0x0123456789ABCDEFu64;
        let k2 = 0xFEDCBA9876543210u64;
        let sample = 0x3031323334353637u64;
        let enc = des3_ede_ecb_block(sample, k1, k2, k1, true);
        assert_eq!(des3_ede_ecb_block(enc, k1, k2, k1, false), sample);
    }

    #[test]
    fn wcpay_sign_requires_valid_key_and_produces_64_upper_hex() {
        assert!(wcpay_sign("a=1&b=2", "").is_err());
        assert!(wcpay_sign("a=1&b=2", "short").is_err());
        let sig = wcpay_sign("a=1&b=2", DEFAULT_WCPAY_SIGN_KEY).unwrap();
        assert_eq!(sig.len(), 64);
        assert!(sig.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
    }

    fn fixture_state() -> AccountState {
        AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "synthetic-device".into(),
                client_version: -227271398,
            },
            uin: 1,
            own_username: "wxid_self".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: crate::AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "szshort.weixin.qq.com".into(),
        }
    }

    #[test]
    fn tenpay_transfer_requests_sort_params_alphabetically_before_signing() {
        let state = fixture_state();
        let q = tenpay_transfer_query_request(
            &state,
            "tf_200",
            1_700_000_000,
            None,
            None,
            DEFAULT_WCPAY_SIGN_KEY,
        )
        .unwrap();
        let fields = p::decode(&q).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 84);
        let sk_buf = p::decode(p::data(&fields, 4).unwrap()).unwrap();
        let req_text = std::str::from_utf8(p::data(&sk_buf, 2).unwrap()).unwrap();
        assert!(req_text.starts_with("invalid_time=1700000000&trans_id=tf_200&WCPaySign="));

        let a = tenpay_transfer_action_request(
            &state,
            "tf_200",
            1_700_000_000,
            "wxid_self",
            Some("12345@chatroom"),
            Some("att_1"),
            TransferActionOp::Confirm,
            DEFAULT_WCPAY_SIGN_KEY,
        )
        .unwrap();
        let a_fields = p::decode(&a).unwrap();
        assert_eq!(p::scalar(&a_fields, 2).unwrap(), 85);
        let a_buf = p::decode(p::data(&a_fields, 4).unwrap()).unwrap();
        let a_text = std::str::from_utf8(p::data(&a_buf, 2).unwrap()).unwrap();
        assert!(a_text.starts_with(
            "group_username=12345%40chatroom&invalid_time=1700000000&op=confirm&trans_id=tf_200&transfer_attach=att_1&username=wxid_self&WCPaySign="
        ));
    }

    #[test]
    fn hongbao_receive_sets_inway_and_decode_surfaces_error_msg() {
        let state = fixture_state();
        let direct =
            hongbao_receive_request(&state, "s1", "1", "wxpay://hb", "wxid_peer", None).unwrap();
        let df = p::decode(&direct).unwrap();
        let d_buf = p::decode(p::data(&df, 4).unwrap()).unwrap();
        let d_text = std::str::from_utf8(p::data(&d_buf, 2).unwrap()).unwrap();
        assert!(d_text.contains("inWay=0"));
        assert!(d_text.contains("union_source=0"));

        let grp = hongbao_receive_request(
            &state,
            "s1",
            "1",
            "wxpay://hb",
            "123@chatroom",
            Some("123@chatroom"),
        )
        .unwrap();
        let gf = p::decode(&grp).unwrap();
        let g_buf = p::decode(p::data(&gf, 4).unwrap()).unwrap();
        let g_text = std::str::from_utf8(p::data(&g_buf, 2).unwrap()).unwrap();
        assert!(g_text.contains("inWay=1"));
        assert!(g_text.contains("group_name=123%40chatroom"));

        let base_ok = p::message(&[p::uint(1, 0)]).unwrap();
        let reply_bytes = p::message(&[
            p::bytes(1, &base_ok),
            p::uint(6, 2),
            p::bytes(7, b"param invalid"),
        ])
        .unwrap();
        let decoded = decode_hongbao_response(&reply_bytes).unwrap();
        assert_eq!(decoded.service_code, 0);
        assert_eq!(decoded.json["retcode"], 2);
        assert_eq!(decoded.json["retmsg"], "param invalid");
    }

    #[test]
    fn red_packet_short_routes_require_an_exact_match() {
        assert!(crate::mmtls::validate_short_route("/cgi-bin/micromsg-bin/tenpay").is_ok());
        for path in [
            "/cgi-bin/mmpay-bin/receivewxhb",
            "/cgi-bin/mmpay-bin/openwxhb",
            "/cgi-bin/mmpay-bin/qrydetailwxhb",
        ] {
            assert!(crate::mmtls::validate_short_route(path).is_ok());
            for suffix in ["2", "/", "/extra", "?x=1", "#x"] {
                assert!(crate::mmtls::validate_short_route(&format!("{path}{suffix}")).is_err());
            }
        }
        for bad in [
            "/cgi-bin/mmpay-bin/",
            "/cgi-bin/mmpay-bin/other",
            "/cgi-bin/mmpay-bin/Openwxhb",
            "/cgi-bin/mmpay-bin//openwxhb",
            "/cgi-bin/mmpay-bin/../x",
        ] {
            assert!(crate::mmtls::validate_short_route(bad).is_err());
        }
    }
}
