//! Static location XML builder, POI search (CGI 457), and live TrackRoom codecs (CGIs 490/491/492).

use super::parse_static_location;
use crate::client::{ordinary_identity, AccountState};
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[cfg(test)]
#[path = "location_track_tests.rs"]
mod tests;

/// CGI number for `getpoilist` (457).
pub const GET_POI_LIST_CGI: u16 = 457;
/// Short-link path for `getpoilist`.
pub const GET_POI_LIST_PATH: &str = "/cgi-bin/micromsg-bin/getpoilist";
/// CGI number for `jointrackroom` (490).
pub const ENTER_TRACK_ROOM_CGI: u16 = 490;
/// Short-link path for `jointrackroom`.
pub const ENTER_TRACK_ROOM_PATH: &str = "/cgi-bin/micromsg-bin/jointrackroom";
/// CGI number for `exittrackroom` (491).
pub const EXIT_TRACK_ROOM_CGI: u16 = 491;
/// Short-link path for `exittrackroom`.
pub const EXIT_TRACK_ROOM_PATH: &str = "/cgi-bin/micromsg-bin/exittrackroom";
/// CGI number for `refreshtrackroom` (492).
pub const REFRESH_TRACK_ROOM_CGI: u16 = 492;
/// Short-link path for `refreshtrackroom`.
pub const REFRESH_TRACK_ROOM_PATH: &str = "/cgi-bin/micromsg-bin/refreshtrackroom";

/// One point-of-interest item returned by `getpoilist` (CGI 457).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PoiItem {
    /// Display name of the place.
    pub name: String,
    /// Formatted address string.
    pub address: String,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
    /// Optional building or place identifier.
    pub poi_id: Option<String>,
}

/// Paginated response from `getpoilist` (CGI 457).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PoiListResult {
    /// Returned POI items.
    pub items: Vec<PoiItem>,
    /// Whether no further pages remain.
    pub is_end: bool,
}

/// One participant's live position in a TrackRoom session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackParticipant {
    /// Participant username.
    pub username: String,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
    /// Heading in degrees.
    pub heading: f64,
}

/// Decoded live TrackRoom state from `refreshtrackroom` (CGI 492).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackRoomState {
    /// Active TrackRoom session identifier.
    pub track_room_id: String,
    /// Number of online participants in the room.
    pub online_user_count: u32,
    /// Recommended refresh interval in seconds (clamped to `2..=30`).
    pub refresh_interval_secs: u32,
    /// Latest reported participant positions.
    pub participants: Vec<TrackParticipant>,
}

/// Parameters for `refreshtrackroom` (CGI 492).
#[derive(Debug, Clone, PartialEq)]
pub struct RefreshTrackRoomRequest {
    /// Active TrackRoom session identifier.
    pub track_room_id: String,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
    /// Heading in degrees.
    pub heading: f64,
    /// Caller timestamp in Unix seconds.
    pub timestamp: u32,
    /// Refresh type flag (typically `0` or `1`).
    pub refresh_type: i32,
}

fn double(number: u32, value: f64) -> Vec<u8> {
    let mut out = p::varint((u64::from(number) << 3) | 1);
    out.extend_from_slice(&value.to_le_bytes());
    out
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

fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v as u32),
            _ => None,
        })
}

fn opt_f64(fields: &[p::Field], number: u32) -> Result<Option<f64>> {
    Ok(match p::optional(fields, number)? {
        Some(p::Value::Fixed64(bytes)) => Some(f64::from_le_bytes(*bytes)),
        Some(p::Value::Fixed32(bytes)) => Some(f64::from(f32::from_le_bytes(*bytes))),
        _ => None,
    })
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
    ServiceRejected::check(Service::Location, p::base_code(fields)?)
}

fn escape_xml_attr(value: &str) -> Result<String> {
    let trimmed = value.trim();
    ensure!(
        !trimmed.chars().any(char::is_control) && trimmed.len() <= 2048,
        "Invalid location attribute text"
    );
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    Ok(out)
}

/// Build and validate a type-48 static location XML message body.
pub fn build_static_location_xml(
    latitude: f64,
    longitude: f64,
    scale: i32,
    name: &str,
    address: &str,
    poi_id: Option<&str>,
) -> Result<String> {
    ensure!(
        latitude.is_finite()
            && longitude.is_finite()
            && (-90.0..=90.0).contains(&latitude)
            && (-180.0..=180.0).contains(&longitude),
        "Invalid location coordinates"
    );
    let safe_name = escape_xml_attr(if name.trim().is_empty() {
        "Location"
    } else {
        name
    })?;
    let safe_addr = if address.trim().is_empty() {
        safe_name.clone()
    } else {
        escape_xml_attr(address)?
    };
    let safe_scale = scale.clamp(1, 20);
    let poi_attr = match poi_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => format!(" poiid=\"{}\"", escape_xml_attr(id)?),
        None => String::new(),
    };
    let xml = format!(
        "<msg><location x=\"{latitude:.6}\" y=\"{longitude:.6}\" scale=\"{safe_scale}\" \
         label=\"{safe_addr}\" poiname=\"{safe_name}\" maptype=\"0\"{poi_attr}/></msg>"
    );
    ensure!(
        parse_static_location(&xml).is_some(),
        "Generated location XML failed validation"
    );
    Ok(xml)
}

/// Encode a `getpoilist` (CGI 457) request payload.
pub fn encode_get_poi_list(
    state: &AccountState,
    latitude: f64,
    longitude: f64,
    keyword: &str,
    scene: u32,
    op_code: u32,
) -> Result<Vec<u8>> {
    ensure!(
        latitude.is_finite() && longitude.is_finite(),
        "Invalid coordinates"
    );
    let kw = keyword.trim();
    ensure!(kw.len() <= 128, "POI keyword exceeds length limit");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(scene)),
        p::uint(3, u64::from(op_code)),
        p::bytes(4, kw.as_bytes()),
        p::bytes(5, &p::buffer(&[])),
        double(6, longitude),
        double(7, latitude),
        double(8, longitude),
        double(9, latitude),
        p::uint(10, 1),
        double(11, 16.0),
    ])
}

/// Decode a `getpoilist` (CGI 457) response payload.
pub fn decode_get_poi_list(raw: &[u8]) -> Result<PoiListResult> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "POI response exceeds limit");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let is_end = opt_u32(&f, 5).unwrap_or(1) != 0;
    let mut items = Vec::new();
    for entry in repeated_bytes(&f, 3) {
        let pf = p::decode(entry)?;
        let name = opt_str(&pf, 1).unwrap_or_default();
        let address = opt_str(&pf, 2).unwrap_or_default();
        let lon = opt_f64(&pf, 3)?.unwrap_or(0.0);
        let lat = opt_f64(&pf, 4)?.unwrap_or(0.0);
        let poi_id = opt_str(&pf, 14).or_else(|| opt_str(&pf, 5));
        if !name.is_empty() && lat.is_finite() && lon.is_finite() {
            items.push(PoiItem {
                name,
                address,
                latitude: lat,
                longitude: lon,
                poi_id,
            });
        }
    }
    Ok(PoiListResult { items, is_end })
}

/// Canonicalize a TrackRoom chat name (lexicographical concatenation for 1:1 chats).
pub fn canonical_track_room_chatname(own_username: &str, chat_name: &str) -> String {
    let chat = chat_name.trim();
    let own = own_username.trim();
    if chat.contains("@chatroom") || own.is_empty() {
        return chat.to_owned();
    }
    if chat < own {
        format!("{chat}{own}")
    } else {
        format!("{own}{chat}")
    }
}

/// Encode a `jointrackroom` (CGI 490) request payload.
pub fn encode_enter_track_room(
    state: &AccountState,
    chat_name: &str,
    scene: u32,
) -> Result<Vec<u8>> {
    ordinary_identity(chat_name)?;
    let room_chatname = canonical_track_room_chatname(&state.own_username, chat_name);
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room_chatname.as_bytes()),
        p::uint(3, u64::from(scene)),
    ])
}

/// Decode a `jointrackroom` (CGI 490) response and return the `track_room_id`.
pub fn decode_enter_track_room(raw: &[u8]) -> Result<String> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "TrackRoom response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let id = opt_str(&f, 2).unwrap_or_default();
    ensure!(!id.is_empty(), "Empty TrackRoom ID in response");
    Ok(id)
}

/// Encode a `refreshtrackroom` (CGI 492) request payload.
pub fn encode_refresh_track_room(
    state: &AccountState,
    req: &RefreshTrackRoomRequest,
) -> Result<Vec<u8>> {
    let room_id = req.track_room_id.trim();
    ensure!(!room_id.is_empty(), "TrackRoom ID must not be empty");
    ensure!(
        req.latitude.is_finite() && req.longitude.is_finite() && req.heading.is_finite(),
        "Invalid TrackRoom coordinates"
    );
    let pos_item = p::message(&[
        double(1, req.latitude),
        double(2, req.longitude),
        double(3, req.heading),
    ])?;
    let user_pos = p::message(&[
        p::bytes(1, state.own_username.as_bytes()),
        p::bytes(2, &pos_item),
    ])?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room_id.as_bytes()),
        p::int32(3, req.refresh_type),
        p::bytes(4, &user_pos),
        p::uint(5, u64::from(req.timestamp)),
    ])
}

/// Decode a `refreshtrackroom` (CGI 492) response payload.
pub fn decode_refresh_track_room(raw: &[u8], track_room_id: &str) -> Result<TrackRoomState> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "TrackRoom response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let refresh_time = opt_u32(&f, 5).unwrap_or(5).clamp(2, 30);
    let mut online_user_count = opt_u32(&f, 7).unwrap_or(0);
    let mut participants = Vec::new();
    for item in repeated_bytes(&f, 3) {
        let uf = p::decode(item)?;
        let username = opt_str(&uf, 1).unwrap_or_default();
        if let Some(pos_bytes) = opt_bytes(&uf, 2) {
            let pf = p::decode(pos_bytes)?;
            let lat = opt_f64(&pf, 1)?.unwrap_or(0.0);
            let lon = opt_f64(&pf, 2)?.unwrap_or(0.0);
            let heading = opt_f64(&pf, 3)?.unwrap_or(0.0);
            if !username.is_empty() && lat.is_finite() && lon.is_finite() {
                participants.push(TrackParticipant {
                    username,
                    latitude: lat,
                    longitude: lon,
                    heading,
                });
            }
        }
    }
    if online_user_count == 0 && !participants.is_empty() {
        online_user_count = participants.len() as u32;
    }
    Ok(TrackRoomState {
        track_room_id: track_room_id.to_owned(),
        online_user_count,
        refresh_interval_secs: refresh_time,
        participants,
    })
}

/// Encode an `exittrackroom` (CGI 491) request payload.
pub fn encode_exit_track_room(
    state: &AccountState,
    track_room_id: &str,
    scene: u32,
) -> Result<Vec<u8>> {
    let room_id = track_room_id.trim();
    ensure!(!room_id.is_empty(), "TrackRoom ID must not be empty");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room_id.as_bytes()),
        p::uint(3, u64::from(scene)),
    ])
}

/// Decode an `exittrackroom` (CGI 491) response and return whether the server flagged completion.
pub fn decode_exit_track_room(raw: &[u8]) -> Result<bool> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "TrackRoom exit response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(opt_u32(&f, 3).unwrap_or(0) != 0)
}
