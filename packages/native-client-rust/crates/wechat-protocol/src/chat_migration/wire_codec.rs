//! CGI 595/704 codecs, QR inspection, `GSMW` framing, CRC32-IEEE, RC4, and AES-128-ECB helpers.

use super::{check_base, opt_bytes, opt_str, opt_u32, opt_u64, repeated_bytes};
use crate::client::AccountState;
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes128;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroizing;

/// CGI number for `getconnectinfo` (595).
pub const GET_CONNECT_INFO_CGI: u16 = 595;
/// Short-link path for `getconnectinfo`.
pub const GET_CONNECT_INFO_PATH: &str = "/cgi-bin/micromsg-bin/getconnectinfo";
/// CGI number for `bakchatcreateqrcode` (704).
pub const BAK_CHAT_CREATE_QRCODE_CGI: u16 = 704;
/// Short-link path for `bakchatcreateqrcode`.
pub const BAK_CHAT_CREATE_QRCODE_PATH: &str = "/cgi-bin/micromsg-bin/bakchatcreateqrcode";

/// 4-byte `GSMW` framing magic.
pub const GSMW_MAGIC: &[u8; 4] = b"GSMW";
/// Fixed `GSMW` header length in bytes.
pub const GSMW_HEADER_LEN: usize = 20;
/// Maximum allowed `GSMW` frame size (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Packet type 1: authentication request (unencrypted).
pub const PKT_AUTH_REQ: u16 = 1;
/// Packet type 2: authentication response (unencrypted).
pub const PKT_AUTH_RESP: u16 = 2;
/// Packet type 3: migration start request.
pub const PKT_START_REQ: u16 = 3;
/// Packet type 4: migration start response.
pub const PKT_START_RESP: u16 = 4;
/// Packet type 5: migration cancel request.
pub const PKT_CANCEL_REQ: u16 = 5;
/// Packet type 6: data push chunk.
pub const PKT_DATA_PUSH: u16 = 6;
/// Packet type 7: data push acknowledgement.
pub const PKT_DATA_RESP: u16 = 7;
/// Packet type 8: migration finish notification.
pub const PKT_FINISH_REQ: u16 = 8;
/// Packet type 9: keep-alive heartbeat request.
pub const PKT_HEARTBEAT_REQ: u16 = 9;
/// Packet type 10: keep-alive heartbeat response.
pub const PKT_HEARTBEAT_RESP: u16 = 10;
/// Packet type 11: session list request.
pub const PKT_REQUEST_SESSION: u16 = 11;
/// Packet type 12: session list response.
pub const PKT_REQUEST_SESSION_RESP: u16 = 12;
/// Packet type 13: server ID request.
pub const PKT_SVR_ID_REQ: u16 = 13;
/// Packet type 14: server ID response.
pub const PKT_SVR_ID_RESP: u16 = 14;
/// Packet type 15: data tag notification.
pub const PKT_DATA_TAG: u16 = 15;
/// Packet type 16: data tag acknowledgement.
pub const PKT_DATA_TAG_RESP: u16 = 16;
/// Packet type 17: command request.
pub const PKT_COMMAND_REQ: u16 = 17;
/// Packet type 18: command response.
pub const PKT_COMMAND_RESP: u16 = 18;
/// Packet type 19: filter request.
pub const PKT_FILTER_REQ: u16 = 19;
/// Packet type 20: filter response.
pub const PKT_FILTER_RESP: u16 = 20;

/// Parsed summary of a LAN chat migration QR URI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationQrSummary {
    /// Original trimmed URI string.
    pub raw_uri: String,
    /// Protocol label (`WeChat LAN Migration` or `Unknown`).
    pub protocol_kind: String,
    /// Optional IP or hostname hint from query parameters.
    pub host_hint: Option<String>,
    /// Optional TCP port hint from query parameters.
    pub port_hint: Option<u16>,
    /// Optional session/ticket identifier from query parameters.
    pub session_id: Option<String>,
    /// Whether the URI matched known chat migration schemes.
    pub is_valid_migration_qr: bool,
}

/// One advertised LAN IP address and its listening TCP ports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectInfoEndpoint {
    /// IPv4 or IPv6 literal string.
    pub ip: String,
    /// Non-zero TCP port numbers.
    pub ports: Vec<u16>,
}

/// Decoded credentials and endpoints from `getconnectinfo` (CGI 595).
#[derive(Clone)]
pub struct ResolvedConnectInfo {
    /// Session identifier returned by the server.
    pub id: String,
    /// Symmetric migration key (zeroized on drop).
    pub key: Zeroizing<Vec<u8>>,
    /// Challenge token sent during `PKT_AUTH_REQ`.
    pub hello: String,
    /// Confirmation token expected in `PKT_AUTH_RESP`.
    pub ok: String,
    /// Connection type code.
    pub conn_type: u32,
    /// Advertised peer LAN endpoints.
    pub addrs: Vec<ConnectInfoEndpoint>,
    /// Resource string from the server.
    pub resource: String,
    /// Peer device display name.
    pub pc_name: String,
    /// Peer account identifier.
    pub pc_acct_name: String,
    /// Encryption flag bitmask.
    pub encry_flag: u32,
    /// Migration scene code.
    pub scene: u32,
    /// Estimated transfer size in bytes.
    pub data_size: u64,
    /// Wi-Fi SSID hint reported by the peer.
    pub wifi_name: String,
    /// Signed-in account username bound to the resolution.
    pub own_account: String,
}

impl fmt::Debug for ResolvedConnectInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedConnectInfo")
            .field("id", &self.id)
            .field("key", &"[redacted]")
            .field("conn_type", &self.conn_type)
            .field("addrs", &self.addrs)
            .field("encry_flag", &self.encry_flag)
            .field("scene", &self.scene)
            .field("data_size", &self.data_size)
            .finish()
    }
}

/// Parameters for `bakchatcreateqrcode` (CGI 704).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateMigrationQrRequest {
    /// Local LAN endpoints advertised to the mobile device.
    pub addrs: Vec<ConnectInfoEndpoint>,
    /// Receiver host display name.
    pub pc_name: String,
    /// Optional Wi-Fi SSID hint.
    pub wifi_name: String,
    /// Migration scene (`0` defaults to `100`).
    pub scene: u32,
}

/// Decoded receiver ticket from `bakchatcreateqrcode` (CGI 704).
#[derive(Clone)]
pub struct CreatedMigrationServerTicket {
    /// Assigned migration session ID.
    pub id: String,
    /// Symmetric migration key (zeroized on drop).
    pub key: Zeroizing<Vec<u8>>,
    /// Challenge token for LAN authentication.
    pub hello: String,
    /// Confirmation token for LAN authentication.
    pub ok: String,
    /// Encryption flag bitmask.
    pub encry_flag: u32,
    /// QR code URL returned by the server.
    pub qrcode_url: String,
    /// Server-issued transfer ticket.
    pub ticket: String,
    /// Signed-in account username.
    pub own_account: String,
}

impl fmt::Debug for CreatedMigrationServerTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedMigrationServerTicket")
            .field("id", &self.id)
            .field("key", &"[redacted]")
            .field("encry_flag", &self.encry_flag)
            .field("qrcode_url", &self.qrcode_url)
            .finish()
    }
}

/// One decoded `GSMW` LAN migration frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GsmwFrame {
    /// Sequence number from header bytes 4..8.
    pub seq: u32,
    /// Packet type (`PKT_*` 1..=20).
    pub pkt_type: u16,
    /// Decrypted (or raw for auth packets) payload bytes.
    pub payload: Vec<u8>,
    /// Whether the frame carried a 4-byte `mars::lan_cs` outer length prefix.
    pub was_length_prefixed: bool,
}

/// Inspect a raw chat-migration QR URI without contacting the network.
pub fn inspect_migration_qr(raw_uri: &str) -> MigrationQrSummary {
    let trimmed = raw_uri.trim();
    let parsed = url::Url::parse(trimmed).ok();
    let is_migration = trimmed.starts_with("weixin://dl/chatmigrate")
        || trimmed.starts_with("wxchatmigrate://")
        || trimmed.contains("chatmigration");
    let host_hint = parsed.as_ref().and_then(|u| {
        u.query_pairs()
            .find(|(k, _)| matches!(k.as_ref(), "ip" | "host"))
            .map(|(_, v)| v.into_owned())
    });
    let port_hint = parsed.as_ref().and_then(|u| {
        u.query_pairs()
            .find(|(k, _)| k == "port")
            .and_then(|(_, v)| v.parse::<u16>().ok())
    });
    let session_id = parsed.as_ref().and_then(|u| {
        u.query_pairs()
            .find(|(k, _)| matches!(k.as_ref(), "id" | "session" | "ticket"))
            .map(|(_, v)| v.into_owned())
    });
    MigrationQrSummary {
        raw_uri: trimmed.to_owned(),
        protocol_kind: if is_migration {
            "WeChat LAN Migration".into()
        } else {
            "Unknown".into()
        },
        host_hint,
        port_hint,
        session_id,
        is_valid_migration_qr: is_migration,
    }
}

fn decode_packed_u32s(mut bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let mut at = 0usize;
        match p::read_varint(bytes, &mut at) {
            Ok(v) => {
                out.push(v as u32);
                bytes = &bytes[at..];
            }
            Err(_) => break,
        }
    }
    out
}

fn decode_connect_info_addr(raw: &[u8]) -> Option<ConnectInfoEndpoint> {
    let f = p::decode(raw).ok()?;
    let ip = opt_str(&f, 1).filter(|s| !s.is_empty())?;
    let mut ports = Vec::new();
    for field in &f {
        if field.number == 2 {
            match &field.value {
                p::Value::Varint(v) => {
                    if let Ok(port) = u16::try_from(*v) {
                        if port > 0 {
                            ports.push(port);
                        }
                    }
                }
                p::Value::Bytes(b) => {
                    for v in decode_packed_u32s(b) {
                        if let Ok(port) = u16::try_from(v) {
                            if port > 0 {
                                ports.push(port);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    (!ports.is_empty()).then_some(ConnectInfoEndpoint { ip, ports })
}

/// Encode a `getconnectinfo` (CGI 595) request payload.
pub fn encode_get_connect_info_request(state: &AccountState, raw_uri: &str) -> Result<Vec<u8>> {
    let trimmed = raw_uri.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 4096,
        "Migration QR URI is empty or exceeds limit"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, trimmed.as_bytes()),
    ])
}

/// Decode a `getconnectinfo` (CGI 595) response payload.
pub fn decode_get_connect_info_response(
    raw: &[u8],
    own_account: &str,
) -> Result<ResolvedConnectInfo> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Connect-info response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let id = opt_str(&f, 2).unwrap_or_default();
    let key_bytes = opt_bytes(&f, 3)
        .and_then(|b| p::decode(b).ok())
        .and_then(|kf| opt_bytes(&kf, 2).map(|s| s.to_vec()))
        .unwrap_or_default();
    ensure!(
        !id.is_empty() && !key_bytes.is_empty(),
        "Invalid migration connection credentials"
    );
    let addrs: Vec<ConnectInfoEndpoint> = repeated_bytes(&f, 8)
        .into_iter()
        .filter_map(decode_connect_info_addr)
        .collect();
    ensure!(!addrs.is_empty(), "No usable LAN endpoints returned");
    Ok(ResolvedConnectInfo {
        id,
        key: Zeroizing::new(key_bytes),
        hello: opt_str(&f, 4).unwrap_or_default(),
        ok: opt_str(&f, 5).unwrap_or_default(),
        conn_type: opt_u32(&f, 6).unwrap_or(0),
        addrs,
        resource: opt_str(&f, 9).unwrap_or_default(),
        pc_name: opt_str(&f, 10).unwrap_or_default(),
        pc_acct_name: opt_str(&f, 11).unwrap_or_default(),
        encry_flag: opt_u32(&f, 12).unwrap_or(0),
        scene: opt_u32(&f, 13).unwrap_or(0),
        data_size: opt_u64(&f, 14).unwrap_or(0),
        wifi_name: opt_str(&f, 15).unwrap_or_default(),
        own_account: own_account.to_owned(),
    })
}

/// Encode a `bakchatcreateqrcode` (CGI 704) request payload.
pub fn encode_bak_chat_create_qrcode_request(
    state: &AccountState,
    req: &CreateMigrationQrRequest,
) -> Result<Vec<u8>> {
    ensure!(
        !req.addrs.is_empty(),
        "At least one LAN endpoint is required"
    );
    let pc_name: String = if req.pc_name.trim().is_empty() {
        "Desktop".to_owned()
    } else {
        req.pc_name.trim().chars().take(128).collect()
    };
    let wifi: String = req.wifi_name.trim().chars().take(128).collect();
    let scene = if req.scene == 0 { 100 } else { req.scene };
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, req.addrs.len() as u64),
    ];
    for ep in &req.addrs {
        let mut host_fields = vec![p::bytes(1, ep.ip.as_bytes())];
        for &port in &ep.ports {
            host_fields.push(p::uint(2, u64::from(port)));
        }
        host_fields.push(p::uint(3, ep.ports.len() as u64));
        fields.push(p::bytes(3, &p::message(&host_fields)?));
    }
    fields.push(p::bytes(4, pc_name.as_bytes()));
    fields.push(p::bytes(5, state.own_username.as_bytes()));
    fields.push(p::uint(6, u64::from(scene)));
    if !wifi.is_empty() {
        fields.push(p::bytes(8, wifi.as_bytes()));
    }
    fields.push(p::int32(9, 1));
    p::message(&fields)
}

/// Decode a `bakchatcreateqrcode` (CGI 704) response (field 1 is `uint32 Ret`, not `BaseResponse`).
pub fn decode_bak_chat_create_qrcode_response(
    raw: &[u8],
    own_account: &str,
) -> Result<CreatedMigrationServerTicket> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Migration QR response exceeds limit"
    );
    let f = p::decode(raw)?;
    let ret = opt_u32(&f, 1).unwrap_or(1) as i32;
    ServiceRejected::check(Service::ChatMigration, ret)?;
    let qrcode_url = opt_str(&f, 3).unwrap_or_default();
    let key_bytes = opt_bytes(&f, 4)
        .and_then(|b| p::decode(b).ok())
        .and_then(|kf| opt_bytes(&kf, 2).map(|s| s.to_vec()))
        .unwrap_or_default();
    let hello = opt_str(&f, 5).unwrap_or_default();
    let ok = opt_str(&f, 6).unwrap_or_default();
    let encry_flag = opt_u32(&f, 7).unwrap_or(0);
    let id = opt_str(&f, 8).unwrap_or_default();
    let ticket = opt_str(&f, 9).unwrap_or_default();
    ensure!(
        !id.is_empty() && !key_bytes.is_empty() && !hello.is_empty() && !ok.is_empty(),
        "Server returned incomplete migration receiver ticket"
    );
    Ok(CreatedMigrationServerTicket {
        id,
        key: Zeroizing::new(key_bytes),
        hello,
        ok,
        encry_flag,
        qrcode_url,
        ticket,
        own_account: own_account.to_owned(),
    })
}

/// Compute the IEEE 802.3 CRC-32 checksum used in `GSMW` frames.
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Apply RC4 stream encryption/decryption (symmetric).
pub fn rc4_crypt(data: &[u8], key: &[u8]) -> Vec<u8> {
    if key.is_empty() || data.is_empty() {
        return data.to_vec();
    }
    let mut s = [0u8; 256];
    for (i, item) in s.iter_mut().enumerate() {
        *item = i as u8;
    }
    let mut j: usize = 0;
    for i in 0..256 {
        j = (j + usize::from(s[i]) + usize::from(key[i % key.len()])) & 0xff;
        s.swap(i, j);
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i: usize = 0;
    let mut j2: usize = 0;
    for &b in data {
        i = (i + 1) & 0xff;
        j2 = (j2 + usize::from(s[i])) & 0xff;
        s.swap(i, j2);
        let k = s[(usize::from(s[i]) + usize::from(s[j2])) & 0xff];
        out.push(b ^ k);
    }
    out
}

/// Decrypt AES-128-ECB ciphertext with optional PKCS#7 unpadding.
pub fn aes_128_ecb_decrypt(data: &[u8], key: &[u8], pkcs7_padding: bool) -> Option<Vec<u8>> {
    if key.len() < 16 || data.is_empty() || !data.len().is_multiple_of(16) {
        return None;
    }
    let cipher = Aes128::new_from_slice(&key[..16]).ok()?;
    let mut buf = data.to_vec();
    for chunk in buf.chunks_exact_mut(16) {
        let block = aes::Block::from_mut_slice(chunk);
        cipher.decrypt_block(block);
    }
    if pkcs7_padding {
        let pad = *buf.last()? as usize;
        if pad == 0 || pad > 16 || pad > buf.len() {
            return None;
        }
        if !buf[buf.len() - pad..]
            .iter()
            .all(|&b| usize::from(b) == pad)
        {
            return None;
        }
        buf.truncate(buf.len() - pad);
    }
    Some(buf)
}

/// Decrypt a `PKT_DATA_PUSH` fragment using size and CRC-32 verification heuristics.
pub fn decrypt_data_push_chunk(
    chunk: &[u8],
    key: &[u8],
    encry_flag: u32,
    fragment_size: usize,
    is_final: bool,
    checksum: u32,
) -> Vec<u8> {
    let matches_spec = |buf: &[u8]| -> bool {
        let size_ok = fragment_size == 0
            || buf.len() == fragment_size
            || (buf.len() - (buf.len() & 0xf)) + 16 == fragment_size;
        let crc_ok = checksum == 0 || crc32_ieee(buf) == checksum;
        size_ok && crc_ok
    };
    if encry_flag == 0 && matches_spec(chunk) {
        return chunk.to_vec();
    }
    if let Some(plain) = aes_128_ecb_decrypt(chunk, key, is_final) {
        if matches_spec(&plain) {
            return plain;
        }
    }
    if matches_spec(chunk) {
        return chunk.to_vec();
    }
    if let Some(plain) = aes_128_ecb_decrypt(chunk, key, !is_final) {
        if matches_spec(&plain) {
            return plain;
        }
    }
    if encry_flag != 0 {
        if let Some(plain) = aes_128_ecb_decrypt(chunk, key, is_final) {
            return plain;
        }
    }
    chunk.to_vec()
}

/// Encode a `GSMW` LAN migration frame, optionally wrapped with a 4-byte `mars::lan_cs` length prefix.
pub fn encode_gsmw_frame(
    seq: u32,
    pkt_type: u16,
    body: &[u8],
    key: &[u8],
    length_prefixed: bool,
) -> Result<Vec<u8>> {
    let payload = if pkt_type == PKT_AUTH_REQ || pkt_type == PKT_AUTH_RESP {
        body.to_vec()
    } else {
        rc4_crypt(body, key)
    };
    let total_len =
        u32::try_from(GSMW_HEADER_LEN + payload.len()).context("GSMW frame exceeds u32 length")?;
    let mut frame = Vec::with_capacity(GSMW_HEADER_LEN + payload.len());
    frame.extend_from_slice(GSMW_MAGIC);
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.extend_from_slice(&pkt_type.to_be_bytes());
    frame.extend_from_slice(&total_len.to_be_bytes());
    frame.extend_from_slice(&0u32.to_be_bytes());
    frame.extend_from_slice(&payload);
    let crc = crc32_ieee(&frame);
    frame[16..20].copy_from_slice(&crc.to_be_bytes());
    if !length_prefixed {
        return Ok(frame);
    }
    let outer_len = u32::try_from(frame.len() + 4).context("Length-prefixed frame exceeds u32")?;
    let mut out = Vec::with_capacity(4 + frame.len());
    out.extend_from_slice(&outer_len.to_be_bytes());
    out.extend_from_slice(&frame);
    Ok(out)
}

/// Decode one raw or 4-byte length-prefixed `GSMW` frame from an in-memory buffer.
pub fn decode_gsmw_frame(bytes: &[u8], key: &[u8]) -> Result<GsmwFrame> {
    ensure!(bytes.len() >= GSMW_HEADER_LEN, "Truncated GSMW frame");
    let (header, rest, was_length_prefixed, outer_len) = if &bytes[0..4] == GSMW_MAGIC {
        (
            &bytes[0..GSMW_HEADER_LEN],
            &bytes[GSMW_HEADER_LEN..],
            false,
            0usize,
        )
    } else {
        ensure!(
            bytes.len() >= 4 + GSMW_HEADER_LEN,
            "Truncated length-prefixed GSMW frame"
        );
        let outer = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        ensure!(
            (4 + GSMW_HEADER_LEN..=4 + MAX_FRAME_BYTES).contains(&outer) && outer <= bytes.len(),
            "Invalid outer GSMW frame length"
        );
        (
            &bytes[4..4 + GSMW_HEADER_LEN],
            &bytes[4 + GSMW_HEADER_LEN..outer],
            true,
            outer,
        )
    };
    ensure!(&header[0..4] == GSMW_MAGIC, "Invalid GSMW magic header");
    let seq = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    let version = u16::from_be_bytes([header[8], header[9]]);
    ensure!(version == 1, "Unsupported GSMW protocol version");
    let pkt_type = u16::from_be_bytes([header[10], header[11]]);
    let total_len = u32::from_be_bytes([header[12], header[13], header[14], header[15]]) as usize;
    ensure!(
        (GSMW_HEADER_LEN..=MAX_FRAME_BYTES).contains(&total_len),
        "Invalid GSMW frame total length"
    );
    if was_length_prefixed {
        ensure!(
            total_len == outer_len - 4,
            "Mismatched outer and inner GSMW frame lengths"
        );
    }
    let expected_crc = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);
    let payload_len = total_len - GSMW_HEADER_LEN;
    ensure!(rest.len() >= payload_len, "Truncated GSMW payload");
    let raw_payload = &rest[..payload_len];
    if expected_crc != 0 {
        let mut check = Vec::with_capacity(total_len);
        check.extend_from_slice(&header[0..16]);
        check.extend_from_slice(&0u32.to_be_bytes());
        check.extend_from_slice(raw_payload);
        ensure!(
            crc32_ieee(&check) == expected_crc,
            "GSMW CRC-32 checksum mismatch"
        );
    }
    let payload = if pkt_type == PKT_AUTH_REQ || pkt_type == PKT_AUTH_RESP {
        raw_payload.to_vec()
    } else {
        rc4_crypt(raw_payload, key)
    };
    Ok(GsmwFrame {
        seq,
        pkt_type,
        payload,
        was_length_prefixed,
    })
}
