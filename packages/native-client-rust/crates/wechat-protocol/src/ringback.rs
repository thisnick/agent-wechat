//! WeChat RingBack (`*ringback`) discovery, search, detail, history, and friend ringtone codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `getrecommendringback` (4215).
pub const GET_RECOMMEND_RINGBACK_CGI: u16 = 4215;
/// Short-link path for `getrecommendringback`.
pub const GET_RECOMMEND_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/getrecommendringback";
/// CGI number for `searchringback` (6442).
pub const SEARCH_RINGBACK_CGI: u16 = 6442;
/// Short-link path for `searchringback`.
pub const SEARCH_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/searchringback";
/// CGI number for `getmyringback` (5830).
pub const GET_MY_RINGBACK_CGI: u16 = 5830;
/// Short-link path for `getmyringback`.
pub const GET_MY_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/getmyringback";
/// CGI number for `getallfriendringback` (497).
pub const GET_ALL_FRIEND_RINGBACK_CGI: u16 = 497;
/// Short-link path for `getallfriendringback`.
pub const GET_ALL_FRIEND_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/getallfriendringback";
/// CGI number for `gethistoryringback` (7043).
pub const GET_HISTORY_RINGBACK_CGI: u16 = 7043;
/// Short-link path for `gethistoryringback`.
pub const GET_HISTORY_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/gethistoryringback";
/// CGI number for `setringback` (5279).
pub const SET_RINGBACK_CGI: u16 = 5279;
/// Short-link path for `setringback`.
pub const SET_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/setringback";
/// CGI number for `deletehistoryringback` (9240).
pub const DELETE_HISTORY_RINGBACK_CGI: u16 = 9240;
/// Short-link path for `deletehistoryringback`.
pub const DELETE_HISTORY_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/deletehistoryringback";
/// CGI number for `clearallhistoryringback` (11190).
pub const CLEAR_ALL_HISTORY_RINGBACK_CGI: u16 = 11190;
/// Short-link path for `clearallhistoryringback`.
pub const CLEAR_ALL_HISTORY_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/clearallhistoryringback";
/// CGI number for `getringbackdetail` (6296).
pub const GET_RINGBACK_DETAIL_CGI: u16 = 6296;
/// Short-link path for `getringbackdetail`.
pub const GET_RINGBACK_DETAIL_PATH: &str = "/cgi-bin/micromsg-bin/getringbackdetail";
/// CGI number for `getfriendringback` (6619).
pub const GET_FRIEND_RINGBACK_CGI: u16 = 6619;
/// Short-link path for `getfriendringback`.
pub const GET_FRIEND_RINGBACK_PATH: &str = "/cgi-bin/micromsg-bin/getfriendringback";

/// One ringtone entry (music or Finder-backed).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RingBackItem {
    /// Song ID (type 1) or Finder object ID (type 2).
    pub ring_id: String,
    /// `1` for music, `2` for Finder video.
    pub ring_type: u32,
    /// Ringtone title.
    pub title: String,
    /// Artist or creator name.
    pub author: String,
    /// Optional cover image URL.
    pub cover_url: Option<String>,
    /// Optional audio stream URL.
    pub audio_url: Option<String>,
    /// Clip duration in milliseconds.
    pub duration_ms: u32,
    /// Number of users using this ringtone.
    pub setting_count: u32,
    /// Friend username for exclusive ringtones.
    pub friend_username: Option<String>,
    /// Finder nonce ID (for type 2 ringtones).
    #[serde(default)]
    pub finder_nonce_id: Option<String>,
    /// Clip start offset in seconds.
    #[serde(default)]
    pub start_ts: u32,
    /// Clip end offset in seconds.
    #[serde(default)]
    pub end_ts: u32,
    /// History update timestamp in Unix seconds.
    #[serde(default)]
    pub update_time: u32,
    /// Server pagination sequence.
    #[serde(default)]
    pub seq: u64,
    /// Whether the server marked this ringtone as invalid/unavailable.
    #[serde(default)]
    pub is_invalid: bool,
    /// Finder creator username, if known.
    #[serde(default)]
    pub finder_username: Option<String>,
    /// Whether this ringtone is assigned exclusively to a friend.
    #[serde(default)]
    pub is_exclusive: bool,
}

/// Reply payload returned by RingBack operations.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RingBackReply {
    /// Returned ringtone items.
    pub items: Vec<RingBackItem>,
    /// Whether a mutation succeeded.
    pub set_ok: Option<bool>,
    /// Whether more pages exist.
    #[serde(default)]
    pub has_more: bool,
    /// Offset for the next search/recommend page.
    #[serde(default)]
    pub next_offset: u32,
    /// Sequence cursor for the next history/friends page.
    #[serde(default)]
    pub next_seq: u64,
}

fn opt_str(fields: &[p::Field], num: u32) -> Result<Option<String>> {
    match p::optional_data(fields, num)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
        _ => Ok(None),
    }
}

fn opt_u32(fields: &[p::Field], num: u32) -> Result<Option<u32>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v as u32)),
        _ => Ok(None),
    }
}

fn opt_u64(fields: &[p::Field], num: u32) -> Result<Option<u64>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

fn repeated_bytes(fields: &[p::Field], num: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter(|f| f.number == num)
        .filter_map(|f| match &f.value {
            p::Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::RingBack, p::base_code(fields)?)
}

fn decode_music_detail(
    mb: &[u8],
    rtype: u32,
    is_invalid: bool,
    friend: Option<String>,
) -> Option<RingBackItem> {
    let mf = p::decode(mb).ok()?;
    let sid = p::optional_data(&mf, 1)
        .ok()
        .flatten()
        .and_then(|rb| p::decode(rb).ok())
        .and_then(|rf| {
            opt_u32(&rf, 1)
                .ok()
                .flatten()
                .map(|v| v.to_string())
                .or_else(|| opt_str(&rf, 1).ok().flatten())
        })
        .unwrap_or_default();
    let title = opt_str(&mf, 2).ok().flatten().unwrap_or_default();
    if title.is_empty() && sid.is_empty() {
        return None;
    }
    let author = repeated_bytes(&mf, 3)
        .into_iter()
        .filter_map(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    let raw_duration = opt_u64(&mf, 6).ok().flatten().unwrap_or(0);
    let duration_ms = if raw_duration > 0 && raw_duration < 1000 {
        (raw_duration * 1000) as u32
    } else {
        raw_duration.min(u64::from(u32::MAX)) as u32
    };
    let is_exclusive = friend.is_some();
    Some(RingBackItem {
        ring_id: if sid.is_empty() { title.clone() } else { sid },
        ring_type: if rtype == 0 { 1 } else { rtype },
        title,
        author,
        cover_url: opt_str(&mf, 4).ok().flatten(),
        audio_url: opt_str(&mf, 5).ok().flatten(),
        duration_ms,
        setting_count: opt_u64(&mf, 9)
            .ok()
            .flatten()
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32,
        friend_username: friend,
        is_invalid,
        is_exclusive,
        ..Default::default()
    })
}

fn decode_finder_detail(
    fb: &[u8],
    is_invalid: bool,
    friend: Option<String>,
) -> Option<RingBackItem> {
    let ff = p::decode(fb).ok()?;
    let inner = p::optional_data(&ff, 1)
        .ok()
        .flatten()
        .and_then(|rb| p::decode(rb).ok());
    let fid = inner
        .as_ref()
        .and_then(|rf| opt_u64(rf, 1).ok().flatten())
        .map(|v| v.to_string())
        .unwrap_or_default();
    let finder_nonce_id = inner.as_ref().and_then(|rf| opt_str(rf, 2).ok().flatten());
    let bgm = p::optional_data(&ff, 17)
        .ok()
        .flatten()
        .and_then(|b| p::decode(b).ok());
    let title = opt_str(&ff, 14)
        .ok()
        .flatten()
        .or_else(|| bgm.as_ref().and_then(|nf| opt_str(nf, 1).ok().flatten()))
        .or_else(|| opt_str(&ff, 5).ok().flatten())
        .unwrap_or_default();
    let author = opt_str(&ff, 4)
        .ok()
        .flatten()
        .or_else(|| bgm.as_ref().and_then(|nf| opt_str(nf, 2).ok().flatten()))
        .unwrap_or_default();
    let is_exclusive = friend.is_some();
    Some(RingBackItem {
        ring_id: fid,
        ring_type: 2,
        title,
        author,
        cover_url: opt_str(&ff, 3).ok().flatten(),
        setting_count: opt_u64(&ff, 9)
            .ok()
            .flatten()
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32,
        friend_username: friend,
        finder_nonce_id,
        is_invalid,
        finder_username: opt_str(&ff, 8).ok().flatten(),
        is_exclusive,
        ..Default::default()
    })
}

fn decode_ringback_detail(bytes: &[u8], friend: Option<String>) -> Option<RingBackItem> {
    let df = p::decode(bytes).ok()?;
    let rtype = opt_u32(&df, 1).ok().flatten().unwrap_or(1);
    let is_invalid = opt_u32(&df, 5).ok().flatten().unwrap_or(0) != 0;
    if let Ok(Some(mb)) = p::optional_data(&df, 2) {
        if let Some(it) = decode_music_detail(mb, rtype, is_invalid, friend.clone()) {
            return Some(it);
        }
    }
    if let Ok(Some(fb)) = p::optional_data(&df, 3) {
        return decode_finder_detail(fb, is_invalid, friend);
    }
    None
}

fn encode_music_or_finder_parts(
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
) -> Result<(u32, Vec<u8>)> {
    let rtype = if ring_type == 2 { 2 } else { 1 };
    let inner = if rtype == 2 {
        let oid = ring_id.trim().parse::<u64>().unwrap_or(0);
        let mut fields = vec![p::uint(1, oid)];
        if let Some(nonce) = finder_nonce_id.map(str::trim).filter(|s| !s.is_empty()) {
            fields.push(p::bytes(2, nonce.as_bytes()));
        }
        p::message(&fields)?
    } else {
        let sid = ring_id.trim().parse::<u32>().unwrap_or(0);
        p::message(&[p::uint(1, u64::from(sid))])?
    };
    Ok((rtype, inner))
}

fn encode_ringback_pb(
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
    start_ts: u32,
    end_ts: u32,
) -> Result<Vec<u8>> {
    let (rtype, inner) = encode_music_or_finder_parts(ring_type, ring_id, finder_nonce_id)?;
    let mut fields = vec![p::uint(1, u64::from(rtype))];
    if start_ts > 0 {
        fields.push(p::uint(2, u64::from(start_ts)));
    }
    if end_ts > 0 {
        fields.push(p::uint(3, u64::from(end_ts)));
    }
    fields.push(p::bytes(if rtype == 2 { 5 } else { 4 }, &inner));
    p::message(&fields)
}

fn encode_simple_ringback_pb(
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
) -> Result<Vec<u8>> {
    let (rtype, inner) = encode_music_or_finder_parts(ring_type, ring_id, finder_nonce_id)?;
    p::message(&[
        p::uint(1, u64::from(rtype)),
        p::bytes(if rtype == 2 { 3 } else { 2 }, &inner),
    ])
}

/// Encode `GetRecommendRingBackRequest` (CGI 4215).
pub fn encode_recommend_ringback_request(account: &AccountState, offset: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let pull_type = u64::from(offset != 0);
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(offset)),
        p::bytes(3, b"ringback-rec"),
        p::uint(4, pull_type),
        p::uint(5, 1),
    ])
}

/// Decode `GetRecommendRingBackResponse` (CGI 4215).
pub fn decode_recommend_ringback_response(raw: &[u8], req_offset: u32) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let has_more = opt_u32(&f, 2)?.unwrap_or(0) != 0;
    let mut max_offset = req_offset;
    let mut items = Vec::new();
    for ib in repeated_bytes(&f, 3) {
        if let Ok(inf) = p::decode(ib) {
            if let Some(item_off) = opt_u32(&inf, 1).ok().flatten() {
                max_offset = max_offset.max(item_off);
            }
            if let Some(it) = p::optional_data(&inf, 2)
                .ok()
                .flatten()
                .or_else(|| p::optional_data(&inf, 1).ok().flatten())
                .and_then(|db| decode_ringback_detail(db, None))
            {
                items.push(it);
                continue;
            }
        }
        if let Some(it) = decode_ringback_detail(ib, None) {
            items.push(it);
        }
    }
    let next_offset = if max_offset > req_offset {
        max_offset
    } else {
        req_offset.saturating_add(items.len() as u32)
    };
    Ok(RingBackReply {
        items,
        has_more,
        next_offset,
        ..Default::default()
    })
}

/// Encode `SearchRingBackRequest` (CGI 6442).
pub fn encode_search_ringback_request(
    account: &AccountState,
    query: &str,
    offset: u32,
    request_id: u64,
) -> Result<Vec<u8>> {
    let q = query.trim();
    ensure!(!q.is_empty(), "Search query must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, q.as_bytes()),
        p::uint(3, u64::from(offset)),
        p::bytes(4, b"ringback-search"),
        p::uint(5, request_id),
    ])
}

/// Decode `SearchRingBackResponse` (CGI 6442).
pub fn decode_search_ringback_response(raw: &[u8], req_offset: u32) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let has_more = opt_u32(&f, 2)?.unwrap_or(0) != 0;
    let mut max_offset = req_offset;
    let mut items = Vec::new();
    for ib in repeated_bytes(&f, 3) {
        if let Ok(sf) = p::decode(ib) {
            if let Some(item_off) = opt_u32(&sf, 2).ok().flatten() {
                max_offset = max_offset.max(item_off);
            }
            if let Some(it) = p::optional_data(&sf, 1)
                .ok()
                .flatten()
                .and_then(|db| decode_ringback_detail(db, None))
            {
                items.push(it);
            }
        }
    }
    let next_offset = if max_offset > req_offset {
        max_offset
    } else {
        req_offset.saturating_add(items.len() as u32)
    };
    Ok(RingBackReply {
        items,
        has_more,
        next_offset,
        ..Default::default()
    })
}

/// Encode `GetMyRingBackRequest` (CGI 5830).
pub fn encode_my_ringback_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base)])
}

/// Decode `GetMyRingBackResponse` (CGI 5830).
pub fn decode_my_ringback_response(raw: &[u8]) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut items = Vec::new();
    if let Ok(Some(eb)) = p::optional_data(&f, 2) {
        if let Ok(ef) = p::decode(eb) {
            let s_ts = opt_u32(&ef, 2).ok().flatten().unwrap_or(0);
            let e_ts = opt_u32(&ef, 3).ok().flatten().unwrap_or(0);
            if let Some(mut it) = p::optional_data(&ef, 1)
                .ok()
                .flatten()
                .and_then(|db| decode_ringback_detail(db, None))
            {
                it.start_ts = s_ts;
                it.end_ts = e_ts;
                items.push(it);
            }
        }
    }
    Ok(RingBackReply {
        items,
        ..Default::default()
    })
}

/// Encode `GetAllFriendRingBackRequest` (CGI 497) or `GetHistoryRingBackRequest` (CGI 7043).
pub fn encode_ringback_seq_request(account: &AccountState, cli_min_seq: u64) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(2, cli_min_seq)])
}

/// Decode `GetAllFriendRingBackResponse` (CGI 497).
pub fn decode_all_friend_ringback_response(raw: &[u8]) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let has_more = opt_u32(&f, 2)?.unwrap_or(0) != 0;
    let mut next_seq = 0u64;
    let mut items = Vec::new();
    for ib in repeated_bytes(&f, 3) {
        if let Ok(inf) = p::decode(ib) {
            let friend = opt_str(&inf, 1)?;
            let seq = opt_u64(&inf, 4).ok().flatten().unwrap_or(0);
            if seq > 0 && (next_seq == 0 || seq < next_seq) {
                next_seq = seq;
            }
            let (start_ts, end_ts) = p::optional_data(&inf, 2)
                .ok()
                .flatten()
                .and_then(|rb| p::decode(rb).ok())
                .map(|rf| {
                    (
                        opt_u32(&rf, 2).ok().flatten().unwrap_or(0),
                        opt_u32(&rf, 3).ok().flatten().unwrap_or(0),
                    )
                })
                .unwrap_or((0, 0));
            if let Some(mut it) = p::optional_data(&inf, 3)
                .ok()
                .flatten()
                .and_then(|db| decode_ringback_detail(db, friend.clone()))
                .or_else(|| {
                    p::optional_data(&inf, 2)
                        .ok()
                        .flatten()
                        .and_then(|db| decode_ringback_detail(db, friend))
                })
            {
                it.start_ts = start_ts;
                it.end_ts = end_ts;
                it.seq = seq;
                it.is_exclusive = true;
                items.push(it);
            }
        }
    }
    Ok(RingBackReply {
        items,
        has_more,
        next_seq,
        ..Default::default()
    })
}

/// Decode `GetHistoryRingBackResponse` (CGI 7043).
pub fn decode_history_ringback_response(raw: &[u8]) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let has_more = opt_u32(&f, 2)?.unwrap_or(0) != 0;
    let mut next_seq = 0u64;
    let mut items = Vec::new();
    for ib in repeated_bytes(&f, 3) {
        if let Ok(inf) = p::decode(ib) {
            let update_time = opt_u32(&inf, 2).ok().flatten().unwrap_or(0);
            let seq = opt_u64(&inf, 3).ok().flatten().unwrap_or(0);
            if seq > 0 && (next_seq == 0 || seq < next_seq) {
                next_seq = seq;
            }
            if let Some(mut it) = p::optional_data(&inf, 1)
                .ok()
                .flatten()
                .or_else(|| p::optional_data(&inf, 2).ok().flatten())
                .and_then(|db| decode_ringback_detail(db, None))
            {
                it.update_time = update_time;
                it.seq = seq;
                items.push(it);
            }
        }
    }
    Ok(RingBackReply {
        items,
        has_more,
        next_seq,
        ..Default::default()
    })
}

/// Encode `GetFriendRingBackRequest` (CGI 6619).
pub fn encode_friend_ringback_request(
    account: &AccountState,
    username: &str,
    is_sender: bool,
) -> Result<Vec<u8>> {
    let uname = username.trim();
    ensure!(!uname.is_empty(), "Username must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, uname.as_bytes()),
        p::uint(3, u64::from(is_sender)),
    ])
}

fn decode_friend_entry(
    bytes: &[u8],
    friend: Option<String>,
    is_exclusive: bool,
) -> Option<RingBackItem> {
    let inf = p::decode(bytes).ok()?;
    let (start_ts, end_ts) = p::optional_data(&inf, 1)
        .ok()
        .flatten()
        .and_then(|rb| p::decode(rb).ok())
        .map(|rf| {
            (
                opt_u32(&rf, 2).ok().flatten().unwrap_or(0),
                opt_u32(&rf, 3).ok().flatten().unwrap_or(0),
            )
        })
        .unwrap_or((0, 0));
    let mut item = p::optional_data(&inf, 2)
        .ok()
        .flatten()
        .and_then(|db| decode_ringback_detail(db, friend))?;
    if item.is_invalid {
        return None;
    }
    item.start_ts = start_ts;
    item.end_ts = end_ts;
    item.is_exclusive = is_exclusive;
    Some(item)
}

/// Decode `GetFriendRingBackResponse` (CGI 6619).
pub fn decode_friend_ringback_response(raw: &[u8], peer_username: &str) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut items = Vec::new();
    if let Ok(Some(fb)) = p::optional_data(&f, 2) {
        if let Some(it) = decode_friend_entry(fb, Some(peer_username.to_owned()), true) {
            items.push(it);
        }
    }
    if let Ok(Some(gb)) = p::optional_data(&f, 3) {
        if let Some(it) = decode_friend_entry(gb, None, false) {
            items.push(it);
        }
    }
    Ok(RingBackReply {
        items,
        ..Default::default()
    })
}

/// Encode `GetRingBackDetailRequest` (CGI 6296).
pub fn encode_ringback_detail_request(
    account: &AccountState,
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
) -> Result<Vec<u8>> {
    ensure!(!ring_id.trim().is_empty(), "Ring ID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let simple = encode_simple_ringback_pb(ring_type, ring_id, finder_nonce_id)?;
    p::message(&[p::bytes(1, &base), p::bytes(2, &simple)])
}

/// Decode `GetRingBackDetailResponse` (CGI 6296).
pub fn decode_ringback_detail_response(raw: &[u8]) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let items = p::optional_data(&f, 2)?
        .and_then(|db| decode_ringback_detail(db, None))
        .into_iter()
        .collect();
    Ok(RingBackReply {
        items,
        ..Default::default()
    })
}

/// Encode `SetRingBackRequest` (CGI 5279).
#[allow(clippy::too_many_arguments)]
pub fn encode_set_ringback_request(
    account: &AccountState,
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
    friend_username: Option<&str>,
    start_ts: u32,
    end_ts: u32,
    is_reset: bool,
) -> Result<Vec<u8>> {
    if !is_reset {
        ensure!(!ring_id.trim().is_empty(), "Ring ID must not be empty");
    }
    let uname = friend_username.unwrap_or("").trim();
    let scope_type = if uname.is_empty() { 1u64 } else { 3u64 };
    let op_type = if is_reset { 2u64 } else { 1u64 };
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let inner = encode_ringback_pb(ring_type, ring_id, finder_nonce_id, start_ts, end_ts)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::uint(2, scope_type),
        p::bytes(3, &inner),
        p::uint(5, op_type),
    ];
    if !uname.is_empty() {
        parts.push(p::bytes(4, uname.as_bytes()));
    }
    p::message(&parts)
}

/// Encode `DeleteHistoryRingBackRequest` (CGI 9240).
pub fn encode_delete_history_ringback_request(
    account: &AccountState,
    ring_type: u32,
    ring_id: &str,
    finder_nonce_id: Option<&str>,
) -> Result<Vec<u8>> {
    ensure!(!ring_id.trim().is_empty(), "Ring ID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let simple = encode_simple_ringback_pb(ring_type, ring_id, finder_nonce_id)?;
    let info = p::message(&[p::bytes(1, &simple)])?;
    p::message(&[p::bytes(1, &base), p::bytes(2, &info)])
}

/// Encode `ClearAllHistoryRingBackRequest` (CGI 11190).
pub fn encode_clear_all_history_ringback_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base)])
}

/// Decode a mutation response for `setringback`, `deletehistoryringback`, or `clearallhistoryringback`.
pub fn decode_ringback_ok_response(raw: &[u8]) -> Result<RingBackReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "RingBack reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(RingBackReply {
        set_ok: Some(true),
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "ringback_tests.rs"]
mod tests;
