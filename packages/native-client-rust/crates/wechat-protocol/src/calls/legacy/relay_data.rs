//! `VoipMultiRelayData`, `VoipAddrSet`, and `SyncKey` codecs for legacy VoIP.

use super::{
    super::signaling::{decode_fields, optional_u32},
    optional_i32_as_u32,
};
use crate::protobuf::{self as p, Value};
use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use zeroize::Zeroizing;

/// Relay and encryption parameters extracted from `VoipMultiRelayData`.
///
/// Key bytes intentionally have no `Debug` representation.
#[non_exhaustive]
#[derive(Clone)]
pub struct LegacyRelayData {
    /// Peer's 12-byte legacy `PeerId` when present.
    pub peer_id: Option<Vec<u8>>,
    /// Peer's legacy `CapInfo` bytes when present.
    pub cap_info: Option<Vec<u8>>,
    /// Server-assigned `SendingType` (`f3`).
    pub sending_type: Option<u32>,
    /// UDP relay server endpoints (`VoipSvrAddr`, `f4`).
    pub voip_svr_addrs: Vec<SocketAddr>,
    /// UDP punch/STUN endpoints (`PunchSvrAddr`, `f5`).
    pub punch_svr_addrs: Vec<SocketAddr>,
    /// TCP relay endpoints (`TcpSvrAddr`, `f12`).
    pub tcp_svr_addrs: Vec<SocketAddr>,
    /// Optional relay client head-signs buffer (`f10`).
    pub client_head_signs: Option<Vec<u8>>,
    /// Encryption strategy selector (`f18`: `0` for legacy XOR, `5` for `0x75`, `6` for `0x97`).
    pub encrypt_strategy: Option<u32>,
    /// 32-byte ChaCha20-Poly1305 media key (`f23`), if supplied.
    pub encrypt_key: Option<Zeroizing<Vec<u8>>>,
}

/// Merge an incoming `SyncKey` protobuf into the current `SyncKey` bytes,
/// retaining the highest value per numeric key.
pub fn merge_voip_sync_key(current: &[u8], incoming: &[u8]) -> Result<Vec<u8>> {
    let mut map = BTreeMap::<u32, u32>::new();
    for raw in [current, incoming] {
        if raw.is_empty() {
            continue;
        }
        let fields = decode_fields(raw)?;
        for field in fields.iter().filter(|f| f.number == 2) {
            let Value::Bytes(kv_raw) = &field.value else {
                bail!("Invalid VoipSyncKey KeyVal wire type");
            };
            let kv = decode_fields(kv_raw)?;
            let key = optional_u32(&kv, 1)?.unwrap_or(0);
            let val = optional_u32(&kv, 2)?.unwrap_or(0);
            map.entry(key)
                .and_modify(|existing| *existing = (*existing).max(val))
                .or_insert(val);
        }
    }
    if map.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::with_capacity(1 + map.len());
    parts.push(p::uint(1, map.len() as u64));
    for (key, val) in map {
        let kv = p::message(&[p::uint(1, u64::from(key)), p::uint(2, u64::from(val))])?;
        parts.push(p::bytes(2, &kv));
    }
    p::message(&parts)
}

/// Decode a `VoipMultiRelayData` protobuf message.
pub fn decode_multi_relay_data(raw: &[u8]) -> Result<LegacyRelayData> {
    let fields = decode_fields(raw)?;
    let peer_id = p::optional_data(&fields, 1)?
        .map(decode_relay_data_bytes)
        .transpose()?
        .filter(|bytes| !bytes.is_empty());
    let cap_info = p::optional_data(&fields, 2)?
        .map(decode_relay_data_bytes)
        .transpose()?
        .filter(|bytes| !bytes.is_empty());
    let sending_type = optional_i32_as_u32(&fields, 3)?;
    let voip_svr_addrs = p::optional_data(&fields, 4)?
        .map(decode_addr_set)
        .transpose()?
        .unwrap_or_default();
    let punch_svr_addrs = p::optional_data(&fields, 5)?
        .map(decode_addr_set)
        .transpose()?
        .unwrap_or_default();
    let client_head_signs = p::optional_data(&fields, 10)?
        .map(p::unbuffer)
        .transpose()?
        .filter(|bytes| !bytes.is_empty());
    let tcp_svr_addrs = p::optional_data(&fields, 12)?
        .map(decode_addr_set)
        .transpose()?
        .unwrap_or_default();
    let encrypt_strategy = optional_i32_as_u32(&fields, 18)?;
    let encrypt_key = p::optional_data(&fields, 23)?
        .map(p::unbuffer)
        .transpose()?
        .filter(|bytes| !bytes.is_empty())
        .map(Zeroizing::new);
    Ok(LegacyRelayData {
        peer_id,
        cap_info,
        sending_type,
        voip_svr_addrs,
        punch_svr_addrs,
        tcp_svr_addrs,
        client_head_signs,
        encrypt_strategy,
        encrypt_key,
    })
}

pub(super) fn encode_relay_data(kind: u32, payload: &[u8]) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(kind)),
        p::bytes(2, &p::buffer(payload)),
    ])
}

fn decode_relay_data_bytes(raw: &[u8]) -> Result<Vec<u8>> {
    let fields = decode_fields(raw)?;
    let Some(buf) = p::optional_data(&fields, 2)? else {
        return Ok(Vec::new());
    };
    p::unbuffer(buf)
}

fn decode_addr_set(raw: &[u8]) -> Result<Vec<SocketAddr>> {
    let fields = decode_fields(raw)?;
    let mut addrs = Vec::new();
    for field in fields.iter().filter(|f| f.number == 2) {
        let Value::Bytes(entry_raw) = &field.value else {
            bail!("Invalid VoipAddr wire type");
        };
        let entry = decode_fields(entry_raw)?;
        let port = optional_u32(&entry, 2)
            .ok()
            .flatten()
            .and_then(|value| u16::try_from(value).ok())
            .unwrap_or(0);
        if port == 0 {
            continue;
        }
        let ip = if let Some(text_raw) = p::optional_data(&entry, 3)? {
            std::str::from_utf8(text_raw)
                .ok()
                .filter(|text| !text.is_empty())
                .and_then(|text| text.parse::<IpAddr>().ok())
        } else {
            None
        }
        .or_else(|| {
            optional_i32_as_u32(&entry, 1)
                .ok()
                .flatten()
                .filter(|&raw_ip| raw_ip != 0)
                .map(|raw_ip| IpAddr::V4(Ipv4Addr::from(raw_ip)))
        });
        if let Some(ip) = ip {
            addrs.push(SocketAddr::new(ip, port));
        }
    }
    Ok(addrs)
}
