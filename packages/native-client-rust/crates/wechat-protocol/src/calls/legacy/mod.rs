//! Offline codecs for legacy VoIP (`<voipinvitemsg>`) invitations and MMTLS
//! signaling CGIs (`voipack`, `voipanswer`, `voipsync`, `voipheartbeat`,
//! `voipshutdown`).
//!
//! Decoding or encoding these messages starts no network I/O and grants no
//! account or call authority. The embedding actor owns freshness checks,
//! identity binding, call fencing and media key lifecycle.

mod relay_data;
#[cfg(test)]
mod tests;

pub use relay_data::{decode_multi_relay_data, merge_voip_sync_key, LegacyRelayData};

use super::signaling::{decode_fields, MAX_SIGNALING_BYTES};
use crate::{
    protobuf::{self as p, Field, Value},
    wire::{base_request, AddMessage},
    AccountState,
};
use anyhow::{bail, ensure, Context, Result};
use relay_data::encode_relay_data;

/// `AddMsg` message type carrying legacy VoIP invitations and call bubbles.
pub const VOIP_INVITE_MESSAGE_TYPE: i32 = 50;

/// Default 36-byte legacy VoIP capability structure advertised in `VoipAck` and
/// `VoipAnswer` (`VoipRelayData` type `3`), advertising both wideband SILK
/// (`0x2`) and wideband Opus (`0x40000`) in `u32[4]`.
pub const DEFAULT_LINUX_CAP_INFO: [u8; 36] = [
    0x57, 0x04, 0x00, 0x00, 0xf2, 0x3f, 0x3f, 0x00, 0x39, 0x00, 0x00, 0x00, 0xf3, 0x20, 0x00, 0x00,
    0xf3, 0x20, 0x34, 0x00, 0x04, 0x00, 0xc8, 0x00, 0x41, 0x00, 0x00, 0x00, 0x08, 0x08, 0x00, 0x00,
    0x00, 0xee, 0x00, 0x00,
];

/// Return `true` when the peer's 36-byte legacy `CapInfo` advertises wideband
/// Opus (`0x40000` in `u32[4]`, falling back to `u32[3]` when `u32[4] == 0`),
/// matching the legacy voice audio capability layout.
pub fn legacy_peer_supports_opus(cap_info: &[u8]) -> bool {
    if cap_info.len() < 16 {
        return false;
    }
    let new_flags = if cap_info.len() >= 20 {
        u32::from_le_bytes([cap_info[16], cap_info[17], cap_info[18], cap_info[19]])
    } else {
        0
    };
    let flags = if new_flags != 0 {
        new_flags
    } else {
        u32::from_le_bytes([cap_info[12], cap_info[13], cap_info[14], cap_info[15]])
    };
    (flags & 0x0004_0000) != 0
}

/// Host CGI/path pairs for legacy VoIP MMTLS signaling requests.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyCallRoute {
    /// Legacy VoIP callee ringing acknowledgement (`voipack`, CGI `305`).
    VoipAck,
    /// Legacy VoIP callee accept/reject (`voipanswer`, CGI `172`).
    VoipAnswer,
    /// Legacy VoIP session shutdown (`voipshutdown`, CGI `173`).
    VoipShutDown,
    /// Legacy VoIP signaling state sync (`voipsync`, CGI `174`).
    VoipSync,
    /// Legacy VoIP active-call heartbeat (`voipheartbeat`, CGI `178`).
    VoipHeartBeat,
}

impl LegacyCallRoute {
    /// Numeric MMTLS CGI command identifier for this legacy route.
    pub const fn command(self) -> u16 {
        match self {
            Self::VoipAck => 305,
            Self::VoipAnswer => 172,
            Self::VoipShutDown => 173,
            Self::VoipSync => 174,
            Self::VoipHeartBeat => 178,
        }
    }

    /// Short-link URI path for this legacy route.
    pub const fn path(self) -> &'static str {
        match self {
            Self::VoipAck => "/cgi-bin/micromsg-bin/voipack",
            Self::VoipAnswer => "/cgi-bin/micromsg-bin/voipanswer",
            Self::VoipShutDown => "/cgi-bin/micromsg-bin/voipshutdown",
            Self::VoipSync => "/cgi-bin/micromsg-bin/voipsync",
            Self::VoipHeartBeat => "/cgi-bin/micromsg-bin/voipheartbeat",
        }
    }

    /// Whether this route performs terminal call teardown (`voipshutdown`).
    pub const fn is_teardown(self) -> bool {
        matches!(self, Self::VoipShutDown)
    }

    /// Whether `raw` is a well-formed callee rejection request on this route.
    pub fn is_reject_request(self, raw: &[u8]) -> Result<bool> {
        if self != Self::VoipAnswer {
            return Ok(false);
        }
        is_legacy_reject_request(raw)
    }
}

/// Legacy VoIP heartbeat/sync return code indicating the room is no longer active.
pub const LEGACY_RET_ROOM_CLOSED_214: i32 = 214;
/// Legacy VoIP sync return code indicating the caller cancelled or closed the room.
pub const LEGACY_RET_ROOM_CLOSED_222: i32 = 222;
/// Legacy VoIP sync server return code indicating the room is already closed.
pub const LEGACY_RET_ROOM_CLOSED_231: i32 = 231;
/// Alternate legacy VoIP sync server return code indicating the room is closed.
pub const LEGACY_RET_ROOM_CLOSED_242: i32 = 242;

/// Whether a legacy VoIP CGI `BaseResponse.Ret` indicates the room has already ended.
pub const fn is_legacy_room_closed(ret: i32) -> bool {
    matches!(
        ret,
        LEGACY_RET_ROOM_CLOSED_214
            | LEGACY_RET_ROOM_CLOSED_222
            | LEGACY_RET_ROOM_CLOSED_231
            | LEGACY_RET_ROOM_CLOSED_242
    )
}

/// Decoded `<voipinvitemsg>` payload carried inside an `AddMsg` with
/// `message_type == VOIP_INVITE_MESSAGE_TYPE`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyVoiceInvite {
    /// Non-zero 32-bit legacy VoIP room identifier.
    pub room_id: u32,
    /// Non-zero 64-bit legacy VoIP room key.
    pub room_key: u64,
    /// Invitation status field (`1` for a live ringing invitation).
    pub status: u32,
    /// Invitation media kind (`1` for voice, `0` for video).
    pub invite_type: u32,
}

impl LegacyVoiceInvite {
    /// Whether this legacy invitation is for a voice-only call.
    pub const fn is_voice(&self) -> bool {
        self.invite_type == 1
    }

    /// Whether this legacy invitation represents a live incoming ring (`status == 1`).
    pub const fn is_live_invite(&self) -> bool {
        self.status == 1
    }
}

/// Callee acknowledgement status sent in `voipack` (CGI `305`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyAckStatus {
    /// Callee is ringing and prepared to receive relay pre-connect data.
    Ringing = 1,
    /// Callee is busy on another call.
    Busy = 2,
}

/// Callee decision sent in `voipanswer` (CGI `172`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyAnswerChoice {
    /// Accept the incoming legacy call.
    Accept = 1,
    /// Reject the incoming legacy call.
    Reject = 2,
}

/// Parsed peer status value from a legacy `VoipSync` command item (`cmd_id == 1`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyPeerStatus {
    /// Peer accepted the call (`1`).
    Accept,
    /// Peer rejected the call (`2`).
    Reject,
    /// Peer cancelled or ignored the call (`3`).
    Cancel,
    /// Peer shut down / hung up the call (`4`).
    ShutDown,
    /// Peer acknowledged ringing (`6`).
    Acked,
    /// Peer acknowledged ringing as busy (`8`).
    AckBusy,
    /// Unclassified status code preserved verbatim.
    Other(u32),
}

impl LegacyPeerStatus {
    /// Convert a wire `VoipStatusItem` code into a [`LegacyPeerStatus`].
    pub const fn from_code(code: u32) -> Self {
        match code {
            1 => Self::Accept,
            2 => Self::Reject,
            3 => Self::Cancel,
            4 => Self::ShutDown,
            6 => Self::Acked,
            8 => Self::AckBusy,
            other => Self::Other(other),
        }
    }

    /// Whether this peer status terminates the call.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Reject | Self::Cancel | Self::ShutDown)
    }
}

/// Decoded `voipack` (CGI `305`) response.
#[non_exhaustive]
pub struct LegacyAckResponse {
    /// `BaseResponse.Ret` status code (`0` on success).
    pub ret: i32,
    /// Room ID echoed by the server.
    pub room_id: u32,
    /// Room key echoed by the server.
    pub room_key: u64,
    /// Callee's assigned member index inside the room (`f4`).
    pub room_member_id: u32,
    /// Whether the server enabled ringing pre-connect (`f6`).
    pub pre_connect: u32,
    /// Optional relay configuration carried in the acknowledgement (`f5`).
    pub relay_data: Option<LegacyRelayData>,
}

/// Decoded `voipanswer` (CGI `172`) response.
#[non_exhaustive]
pub struct LegacyAnswerResponse {
    /// `BaseResponse.Ret` status code (`0` on success).
    pub ret: i32,
    /// Room ID echoed by the server (`f4`).
    pub room_id: u32,
    /// Room key echoed by the server (`f5`).
    pub room_key: u64,
    /// Callee's assigned member index inside the room (`f6`).
    pub room_member_id: u32,
    /// Optional relay configuration carried in the answer response (`f7`).
    pub relay_data: Option<LegacyRelayData>,
}

/// One decoded item from a `voipsync` (CGI `174`) `CmdList`.
#[non_exhaustive]
pub enum LegacySyncCommand {
    /// Peer status update (`cmd_id == 1`).
    Status {
        /// Username reported inside the status item.
        username: String,
        /// Decoded peer status code.
        status: LegacyPeerStatus,
    },
    /// Relay configuration update (`cmd_id == 2`, `relay_type == 5`).
    RelayData(Box<LegacyRelayData>),
    /// Peer identity / capability / other relay blob (`cmd_id == 2`, `relay_type != 5`).
    OtherRelay {
        /// `VoipRelayData.Type` (`1`, `2`, `3`, `6`, ...).
        relay_type: u32,
        /// Raw payload bytes.
        data: Vec<u8>,
    },
    /// Client status update (`cmd_id == 3`).
    ClientStatus(Vec<u8>),
    /// Unhandled sync command identifier.
    Other(u32),
}

/// Decoded `voipsync` (CGI `174`) response.
#[non_exhaustive]
pub struct LegacySyncResponse {
    /// `BaseResponse.Ret` status code (`0` on success; `214`/`222`/`231`/`242` indicate closed room).
    pub ret: i32,
    /// Room ID echoed by the server (`f3`).
    pub room_id: u32,
    /// Room key echoed by the server (`f8`).
    pub room_key: u64,
    /// Server `ContinueFlag` (`f7`).
    pub continue_flag: u32,
    /// Encoded `SyncKey` bytes returned in `f4` (`SKBuiltinBuffer_t`).
    pub sync_key_buf: Option<Vec<u8>>,
    /// Decoded commands from `CmdList` (`f5`).
    pub commands: Vec<LegacySyncCommand>,
}

/// Decoded `voipheartbeat` (CGI `178`) response.
#[non_exhaustive]
pub struct LegacyHeartBeatResponse {
    /// `BaseResponse.Ret` status code (`0` on success).
    pub ret: i32,
    /// Room ID echoed by the server (`f2`).
    pub room_id: u32,
    /// Room key echoed by the server (`f3`).
    pub room_key: u64,
    /// Server timestamp echoed in `f4`.
    pub timestamp: u32,
}

/// Decoded `voipshutdown` (CGI `173`) response.
#[non_exhaustive]
pub struct LegacyShutDownResponse {
    /// `BaseResponse.Ret` status code (`0` on success).
    pub ret: i32,
    /// Room ID echoed by the server (`f2`).
    pub room_id: u32,
    /// Room key echoed by the server (`f3`).
    pub room_key: u64,
}

/// Parse an `AddMsg` (`message_type == VOIP_INVITE_MESSAGE_TYPE`) for a legacy
/// `<voipinvitemsg>` invitation. Returns `Ok(None)` for other message types or
/// non-invite type-50 forms (such as `<voipmsg type="VoIPBubbleMsg">`).
pub fn decode_legacy_invite(message: &AddMessage) -> Result<Option<LegacyVoiceInvite>> {
    if message.message_type != VOIP_INVITE_MESSAGE_TYPE {
        return Ok(None);
    }
    ensure!(
        message.content.len() <= MAX_SIGNALING_BYTES,
        "Legacy call XML too large"
    );
    let content = std::str::from_utf8(&message.content)?;
    let trimmed = strip_xml_prolog(content.trim_start());
    if !trimmed.starts_with("<voipinvitemsg") {
        return Ok(None);
    }
    // Servers may append sibling `<voipextinfo>` / `<voiplocalinfo>` elements
    // after `</voipinvitemsg>`; wrap in a synthetic container to parse safely.
    let wrapped = format!("<_legacy_voip>{trimmed}</_legacy_voip>");
    let document = roxmltree::Document::parse_with_options(
        &wrapped,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 128,
            ..Default::default()
        },
    )?;
    ensure!(
        document.descendants().all(|node| {
            (!node.is_element()
                || (node.tag_name().namespace().is_none() && node.namespaces().len() == 0))
                && node
                    .attributes()
                    .all(|attribute| attribute.namespace().is_none())
                && !node.is_comment()
                && !node.is_pi()
        }),
        "Unsupported legacy call XML shape"
    );
    let Some(root) = document
        .root_element()
        .children()
        .find(|node| node.is_element())
    else {
        return Ok(None);
    };
    if root.tag_name().name() != "voipinvitemsg" {
        return Ok(None);
    }
    let room_id = parse_xml_u32_or_i32(first_child(root, "roomid"))?;
    let room_key = parse_xml_u64(first_child(root, "key"))?;
    let status = parse_xml_u64(first_child(root, "status"))?;
    let invite_type = parse_xml_u64(
        first_child(root, "invite_type").or_else(|| first_child(root, "invitetype")),
    )?;
    if room_id == 0 || room_key == 0 {
        return Ok(None);
    }
    Ok(Some(LegacyVoiceInvite {
        room_id,
        room_key,
        status: u32::try_from(status)?,
        invite_type: u32::try_from(invite_type)?,
    }))
}

/// Encode a `voipack` (CGI `305`) request protobuf.
#[allow(clippy::too_many_arguments)]
pub fn encode_voip_ack_request(
    state: &AccountState,
    room_id: u32,
    room_key: u64,
    caller_username: &str,
    ack_status: LegacyAckStatus,
    peer_id: &[u8],
    cap_info: &[u8],
    timestamp_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(room_id != 0 && room_key != 0, "Unallocated legacy room");
    ensure!(!caller_username.is_empty(), "Missing legacy caller");
    let pre_connect = u64::from(ack_status == LegacyAckStatus::Ringing);
    let mut parts = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, encode_i32_varint(room_id)),
        p::uint(3, room_key),
        p::uint(5, pre_connect),
    ];
    if ack_status == LegacyAckStatus::Ringing {
        ensure!(peer_id.len() == 12, "Legacy PeerId must be 12 bytes");
        ensure!(!cap_info.is_empty(), "Missing legacy CapInfo");
        parts.push(p::bytes(6, &encode_relay_data(2, peer_id)?));
        parts.push(p::bytes(7, &encode_relay_data(3, cap_info)?));
    }
    parts.extend([
        p::uint(8, 4),
        p::bytes(9, caller_username.as_bytes()),
        p::uint(10, ack_status as u64),
        p::uint(11, timestamp_ms),
    ]);
    p::message(&parts)
}

/// Decode a `voipack` (CGI `305`) response protobuf.
pub fn decode_voip_ack_response(raw: &[u8]) -> Result<LegacyAckResponse> {
    let fields = decode_fields(raw)?;
    let ret = decode_base_response_ret(&fields)?;
    if ret != 0 {
        return Ok(LegacyAckResponse {
            ret,
            room_id: optional_i32_lossy(&fields, 2),
            room_key: optional_u64(&fields, 3).ok().flatten().unwrap_or(0),
            room_member_id: optional_i32_lossy(&fields, 4),
            pre_connect: optional_i32_lossy(&fields, 6),
            relay_data: None,
        });
    }
    let room_id = optional_i32_as_u32(&fields, 2)?.unwrap_or(0);
    let room_key = optional_u64(&fields, 3)?.unwrap_or(0);
    let room_member_id = optional_i32_as_u32(&fields, 4)?.unwrap_or(0);
    let relay_data = p::optional_data(&fields, 5)?
        .filter(|bytes| !bytes.is_empty())
        .map(decode_multi_relay_data)
        .transpose()?;
    let pre_connect = optional_i32_as_u32(&fields, 6)?.unwrap_or(0);
    Ok(LegacyAckResponse {
        ret,
        room_id,
        room_key,
        room_member_id,
        pre_connect,
        relay_data,
    })
}

/// Encode a `voipanswer` (CGI `172`) request protobuf.
#[allow(clippy::too_many_arguments)]
pub fn encode_voip_answer_request(
    state: &AccountState,
    room_id: u32,
    room_key: u64,
    choice: LegacyAnswerChoice,
    only_audio: bool,
    peer_id: &[u8],
    cap_info: &[u8],
    timestamp_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(room_id != 0 && room_key != 0, "Unallocated legacy room");
    let (pid, cap) = match choice {
        LegacyAnswerChoice::Accept => {
            ensure!(peer_id.len() == 12, "Legacy PeerId must be 12 bytes");
            ensure!(!cap_info.is_empty(), "Missing legacy CapInfo");
            (peer_id, cap_info)
        }
        LegacyAnswerChoice::Reject => (&[][..], &[][..]),
    };
    let mut parts = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::uint(3, encode_i32_varint(room_id)),
        p::uint(4, choice as u64),
        p::bytes(5, &encode_relay_data(2, pid)?),
        p::bytes(6, &encode_relay_data(3, cap)?),
        p::uint(7, room_key),
        p::uint(8, 4),
        p::uint(9, timestamp_ms),
    ];
    if choice == LegacyAnswerChoice::Accept {
        parts.push(p::uint(10, u64::from(only_audio)));
    }
    p::message(&parts)
}

/// Return `true` only when `raw` is a well-formed `voipanswer` request with
/// `Answer == Reject (2)` and a non-zero `(RoomId, RoomKey)`.
pub(crate) fn is_legacy_reject_request(raw: &[u8]) -> Result<bool> {
    let fields = decode_fields(raw)?;
    let room_id = optional_i32_as_u32(&fields, 3)?.unwrap_or(0);
    let answer = optional_i32_as_u32(&fields, 4)?.unwrap_or(0);
    let room_key = optional_u64(&fields, 7)?.unwrap_or(0);
    Ok(room_id != 0 && room_key != 0 && answer == LegacyAnswerChoice::Reject as u32)
}

/// Decode a `voipanswer` (CGI `172`) response protobuf.
pub fn decode_voip_answer_response(raw: &[u8]) -> Result<LegacyAnswerResponse> {
    let fields = decode_fields(raw)?;
    let ret = decode_base_response_ret(&fields)?;
    if ret != 0 {
        return Ok(LegacyAnswerResponse {
            ret,
            room_id: optional_i32_lossy(&fields, 4),
            room_key: optional_u64(&fields, 5).ok().flatten().unwrap_or(0),
            room_member_id: optional_i32_lossy(&fields, 6),
            relay_data: None,
        });
    }
    let room_id = optional_i32_as_u32(&fields, 4)?.unwrap_or(0);
    let room_key = optional_u64(&fields, 5)?.unwrap_or(0);
    let room_member_id = optional_i32_as_u32(&fields, 6)?.unwrap_or(0);
    let relay_data = p::optional_data(&fields, 7)?
        .filter(|bytes| !bytes.is_empty())
        .map(decode_multi_relay_data)
        .transpose()?;
    Ok(LegacyAnswerResponse {
        ret,
        room_id,
        room_key,
        room_member_id,
        relay_data,
    })
}

/// Encode a `voipsync` (CGI `174`) request protobuf.
pub fn encode_voip_sync_request(
    state: &AccountState,
    room_id: u32,
    room_key: u64,
    sync_key_buf: &[u8],
    timestamp_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(room_id != 0 && room_key != 0, "Unallocated legacy room");
    let empty_oplog = p::message(&[p::uint(1, 0)])?;
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::uint(3, encode_i32_varint(room_id)),
        p::bytes(4, &p::buffer(sync_key_buf)),
        p::bytes(5, &empty_oplog),
        p::uint(6, room_key),
        p::uint(7, 7),
        p::uint(8, timestamp_ms),
    ])
}

/// Decode a `voipsync` (CGI `174`) response protobuf.
pub fn decode_voip_sync_response(raw: &[u8]) -> Result<LegacySyncResponse> {
    let fields = decode_fields(raw)?;
    let ret = decode_base_response_ret(&fields)?;
    if ret != 0 {
        return Ok(LegacySyncResponse {
            ret,
            room_id: optional_i32_lossy(&fields, 3),
            room_key: optional_u64(&fields, 8).ok().flatten().unwrap_or(0),
            continue_flag: optional_i32_lossy(&fields, 7),
            sync_key_buf: None,
            commands: Vec::new(),
        });
    }
    let room_id = optional_i32_as_u32(&fields, 3)?.unwrap_or(0);
    let sync_key_buf = p::optional_data(&fields, 4)?.map(p::unbuffer).transpose()?;
    let mut commands = Vec::new();
    if let Some(cmd_list_raw) = p::optional_data(&fields, 5)? {
        let cmd_list = decode_fields(cmd_list_raw)?;
        for field in cmd_list.iter().filter(|f| f.number == 2) {
            let Value::Bytes(item_raw) = &field.value else {
                bail!("Invalid legacy VoipCmdItem wire type");
            };
            commands.push(decode_sync_cmd_item(item_raw)?);
        }
    }
    let continue_flag = optional_i32_as_u32(&fields, 7)?.unwrap_or(0);
    let room_key = optional_u64(&fields, 8)?.unwrap_or(0);
    Ok(LegacySyncResponse {
        ret,
        room_id,
        room_key,
        continue_flag,
        sync_key_buf,
        commands,
    })
}

/// Encode a `voipheartbeat` (CGI `178`) request protobuf.
pub fn encode_voip_heartbeat_request(
    state: &AccountState,
    room_id: u32,
    room_key: u64,
    timestamp_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(room_id != 0 && room_key != 0, "Unallocated legacy room");
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, encode_i32_varint(room_id)),
        p::uint(3, room_key),
        p::uint(4, 0),
        p::uint(5, timestamp_ms),
        p::uint(6, 0),
        p::uint(7, 0),
        p::uint(8, 0),
    ])
}

/// Decode a `voipheartbeat` (CGI `178`) response protobuf.
pub fn decode_voip_heartbeat_response(raw: &[u8]) -> Result<LegacyHeartBeatResponse> {
    let fields = decode_fields(raw)?;
    let ret = decode_base_response_ret(&fields)?;
    if ret != 0 {
        return Ok(LegacyHeartBeatResponse {
            ret,
            room_id: optional_i32_lossy(&fields, 2),
            room_key: optional_u64(&fields, 3).ok().flatten().unwrap_or(0),
            timestamp: optional_i32_lossy(&fields, 4),
        });
    }
    Ok(LegacyHeartBeatResponse {
        ret,
        room_id: optional_i32_as_u32(&fields, 2)?.unwrap_or(0),
        room_key: optional_u64(&fields, 3)?.unwrap_or(0),
        timestamp: optional_i32_as_u32(&fields, 4)?.unwrap_or(0),
    })
}

/// Encode a `voipshutdown` (CGI `173`) request protobuf.
pub fn encode_voip_shutdown_request(
    state: &AccountState,
    room_id: u32,
    room_key: u64,
    duration_sec: u32,
    timestamp_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(room_id != 0 && room_key != 0, "Unallocated legacy room");
    let empty_sk_string = p::message(&[p::bytes(1, b"")])?;
    let report = p::message(&[p::bytes(1, &empty_sk_string)])?;
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::uint(3, encode_i32_varint(room_id)),
        p::uint(4, room_key),
        p::bytes(5, &report),
        p::uint(6, timestamp_ms),
        p::uint(7, u64::from(duration_sec)),
        p::uint(8, 0),
        p::uint(9, 0),
    ])
}

/// Decode a `voipshutdown` (CGI `173`) response protobuf.
pub fn decode_voip_shutdown_response(raw: &[u8]) -> Result<LegacyShutDownResponse> {
    let fields = decode_fields(raw)?;
    let ret = decode_base_response_ret(&fields)?;
    if ret != 0 {
        return Ok(LegacyShutDownResponse {
            ret,
            room_id: optional_i32_lossy(&fields, 2),
            room_key: optional_u64(&fields, 3).ok().flatten().unwrap_or(0),
        });
    }
    Ok(LegacyShutDownResponse {
        ret,
        room_id: optional_i32_as_u32(&fields, 2)?.unwrap_or(0),
        room_key: optional_u64(&fields, 3)?.unwrap_or(0),
    })
}

fn decode_sync_cmd_item(raw: &[u8]) -> Result<LegacySyncCommand> {
    let fields = decode_fields(raw)?;
    let cmd_id = optional_i32_as_u32(&fields, 1)?.unwrap_or(0);
    let body = p::optional_data(&fields, 2)?
        .map(p::unbuffer)
        .transpose()?
        .unwrap_or_default();
    match cmd_id {
        1 => {
            let item = decode_fields(&body)?;
            let username = p::optional_data(&item, 1)?
                .map(|bytes| String::from_utf8(bytes.to_vec()))
                .transpose()?
                .unwrap_or_default();
            let status = LegacyPeerStatus::from_code(optional_i32_as_u32(&item, 2)?.unwrap_or(0));
            Ok(LegacySyncCommand::Status { username, status })
        }
        2 => {
            let relay = decode_fields(&body)?;
            let relay_type = optional_i32_as_u32(&relay, 1)?.unwrap_or(0);
            let data = p::optional_data(&relay, 2)?
                .map(p::unbuffer)
                .transpose()?
                .unwrap_or_default();
            if relay_type == 5 && !data.is_empty() {
                Ok(LegacySyncCommand::RelayData(Box::new(
                    decode_multi_relay_data(&data)?,
                )))
            } else {
                Ok(LegacySyncCommand::OtherRelay { relay_type, data })
            }
        }
        3 => Ok(LegacySyncCommand::ClientStatus(body)),
        other => Ok(LegacySyncCommand::Other(other)),
    }
}

fn decode_base_response_ret(fields: &[Field]) -> Result<i32> {
    let base_raw = p::optional_data(fields, 1)?.context("Missing BaseResponse")?;
    let base = decode_fields(base_raw)?;
    let raw = optional_u64(&base, 1)?.unwrap_or(0);
    Ok(raw as i32)
}

fn encode_i32_varint(value: u32) -> u64 {
    i64::from(value as i32) as u64
}

/// Decode a protobuf `int32` or `uint32` varint as its 32-bit unsigned bit
/// pattern, accepting both canonical `0..=u32::MAX` and 10-byte sign-extended
/// negative `int32` varints while rejecting out-of-range 64-bit values.
pub(super) fn optional_i32_as_u32(fields: &[Field], number: u32) -> Result<Option<u32>> {
    let Some(raw) = optional_u64(fields, number)? else {
        return Ok(None);
    };
    if let Ok(value) = u32::try_from(raw) {
        return Ok(Some(value));
    }
    if let Ok(signed) = i32::try_from(raw as i64) {
        return Ok(Some(signed as u32));
    }
    bail!("Legacy VoIP 32-bit field {number} out of range");
}

fn optional_i32_lossy(fields: &[Field], number: u32) -> u32 {
    optional_i32_as_u32(fields, number)
        .ok()
        .flatten()
        .unwrap_or(0)
}

fn optional_u64(fields: &[Field], number: u32) -> Result<Option<u64>> {
    match p::optional(fields, number)? {
        None => Ok(None),
        Some(Value::Varint(value)) => Ok(Some(*value)),
        _ => bail!("Invalid legacy VoIP integer field {number}"),
    }
}

fn strip_xml_prolog(mut text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("<?xml") {
        if let Some((_, after)) = rest.split_once("?>") {
            text = after.trim_start();
        }
    }
    text
}

fn first_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
}

fn parse_xml_u32_or_i32(node: Option<roxmltree::Node<'_, '_>>) -> Result<u32> {
    let Some(text) = node.and_then(|n| n.text()) else {
        return Ok(0);
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return Ok(u32::from_str_radix(hex, 16)?);
    }
    if let Ok(v) = text.parse::<u32>() {
        return Ok(v);
    }
    Ok(text.parse::<i32>()? as u32)
}

fn parse_xml_u64(node: Option<roxmltree::Node<'_, '_>>) -> Result<u64> {
    let Some(text) = node.and_then(|n| n.text()) else {
        return Ok(0);
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Ok(u64::from_str_radix(hex, 16)?)
    } else {
        Ok(text.parse::<u64>()?)
    }
}
