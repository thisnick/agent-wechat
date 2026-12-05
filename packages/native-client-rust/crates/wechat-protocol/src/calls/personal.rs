//! Personal-call request codecs. Preparation performs no transport or account I/O.
//!
//! Host requests and Cloud requests use different envelopes. SDK task identifiers
//! are not host BaseRequest identifiers. The caller supplies current authenticated
//! context, advertised capabilities and device metadata; this module invents none.

use super::signaling::{self, CallOperation, CloudRequest, CommonRequest};
use crate::protobuf::{self as p, Field, Value};
use anyhow::{bail, ensure, Result};

const MAX_BODY: usize = 64 * 1024;
const MAX_NESTED: usize = 16 * 1024;
const MAX_MEMBERS: usize = 16;

/// Host operation identity. Inner Cloud command IDs are a different namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOperation {
    RingingAck,
    Invite,
    ConferenceAddMembers,
    Cancel,
    LiveSync,
}

impl HostOperation {
    pub const fn command(self) -> u16 {
        match self {
            Self::RingingAck => 8069,
            Self::Invite => 10342,
            Self::ConferenceAddMembers => 10857,
            Self::Cancel => 9332,
            Self::LiveSync => 9262,
        }
    }

    pub const fn path(self) -> &'static str {
        match self {
            Self::RingingAck => "/cgi-bin/micromsg-bin/voipilinkack",
            Self::Invite => "/cgi-bin/micromsg-bin/voipilinkinvite",
            Self::ConferenceAddMembers => "/cgi-bin/micromsg-bin/voipilinkaddmember",
            Self::Cancel => "/cgi-bin/micromsg-bin/voipilinkcancel",
            Self::LiveSync => "/cgi-bin/micromsg-bin/voipilinklivesync",
        }
    }
}

/// Encoded inner host operation. It does not imply authorization to dispatch.
/// Bodies may contain private identities and are deliberately not Debug.
pub struct HostRequest {
    pub operation: HostOperation,
    pub sdk_task: u32,
    pub(super) body: Vec<u8>,
    pub longpoll_seconds: Option<u32>,
}

impl HostRequest {
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Wrap with a separately prepared host BaseRequest. This never rewrites its
    /// task field using `sdk_task`.
    pub fn common(&self, host_base: Vec<u8>) -> Result<Vec<u8>> {
        CommonRequest {
            base_request: Some(host_base),
            body: Some(self.body.clone()),
            unknown_fields: vec![],
        }
        .encode()
    }
}

/// Caller-supplied, selected direct-voice request settings. Nested protobufs are
/// checked for their known wire types while unknown fields remain byte-identical.
pub struct VoiceInputs<'a> {
    pub sdk: &'a [u8],
    pub group: &'a [u8],
    pub device: &'a [u8],
    pub engine_capability: &'a [u8],
    pub channel_capability: &'a [u8],
    pub network_type: u32,
    pub sim_type: u32,
    pub video_length: u32,
    pub video_ratio: u32,
    pub nics: &'a [Vec<u8>],
}

impl VoiceInputs<'_> {
    pub fn validate(&self) -> Result<()> {
        self.checked().map(|_| ())
    }

    fn checked(&self) -> Result<(u32, Vec<u8>, Vec<u8>)> {
        self.checked_context(b"voip-2p")
    }

    fn checked_context(&self, sub_app: &[u8]) -> Result<(u32, Vec<u8>, Vec<u8>)> {
        ensure!(
            self.network_type < 8 && self.nics.len() <= 8,
            "Unsupported voice input configuration"
        );
        let sdk = fields(self.sdk)?;
        let version = required_u32(&sdk, 1)?;
        let owner_version = required_bytes(&sdk, 2)?;
        text(owner_version, 128, true)?;
        let group = fields(self.group)?;
        ensure!(
            required_bytes(&group, 1)? == b"wechat",
            "Unsupported call application"
        );
        required_u64(&group, 2)?;
        ensure!(
            required_bytes(&group, 3)? == sub_app,
            "Unsupported call target kind"
        );
        text(required_bytes(&group, 4)?, 1024, false)?;
        ensure!(
            required_u32(&group, 5)? <= 1,
            "Unsupported personal call mode"
        );
        let owner_group = required_bytes(&group, 6)?;
        text(owner_group, 1024, false)?;
        required_u32(&group, 7)?;
        let device = fields(self.device)?;
        for n in [1, 2, 3, 4, 5, 9] {
            if let Some(v) = p::optional_data(&device, n)? {
                text(v, 1024, false)?;
            }
        }
        for n in [7, 8] {
            signaling::optional_u32(&device, n)?;
        }
        p::optional_data(&device, 6)?;
        for value in [self.engine_capability, self.channel_capability] {
            ensure!(
                !value.is_empty() && value.len() <= MAX_NESTED,
                "Invalid call capability size"
            );
        }
        for nic in self.nics {
            ensure!(nic.len() <= 2048, "Call NIC description too large");
            fields(nic)?;
        }
        Ok((version, owner_version.to_vec(), owner_group.to_vec()))
    }

    fn client_info(&self, av_status: u64) -> Result<Vec<u8>> {
        let (version, owner_version, _) = self.checked()?;
        self.encode_client_info(version, &owner_version, av_status)
    }

    pub(super) fn conference_client_info(&self, group_id: &str, av_status: u64) -> Result<Vec<u8>> {
        let (version, owner_version, owner_group) = self.checked_context(b"voip-mt")?;
        let group = fields(self.group)?;
        ensure!(
            required_u32(&group, 5)? == 1
                && required_bytes(&group, 4)?.is_empty()
                && owner_group == group_id.as_bytes(),
            "Conference creation context mismatch"
        );
        self.encode_client_info(version, &owner_version, av_status)
    }

    pub(super) fn validate_conference_context(&self) -> Result<()> {
        self.checked_context(b"voip-mt")?;
        ensure!(
            required_u32(&fields(self.group)?, 5)? == 1,
            "Unsupported conference mode"
        );
        Ok(())
    }

    fn encode_client_info(
        &self,
        version: u32,
        owner_version: &[u8],
        av_status: u64,
    ) -> Result<Vec<u8>> {
        let capabilities = message(&[
            p::bytes(1, self.engine_capability),
            p::bytes(2, self.channel_capability),
        ])?;
        let mut values = vec![
            p::uint(1, u64::from(version)),
            p::bytes(2, owner_version),
            p::uint(3, u64::from(self.network_type)),
            p::uint(4, av_status),
            p::bytes(5, &capabilities),
            p::bytes(6, self.device),
            p::uint(7, u64::from(self.video_length)),
            p::uint(8, u64::from(self.video_ratio)),
        ];
        values.extend(self.nics.iter().map(|nic| p::bytes(9, nic)));
        values.push(p::uint(10, u64::from(self.sim_type)));
        message(&values)
    }
}

/// Selected room media mode for direct invite, ringing acknowledgement and join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMediaMode {
    /// Voice-only room (`room_type = 2`, `av_status = 1`).
    Voice,
    /// Video-capable room (`room_type = 1`, `av_status = 3` with camera enabled or `1` with camera muted).
    Video {
        /// True when local camera video is initially enabled.
        camera_enabled: bool,
    },
}

impl CallMediaMode {
    /// Wire `room_type` enum value (`1` for video-capable, `2` for voice-only).
    pub const fn room_type(self) -> u64 {
        match self {
            Self::Voice => 2,
            Self::Video { .. } => 1,
        }
    }

    /// Initial `av_status` bitmask (`bit 0 = microphone`, `bit 1 = main camera`).
    pub const fn av_status(self) -> u64 {
        match self {
            Self::Voice => 1,
            Self::Video { camera_enabled } => {
                if camera_enabled {
                    3
                } else {
                    1
                }
            }
        }
    }
}

/// Prepare one direct voice invitation. `invite_id` identifies the original
/// intent and is never allocated from a wall clock by this codec. An absent
/// custom auth value stays absent, distinct from an invalid empty value.
pub fn invite(
    inputs: &VoiceInputs<'_>,
    peer: &str,
    invite_id: u64,
    sdk_task: u32,
    custom_auth: Option<&[u8]>,
) -> Result<HostRequest> {
    invite_with_mode(
        inputs,
        peer,
        CallMediaMode::Voice,
        invite_id,
        sdk_task,
        custom_auth,
    )
}

/// Prepare one direct invitation selecting voice-only or video-capable mode.
pub fn invite_with_mode(
    inputs: &VoiceInputs<'_>,
    peer: &str,
    mode: CallMediaMode,
    invite_id: u64,
    sdk_task: u32,
    custom_auth: Option<&[u8]>,
) -> Result<HostRequest> {
    text(peer.as_bytes(), 128, true)?;
    ensure!(
        invite_id != 0 && sdk_task != 0,
        "Missing call intent or task"
    );
    let (_, _, owner_group) = inputs.checked()?;
    let mut values = vec![
        p::bytes(1, peer.as_bytes()),
        p::uint(2, mode.room_type()),
        p::bytes(3, &owner_group),
        p::bytes(4, &inputs.client_info(mode.av_status())?),
        p::uint(5, invite_id),
    ];
    if let Some(auth) = custom_auth {
        ensure!(
            !auth.is_empty() && auth.len() <= 8192,
            "Invalid custom call authorization"
        );
        values.push(p::bytes(6, auth));
    }
    values.push(p::bytes(7, b"voip-2p"));
    Ok(HostRequest {
        operation: HostOperation::Invite,
        sdk_task,
        body: message(&values)?,
        longpoll_seconds: None,
    })
}

/// Cancel only the still-pending recipients of this original invitation.
/// Preserve source traversal order and duplicates; membership/role/timer checks
/// are the session owner's responsibility before constructing this request.
pub fn cancel(
    inputs: &VoiceInputs<'_>,
    room: u64,
    room_key: u64,
    invite_id: u64,
    pending_recipients: &[String],
    reason: CancelReason,
    sdk_task: u32,
) -> Result<HostRequest> {
    inputs.checked()?;
    ensure!(
        invite_id != 0 && sdk_task != 0 && (room == 0) == (room_key == 0),
        "Invalid cancellation context"
    );
    ensure!(
        !pending_recipients.is_empty() && pending_recipients.len() <= 8,
        "Invalid pending recipient count"
    );
    for peer in pending_recipients {
        text(peer.as_bytes(), 128, true)?;
    }
    let inner = message(&[
        p::bytes(1, inputs.sdk),
        p::bytes(2, inputs.group),
        p::uint(3, room),
        p::uint(4, room_key),
        p::uint(5, invite_id),
        p::uint(6, reason.wire()),
    ])?;
    let mut outer = vec![p::bytes(1, &inner), p::uint(2, invite_id), p::uint(3, room)];
    outer.extend(
        pending_recipients
            .iter()
            .map(|name| p::bytes(4, name.as_bytes())),
    );
    outer.push(p::bytes(5, b"voip-2p"));
    Ok(HostRequest {
        operation: HostOperation::Cancel,
        sdk_task,
        body: message(&outer)?,
        longpoll_seconds: None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    Local,
    Timeout,
    /// Direct InviteTimeout sends this lower-layer wire reason, bypassing the
    /// ordinary SDK OnCancel mapping.
    NoResponse,
    Other,
}

impl CancelReason {
    const fn wire(self) -> u64 {
        match self {
            Self::Local => 1,
            Self::Timeout => 4,
            Self::NoResponse => 2,
            Self::Other => 0,
        }
    }
}

/// Prepare one caller LiveSync. `timeout_seconds` is source-selected (3..50),
/// distinct from the outer request deadline. Cookies remain uncommitted until
/// the owner has handled the entire response batch.
pub fn live_sync(
    live_id: u64,
    cookies: &[u8],
    timeout_seconds: u32,
    sdk_task: u32,
) -> Result<HostRequest> {
    ensure!(
        live_id != 0 && sdk_task != 0 && (3..=50).contains(&timeout_seconds),
        "Invalid call sync context"
    );
    ensure!(cookies.len() <= MAX_NESTED, "Call sync cookie too large");
    Ok(HostRequest {
        operation: HostOperation::LiveSync,
        sdk_task,
        body: message(&[
            p::uint(1, live_id),
            p::bytes(2, cookies),
            p::bytes(4, b"voip-2p"),
            p::uint(5, u64::from(timeout_seconds)),
        ])?,
        longpoll_seconds: Some(timeout_seconds + 5),
    })
}

/// Owned room correlation supplied only after the matching Join/Invite reply.
/// Member zero is valid. Room/key are private and deliberately not Debug.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VoiceRoom {
    pub room: u64,
    pub room_key: u64,
    pub own_member: u32,
}
impl VoiceRoom {
    fn validate(self) -> Result<()> {
        ensure!(
            self.room != 0 && self.room_key != 0,
            "Unallocated call room"
        );
        Ok(())
    }
}

/// Ringing ACK type1 for the selected incoming voice role. This is not Join.
pub fn acknowledge_voice(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    sdk_task: u32,
) -> Result<HostRequest> {
    acknowledge_with_mode(inputs, room, CallMediaMode::Voice, sdk_task)
}

/// Ringing ACK for an incoming voice or video direct call.
/// Field 4 is the ringing ACK type (`1` = ringing; `3` signals busy), field 13
/// is `av_status` (`3` for video, `1` for voice), while video capabilities and
/// dimensions travel in `inputs` (`12`, `14`, `15`).
pub fn acknowledge_with_mode(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    mode: CallMediaMode,
    sdk_task: u32,
) -> Result<HostRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing incoming ACK task");
    let caps = message(&[
        p::bytes(1, inputs.engine_capability),
        p::bytes(2, inputs.channel_capability),
    ])?;
    let mut values = vec![
        p::bytes(1, inputs.sdk),
        p::bytes(2, inputs.group),
        p::uint(3, u64::from(inputs.network_type)),
        p::uint(4, 1),
        p::uint(5, room.room),
        p::uint(6, room.room_key),
        p::uint(7, u64::from(room.own_member)),
    ];
    values.extend(inputs.nics.iter().map(|nic| p::bytes(8, nic)));
    values.extend([
        p::uint(9, u64::from(inputs.sim_type)),
        p::bytes(11, inputs.device),
        p::bytes(12, &caps),
        p::uint(13, mode.av_status()),
        p::uint(14, u64::from(inputs.video_length)),
        p::uint(15, u64::from(inputs.video_ratio)),
    ]);
    Ok(HostRequest {
        operation: HostOperation::RingingAck,
        sdk_task,
        body: message(&[p::bytes(1, &message(&values)?), p::bytes(3, b"voip-2p")])?,
        longpoll_seconds: None,
    })
}
/// Decline an already-ACKed callee with source Reject reason1. Pre-ACK busy uses
/// a different operation and is not implied by this builder.
pub fn reject(inputs: &VoiceInputs<'_>, room: VoiceRoom, sdk_task: u32) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing Reject task");
    Ok(CloudRequest::for_operation(
        sdk_task,
        CallOperation::Reject,
        message(&[
            p::bytes(1, inputs.sdk),
            p::bytes(2, inputs.group),
            p::uint(3, room.room),
            p::uint(4, room.room_key),
            p::uint(5, u64::from(room.own_member)),
            p::uint(6, 1),
        ])?,
    ))
}

/// Prepare callee Cloud Join3361. The caller obtains its context from Invite and
/// must not manufacture a callee Join. Timestamp is an independently selected
/// wire value; this codec does not assume its clock or unit.
pub fn join(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    timestamp: u64,
    sdk_task: u32,
) -> Result<CloudRequest> {
    join_with_mode(inputs, room, CallMediaMode::Voice, timestamp, sdk_task)
}

/// Prepare callee Cloud Join3361 selecting voice-only or video-capable mode.
pub fn join_with_mode(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    mode: CallMediaMode,
    timestamp: u64,
    sdk_task: u32,
) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing call task");
    let capabilities = message(&[
        p::bytes(1, inputs.engine_capability),
        p::bytes(2, inputs.channel_capability),
    ])?;
    let mut values = vec![
        p::bytes(1, inputs.sdk),
        p::bytes(2, inputs.group),
        p::uint(3, u64::from(inputs.network_type)),
        p::bytes(4, &capabilities),
        p::uint(5, mode.room_type()),
        p::uint(6, mode.av_status()),
        p::bytes(7, inputs.device),
        p::uint(8, timestamp),
        p::uint(9, u64::from(inputs.video_length)),
        p::uint(10, u64::from(inputs.video_ratio)),
        p::uint(11, room.room),
        p::uint(12, room.room_key),
    ];
    values.extend(inputs.nics.iter().map(|nic| p::bytes(13, nic)));
    values.push(p::uint(14, u64::from(inputs.sim_type)));
    Ok(CloudRequest::for_operation(
        sdk_task,
        CallOperation::Join,
        message(&values)?,
    ))
}

/// Prepare a direct-call `SwitchAV` (`3197`) request toggling microphone and camera bits.
pub fn switch_av(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    microphone_enabled: bool,
    camera_enabled: bool,
    timestamp: u64,
    sdk_task: u32,
) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(
        timestamp != 0 && sdk_task != 0,
        "Invalid direct SwitchAV context"
    );
    let av_status = u64::from(microphone_enabled) | (u64::from(camera_enabled) << 1);
    let mut fields = vec![
        p::bytes(1, inputs.sdk),
        p::bytes(2, inputs.group),
        p::uint(3, room.room),
        p::uint(4, room.room_key),
        p::uint(5, u64::from(room.own_member)),
        p::uint(6, av_status),
        p::uint(7, timestamp),
        p::bytes(8, &[]),
    ];
    if camera_enabled {
        fields.push(p::uint(9, 1));
    }
    Ok(CloudRequest::for_operation(
        sdk_task,
        CallOperation::SwitchAv,
        message(&fields)?,
    ))
}

/// Remote-last-member cleanup uses a distinct source table from local Hangup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteExitReason {
    LastPeerLeft,
    PeerBusy,
    PeerRejected,
}
impl RemoteExitReason {
    pub const fn wire(self) -> u64 {
        match self {
            Self::LastPeerLeft => 5,
            Self::PeerBusy => 7,
            Self::PeerRejected => 6,
        }
    }
}

/// Prepare joined Cloud Exit3380. Source reason numbers belong to the selected
/// SDK, not local HTTP/CLI enums. The caller must establish native talk-success
/// state separately; a joined roster or decoded frame is insufficient evidence.
/// Required reliable peer notices, when selected, are a separate operation.
pub fn exit(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    source_reason: u32,
    talk_success: bool,
    sdk_task: u32,
) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing call task");
    let mapped = [1, 0, 0, 0, 0, 8, 9, 10, 0, 5]
        .get(source_reason.wrapping_sub(1) as usize)
        .copied()
        .unwrap_or(0);
    exit_with_wire(inputs, room, mapped, talk_success, sdk_task)
}
/// Clean up an admitted remote-terminal roster once. The owner must stop media
/// first and retain uncertainty if the correlated reply is lost.
pub fn exit_remote(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    reason: RemoteExitReason,
    talk_success: bool,
    sdk_task: u32,
) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing call task");
    exit_with_wire(inputs, room, reason.wire(), talk_success, sdk_task)
}
/// Prepare the callee's ring-timeout Cloud Exit3380: wire reason 4 with
/// `talk_fail` set, as the official client sends when an ACKed, unanswered
/// direct offer reaches its ring limit (AcceptTimeout). It is not Reject and
/// carries no ACK update. The owner ends locally without waiting for its reply.
pub fn exit_accept_timeout(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    sdk_task: u32,
) -> Result<CloudRequest> {
    inputs.checked()?;
    room.validate()?;
    ensure!(sdk_task != 0, "Missing call task");
    exit_with_wire(inputs, room, 4, false, sdk_task)
}
fn exit_with_wire(
    inputs: &VoiceInputs<'_>,
    room: VoiceRoom,
    mapped: u64,
    talk_success: bool,
    sdk_task: u32,
) -> Result<CloudRequest> {
    let body = message(&[
        p::bytes(1, inputs.sdk),
        p::bytes(2, inputs.group),
        p::uint(3, room.room),
        p::uint(4, room.room_key),
        p::uint(5, u64::from(room.own_member)),
        p::uint(6, mapped),
        p::uint(7, u64::from(inputs.network_type)),
        p::uint(8, u64::from(!talk_success)),
    ])?;
    Ok(CloudRequest::for_operation(
        sdk_task,
        CallOperation::Exit,
        body,
    ))
}

/// Raw caller response, distinct from the callee Join response. Decode after
/// host CommonResponse authentication and success; it does not install a room.
/// Secret room values and original fields deliberately have no Debug output.
pub struct InviteResponse {
    pub room: u64,
    pub room_key: u64,
    pub own_member: u32,
    pub group_id: String,
    pub client_response: Vec<u8>,
    pub custom_auth: Option<Vec<u8>>,
    pub invite_results: Vec<(String, u32)>,
    pub original: Vec<u8>,
    pub unknown_fields: Vec<Field>,
}

impl InviteResponse {
    pub fn decode(input: &[u8]) -> Result<Self> {
        let values = fields(input)?;
        let room = required_u64(&values, 1)?;
        let room_key = required_u64(&values, 2)?;
        ensure!(room != 0 && room_key != 0, "Unallocated caller room");
        let group = required_bytes(&values, 4)?;
        text(group, 1024, true)?;
        let client_response = required_bytes(&values, 5)?;
        ensure!(
            !client_response.is_empty(),
            "Missing caller client response"
        );
        let mut results = Vec::new();
        for value in values.iter().filter(|value| value.number == 8) {
            ensure!(
                results.len() < MAX_MEMBERS,
                "Too many call invitation results"
            );
            let nested = fields(field_bytes(value)?)?;
            let name = required_bytes(&nested, 1)?;
            text(name, 128, true)?;
            results.push((
                String::from_utf8(name.to_vec())?,
                signaling::optional_u32(&nested, 2)?.unwrap_or(0),
            ));
        }
        let users = values
            .iter()
            .filter(|value| value.number == 6)
            .collect::<Vec<_>>();
        ensure!(users.len() <= MAX_MEMBERS, "Too many call user mappings");
        for user in users {
            fields(field_bytes(user)?)?;
        }
        if let Some(url) = p::optional_data(&values, 9)? {
            text(url, 8192, false)?;
        }
        signaling::optional_u32(&values, 10)?;
        Ok(Self {
            room,
            room_key,
            own_member: required_u32(&values, 3)?,
            group_id: String::from_utf8(group.to_vec())?,
            client_response: client_response.to_vec(),
            custom_auth: p::optional_data(&values, 7)?.map(Vec::from),
            invite_results: results,
            original: input.to_vec(),
            unknown_fields: signaling::unknown_fields(values, 10),
        })
    }
}

/// A complete caller-sync reply. A decoder preserves unfamiliar items; the
/// account owner must handle all supported effects before committing `cookies`.
/// An unknown item is not evidence that advancing the cursor is safe.
pub struct LiveSyncResponse {
    pub items: Vec<LiveSyncItem>,
    pub cookies: Option<Vec<u8>>,
    pub original: Vec<u8>,
    pub unknown_fields: Vec<Field>,
}

pub struct LiveSyncItem {
    pub kind: i32,
    pub body: Vec<u8>,
    pub original: Vec<u8>,
    pub unknown_fields: Vec<Field>,
}

impl LiveSyncResponse {
    pub fn decode(input: &[u8]) -> Result<Self> {
        let values = fields(input)?;
        let mut items = Vec::new();
        for value in values.iter().filter(|v| v.number == 1) {
            ensure!(items.len() < 256, "Too many call sync items");
            let raw = field_bytes(value)?;
            let nested = fields(raw)?;
            let kind = i32::try_from(required_u64(&nested, 1)? as i64)?;
            let body = required_bytes(&nested, 2)?.to_vec();
            items.push(LiveSyncItem {
                kind,
                body,
                original: raw.to_vec(),
                unknown_fields: signaling::unknown_fields(nested, 2),
            });
        }
        Ok(Self {
            items,
            cookies: p::optional_data(&values, 2)?.map(Vec::from),
            original: input.to_vec(),
            unknown_fields: signaling::unknown_fields(values, 2),
        })
    }
}

/// Caller client context retains original Strategy separately from later current
/// capability/AV snapshots. Retry seconds are not IM mode or a sync deadline.
pub struct JoinClientResponse {
    pub strategy: Vec<u8>,
    pub members: Vec<u8>,
    pub av_status: Option<Vec<u8>>,
    pub live_id: u64,
    pub cookies: Vec<u8>,
    pub retry_seconds: Option<u32>,
    pub original: Vec<u8>,
}

impl JoinClientResponse {
    pub fn decode(input: &[u8]) -> Result<Self> {
        let values = fields(input)?;
        let strategy = required_bytes(&values, 1)?;
        let members = required_bytes(&values, 2)?;
        ensure!(
            !strategy.is_empty() && !members.is_empty(),
            "Missing caller room negotiation"
        );
        fields(strategy)?;
        fields(members)?;
        for n in [3, 4] {
            if let Some(raw) = p::optional_data(&values, n)? {
                fields(raw)?;
            }
        }
        for n in [7, 8, 10] {
            signaling::optional_u32(&values, n)?;
        }
        for value in values.iter().filter(|value| value.number == 9) {
            fields(field_bytes(value)?)?;
        }
        let live_id = required_u64(&values, 5)?;
        ensure!(live_id != 0, "Missing caller live identity");
        Ok(Self {
            strategy: strategy.to_vec(),
            members: members.to_vec(),
            av_status: p::optional_data(&values, 3)?.map(Vec::from),
            live_id,
            cookies: required_bytes(&values, 6)?.to_vec(),
            retry_seconds: signaling::optional_u32(&values, 7)?,
            original: input.to_vec(),
        })
    }
}

fn message(parts: &[Vec<u8>]) -> Result<Vec<u8>> {
    let value = p::message(parts)?;
    ensure!(value.len() <= MAX_BODY, "Personal call body too large");
    Ok(value)
}
fn fields(input: &[u8]) -> Result<Vec<Field>> {
    ensure!(input.len() <= MAX_BODY, "Personal call body too large");
    signaling::decode_fields(input)
}
fn required_bytes(values: &[Field], number: u32) -> Result<&[u8]> {
    p::optional_data(values, number)?
        .ok_or_else(|| anyhow::anyhow!("Missing call bytes field {number}"))
}
fn required_u64(values: &[Field], number: u32) -> Result<u64> {
    match p::optional(values, number)? {
        Some(Value::Varint(v)) => Ok(*v),
        _ => bail!("Missing or invalid call integer field {number}"),
    }
}
fn required_u32(values: &[Field], number: u32) -> Result<u32> {
    Ok(u32::try_from(required_u64(values, number)?)?)
}
fn field_bytes(field: &Field) -> Result<&[u8]> {
    match &field.value {
        Value::Bytes(value) => Ok(value),
        _ => bail!("Invalid call bytes field {}", field.number),
    }
}
fn text(value: &[u8], maximum: usize, nonempty: bool) -> Result<()> {
    ensure!(
        value.len() <= maximum && (!nonempty || !value.is_empty()) && !value.contains(&0),
        "Invalid call text"
    );
    std::str::from_utf8(value)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_sync_preserves_later_unknown_item_and_cookie_presence() {
        let first = message(&[p::uint(1, 1), p::bytes(2, b"a")]).unwrap();
        let later = message(&[p::int32(1, -1), p::bytes(2, b"b"), p::uint(99, 7)]).unwrap();
        let wire = message(&[p::bytes(1, &first), p::bytes(1, &later), p::bytes(2, &[])]).unwrap();
        let result = LiveSyncResponse::decode(&wire).unwrap();
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.items[1].kind, -1);
        assert_eq!(result.items[1].unknown_fields.len(), 1);
        assert_eq!(result.cookies, Some(vec![]));
        assert!(LiveSyncResponse::decode(&[]).unwrap().cookies.is_none());
        let bad = message(&[p::bytes(1, &[8, 1, 8, 2, 18, 0])]).unwrap();
        assert!(LiveSyncResponse::decode(&bad).is_err());
    }

    #[test]
    fn caller_response_keeps_retry_separate_and_requires_full_widths() {
        let client = message(&[
            p::bytes(1, &[8, 1]),
            p::bytes(2, &[8, 0]),
            p::uint(5, 9),
            p::bytes(6, &[]),
            p::uint(7, 3),
        ])
        .unwrap();
        let result = JoinClientResponse::decode(&client).unwrap();
        assert_eq!(result.live_id, 9);
        assert_eq!(result.retry_seconds, Some(3));
        let mut bad = client.clone();
        bad.extend(p::uint(7, 4));
        assert!(JoinClientResponse::decode(&bad).is_err());
        let mut response = message(&[
            p::uint(1, 10),
            p::uint(2, u64::MAX),
            p::uint(3, 0),
            p::bytes(4, b"g"),
            p::bytes(5, &client),
            p::bytes(7, b"auth"),
            p::uint(100, 1),
        ])
        .unwrap();
        let result = InviteResponse::decode(&response).unwrap();
        assert_eq!(result.own_member, 0);
        assert_eq!(result.room_key, u64::MAX);
        assert_eq!(result.unknown_fields.len(), 1);
        assert_eq!(result.original, response);
        response.extend(p::uint(3, u64::MAX));
        assert!(InviteResponse::decode(&response).is_err());
        for (nested, expected) in [
            (p::bytes(1, b"peer"), 0),
            (message(&[p::bytes(1, b"peer"), p::uint(2, 7)]).unwrap(), 7),
        ] {
            let wire = message(&[
                p::uint(1, 7),
                p::uint(2, 9),
                p::uint(3, 0),
                p::bytes(4, b"group"),
                p::bytes(5, &[8, 1]),
                p::bytes(8, &nested),
            ])
            .unwrap();
            assert_eq!(
                InviteResponse::decode(&wire).unwrap().invite_results[0].1,
                expected
            );
        }
        let bad = message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, b"group"),
            p::bytes(5, &[8, 1]),
            p::bytes(
                8,
                &message(&[p::bytes(1, b"peer"), p::bytes(2, &[])]).unwrap(),
            ),
        ])
        .unwrap();
        assert!(InviteResponse::decode(&bad).is_err());
    }

    #[test]
    fn video_ringing_ack_keeps_field_4_at_ringing_type_1() {
        let sdk = message(&[p::uint(1, 0x0500_00cb), p::bytes(2, b"0x1")]).unwrap();
        let group = message(&[
            p::bytes(1, b"wechat"),
            p::uint(2, 0),
            p::bytes(3, b"voip-2p"),
            p::bytes(4, b"grp"),
            p::uint(5, 1),
            p::bytes(6, b""),
            p::uint(7, 0),
        ])
        .unwrap();
        let device = message(&[p::bytes(1, b"dev")]).unwrap();
        let inputs = VoiceInputs {
            sdk: &sdk,
            group: &group,
            device: &device,
            engine_capability: &[8, 1],
            channel_capability: &[8, 2],
            network_type: 4,
            video_length: 640,
            video_ratio: 178,
            sim_type: 65536,
            nics: &[],
        };
        let room = VoiceRoom {
            room: 11,
            room_key: 22,
            own_member: 1,
        };
        let req = acknowledge_with_mode(
            &inputs,
            room,
            CallMediaMode::Video {
                camera_enabled: true,
            },
            7,
        )
        .unwrap();
        let outer = fields(req.body()).unwrap();
        let inner = fields(required_bytes(&outer, 1).unwrap()).unwrap();
        assert_eq!(required_u64(&inner, 4).unwrap(), 1);
        assert_eq!(required_u64(&inner, 13).unwrap(), 3);
        assert_eq!(required_u64(&inner, 14).unwrap(), 640);
        assert_eq!(required_u64(&inner, 15).unwrap(), 178);

        let voice_req = acknowledge_with_mode(&inputs, room, CallMediaMode::Voice, 8).unwrap();
        let voice_outer = fields(voice_req.body()).unwrap();
        let voice_inner = fields(required_bytes(&voice_outer, 1).unwrap()).unwrap();
        assert_eq!(required_u64(&voice_inner, 13).unwrap(), 1);
    }

    #[test]
    fn accept_timeout_exit_matches_hand_encoded_exit_req() {
        let sdk = [0x08, 0x05, 0x12, 0x01, b'v'];
        let group = [
            0x0a, 0x06, b'w', b'e', b'c', b'h', b'a', b't', 0x10, 0x00, 0x1a, 0x07, b'v', b'o',
            b'i', b'p', b'-', b'2', b'p', 0x22, 0x00, 0x28, 0x01, 0x32, 0x00, 0x38, 0x00,
        ];
        let inputs = VoiceInputs {
            sdk: &sdk,
            group: &group,
            device: &[],
            engine_capability: &[8, 1],
            channel_capability: &[8, 2],
            network_type: 4,
            video_length: 0,
            video_ratio: 0,
            sim_type: 0,
            nics: &[],
        };
        let room = VoiceRoom {
            room: 0x1234,
            room_key: 300,
            own_member: 1,
        };
        // Written by hand from the official ExitReq field order (1 sdkinfo,
        // 2 group_info, 3 roomid, 4 roomkey, 5 memberid, 6 reason, 7 net_type,
        // 8 talk_fail) with the callee AcceptTimeout values: reason 4 and
        // talk_fail 1. Room 0x1234 and key 300 are two-byte varints.
        let expected = [
            &[0x0a, 0x05][..],
            &sdk,
            &[0x12, 0x1b],
            &group,
            &[0x18, 0xb4, 0x24, 0x20, 0xac, 0x02, 0x28, 0x01],
            &[0x30, 0x04, 0x38, 0x04, 0x40, 0x01],
        ]
        .concat();
        let request = exit_accept_timeout(&inputs, room, 9).unwrap();
        assert_eq!(request.command_id, Some(3380));
        assert_eq!(request.body.as_deref(), Some(expected.as_slice()));
        assert!(exit_accept_timeout(&inputs, room, 0).is_err());
    }
}
