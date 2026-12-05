//! Source-selected personal voice acceptance. The embedding owner authenticates
//! and retains the live carrier and grants the broker winner before `accept`.

use super::*;
use wechat_protocol::calls::{
    incoming::{CancelNotification, InviteNotification},
    relay::RelayTarget,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingPhase {
    Invited,
    Acknowledged,
    Joining,
    Joined,
    Ending,
    TerminalPending,
    Uncertain,
    Finished,
}
struct Invite {
    room: VoiceRoom,
    caller: String,
    caller_openid: Vec<u8>,
    callee_openid: Vec<u8>,
    caller_member: Option<u16>,
    video_mode: bool,
}

/// One incoming direct voice or video call. ACK is ringing setup, not acceptance. Only
/// the embedding broker's winning owner may request Join. These methods do not
/// verify carrier freshness, consume account sync, retry or create history.
pub struct NativeIncomingSession {
    base: NativePersonalSession,
    invite: Invite,
    phase: IncomingPhase,
    ack_spent: bool,
    join_spent: bool,
    reject_spent: bool,
    timeout_spent: bool,
}
impl NativeIncomingSession {
    /// True when the incoming offer is a video call (`room_type = 1`).
    pub fn is_video(&self) -> bool {
        self.invite.video_mode
    }
    /// Latest authenticated signaling status code reported for the remote caller.
    pub fn peer_member_status(&self) -> Option<u32> {
        self.base.peer_member_status()
    }
    /// Current remote microphone state from the authenticated AV snapshot.
    pub fn peer_microphone_muted(&self) -> Option<bool> {
        (self.phase == IncomingPhase::Joined)
            .then(|| self.base.peer_microphone_muted())
            .flatten()
    }
    /// Current remote camera state from the authenticated AV snapshot.
    pub fn peer_camera_enabled(&self) -> Option<bool> {
        (self.phase == IncomingPhase::Joined)
            .then(|| self.base.peer_camera_enabled())
            .flatten()
    }
    /// Submit a direct-call `SwitchAV` (`3197`) request toggling local microphone
    /// and/or camera status while joined.
    #[allow(clippy::too_many_arguments)]
    pub fn switch_av(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        microphone_enabled: bool,
        camera_enabled: bool,
        timestamp: u64,
        tasks: TaskIds,
    ) -> Result<()> {
        ensure!(
            self.phase == IncomingPhase::Joined,
            "Incoming SwitchAV unavailable"
        );
        self.base.switch_av(
            client,
            state,
            current,
            microphone_enabled,
            camera_enabled,
            timestamp,
            tasks,
        )
    }
    /// Call only after a current account-owned live notification has been
    /// retained and a listening controller has reserved the global call slot.
    #[allow(clippy::too_many_arguments)]
    pub fn authenticate(
        client: &impl PersonalTransport,
        state: &mut AccountState,
        authority: AppAuthority,
        host_task: u32,
        device32: [u8; 32],
        mut parameters: VoiceParameters,
        notification: &InviteNotification,
        expected_caller: &str,
    ) -> Result<Self> {
        let invite = Self::prepare_invite(state, &mut parameters, notification, expected_caller)?;
        let base = NativePersonalSession::authenticate(
            client, state, authority, host_task, device32, parameters,
        )?;
        Ok(Self::with_base(base, invite))
    }

    /// Prepare an incoming call using an already verified app identity.
    pub fn from_authenticated(
        state: &AccountState,
        authority: AppAuthority,
        app: AppSession,
        mut parameters: VoiceParameters,
        invite: &InviteNotification,
        caller: &str,
    ) -> Result<Self> {
        let invite = Self::prepare_invite(state, &mut parameters, invite, caller)?;
        let base = NativePersonalSession::from_authenticated(state, authority, app, parameters)?;
        Ok(Self::with_base(base, invite))
    }

    /// The verified app identity used by this incoming call.
    pub fn app_session(&self) -> &AppSession {
        self.base.app_session()
    }

    fn prepare_invite(
        state: &AccountState,
        parameters: &mut VoiceParameters,
        notification: &InviteNotification,
        expected_caller: &str,
    ) -> Result<Invite> {
        ensure!(
            notification.unknown_fields.is_empty(),
            "Unknown incoming invitation fields"
        );
        ensure!(
            matches!(notification.room_type, Some(1 | 2))
                && notification.app_id.as_deref() == Some("wechat")
                && notification.sub_app_id.as_deref() == Some("voip-2p"),
            "Unsupported incoming call family"
        );
        let video_mode = notification.room_type == Some(1);
        ensure!(
            notification.callee_username.as_deref() == Some(state.own_username.as_str())
                && notification.caller_username.as_deref() == Some(expected_caller)
                && expected_caller != state.own_username
                && !expected_caller.is_empty()
                && expected_caller.len() <= 128,
            "Incoming account or caller mismatch"
        );
        ensure!(
            notification.usernames.len() <= 2
                && notification
                    .usernames
                    .iter()
                    .all(|name| name == expected_caller || name == &state.own_username),
            "Unsupported incoming participants"
        );
        let room = VoiceRoom {
            room: notification
                .room_id
                .ok_or_else(|| anyhow::anyhow!("Missing incoming room"))?,
            room_key: notification
                .room_key
                .ok_or_else(|| anyhow::anyhow!("Missing incoming room key"))?,
            own_member: notification
                .member_id
                .ok_or_else(|| anyhow::anyhow!("Missing incoming member"))?,
        };
        ensure!(
            room.room != 0 && room.room_key != 0 && u16::try_from(room.own_member).is_ok(),
            "Invalid incoming room identity"
        );
        let caller_openid = notification
            .caller_openid
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Missing incoming caller identity"))?
            .as_bytes()
            .to_vec();
        let callee_openid = notification
            .callee_openid
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Missing incoming recipient identity"))?
            .as_bytes()
            .to_vec();
        ensure!(
            !caller_openid.is_empty()
                && caller_openid.len() <= 128
                && !callee_openid.is_empty()
                && callee_openid.len() <= 128
                && caller_openid != callee_openid,
            "Invalid incoming app identities"
        );
        let owner = notification.wechat_group_id.as_deref().unwrap_or("");
        ensure!(owner.len() <= 256, "Incoming owner group too large");
        let group = fields(&parameters.group)?;
        ensure!(
            number(&group, 5, None)? == 1
                && number(&group, 2, None)? == 0
                && data(&group, 4)?.is_empty(),
            "Incoming session requires fresh selected group mode"
        );
        parameters.group = bind_owner_group(&parameters.group, owner.as_bytes())?;
        let caller_member = notification
            .caller_member_id
            .map(u16::try_from)
            .transpose()?;
        if let Some(member) = caller_member {
            ensure!(
                u32::from(member) != room.own_member,
                "Incoming member collision"
            );
        }
        Ok(Invite {
            room,
            caller: expected_caller.to_owned(),
            caller_openid,
            callee_openid,
            caller_member,
            video_mode,
        })
    }

    fn with_base(mut base: NativePersonalSession, invite: Invite) -> Self {
        base.control = Some(PersonalControl {
            identity: invite.room,
            peer: invite.caller.clone(),
            origin: ControlOrigin::Incoming,
            peer_status: None,
            peer_joined: None,
            terminal: None,
            invitation_pending: false,
            pending_recipients: vec![],
        });
        base.phase = PersonalPhase::Ringing;
        base.video_mode = invite.video_mode;
        Self {
            base,
            invite,
            phase: IncomingPhase::Invited,
            ack_spent: false,
            join_spent: false,
            reject_spent: false,
            timeout_spent: false,
        }
    }
    pub fn phase(&self) -> IncomingPhase {
        self.phase
    }
    /// Latest authenticated local room/member binding. This is private call
    /// routing data and must not be exposed as a public event or diagnostic.
    pub fn room(&self) -> VoiceRoom {
        self.invite.room
    }
    /// Perform singleton ringing ACK8069. A successful ACK may be offered to
    /// controllers, but it grants neither a media stream nor permission to Join.
    pub fn ringing_ack(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<()> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Invited && !self.ack_spent,
            "Incoming ACK already spent"
        );
        self.base.reserve(tasks)?;
        self.ack_spent = true;
        self.phase = IncomingPhase::Uncertain;
        let result = self.ringing_ack_once(client, state, tasks);
        if result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>())
        {
            // Preserve the source phase for a separately authenticated Cancel;
            // the spent action is not retried with a new task.
            self.phase = IncomingPhase::Invited;
        }
        result
    }
    #[expect(clippy::too_many_lines)]
    fn ringing_ack_once(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        tasks: TaskIds,
    ) -> Result<()> {
        let mode = if self.invite.video_mode {
            personal::CallMediaMode::Video {
                camera_enabled: true,
            }
        } else {
            personal::CallMediaMode::Voice
        };
        let request = personal::acknowledge_with_mode(
            &self.base.parameters.inputs(),
            self.invite.room,
            mode,
            tasks.sdk,
        )?;
        let body = self.base.host(
            client,
            state,
            CallHostRoute::RingingAck,
            request.body(),
            tasks.host,
        )?;
        let outer = fields(&body)?;
        only(&outer, &[1, 2])?;
        ensure!(
            p::optional_data(&outer, 2)?.is_none_or(|auth| auth.is_empty()),
            "Unexpected incoming auth rotation"
        );
        let ack = fields(data(&outer, 1)?)?;
        only(&ack, &[1, 2, 3, 4, 5, 6, 7, 8, 10])?;
        ensure!(
            number(&ack, 1, None)? == self.invite.room.room
                && number(&ack, 2, None)? == self.invite.room.room_key,
            "Incoming ACK room mismatch"
        );
        let member = u16::try_from(number(&ack, 3, None)?)?;
        let live_id = number(&ack, 4, Some(0))?;
        for tag in [5, 6, 7, 8, 10] {
            p::optional_data(&ack, tag)?;
        }
        self.invite.room.own_member = u32::from(member);
        self.base
            .control
            .as_mut()
            .expect("incoming control")
            .identity = self.invite.room;
        let group = fields(&self.base.parameters.group)?;
        let cloud_group = std::str::from_utf8(data(&group, 4)?)?;
        self.base.parameters.group =
            replace_group_with_flag(&self.base.parameters.group, live_id, cloud_group, 1)?;
        // ACK6 is MemList(seq1/member2); it is not LiveSync item10(seq3/member4).
        let (sequence, members) = if let Some(raw) = p::optional_data(&ack, 6)? {
            let list = fields(raw)?;
            only(&list, &[1, 2, 3])?;
            p::optional_data(&list, 3)?;
            let sequence = u32::try_from(number(&list, 1, Some(0))?)?;
            let members = if sequence == 0 {
                BTreeMap::new()
            } else {
                parse_roster_entries(
                    repeated(&list, 2, 16)?,
                    &self.base.own_username,
                    &self.invite.caller,
                )?
            };
            (sequence, members)
        } else {
            (0, BTreeMap::new())
        };
        for (name, entry) in &members {
            let expected = if name == &self.base.own_username {
                &self.invite.callee_openid
            } else {
                &self.invite.caller_openid
            };
            ensure!(
                &entry.openid == expected,
                "Incoming ACK app identity mismatch"
            );
            if name == &self.base.own_username {
                ensure!(entry.member == member, "Incoming ACK own member mismatch");
            } else if let Some(expected) = self.invite.caller_member {
                ensure!(
                    entry.member == expected,
                    "Incoming ACK caller member mismatch"
                );
            }
        }
        if sequence != 0 {
            if let Some(action) = termination::classify(
                termination::Origin::Callee,
                3,
                members
                    .get(&self.base.own_username)
                    .map(|entry| entry.status),
                members.get(&self.invite.caller).map(|entry| entry.status),
                false,
            )? {
                ensure!(
                    matches!(action, RemoteTermination::LocalStop(_)),
                    "Unsupported incoming ACK terminal operation"
                );
                self.base
                    .control
                    .as_mut()
                    .expect("incoming control")
                    .terminal = Some(action);
                self.base.phase = PersonalPhase::Finished;
                self.phase = IncomingPhase::Finished;
                return Ok(());
            }
        }
        if self.invite.caller_member.is_none() {
            self.invite.caller_member = members.get(&self.invite.caller).map(|entry| entry.member);
        }
        ensure!(
            self.invite
                .caller_member
                .is_none_or(|caller| caller != member)
                && live_id != 0,
            "Incomplete incoming ACK control context"
        );
        let strategy = p::optional_data(&ack, 7)?.unwrap_or_default();
        if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
            // Field numbers only: shows whether the ringing ACK carries relay endpoints
            // (strategy field 1) or connections (field 15) for an early relay check-in.
            let ack_tags: Vec<u32> = ack.iter().map(|f| f.number).collect();
            let strategy_tags: Vec<u32> = fields(strategy)
                .map(|parsed| parsed.iter().map(|f| f.number).collect())
                .unwrap_or_default();
            eprintln!(
                "[wechat-call-video] incoming ack fields={ack_tags:?} strategy_len={} strategy_fields={strategy_tags:?}",
                strategy.len()
            );
        }
        ensure!(
            number(&fields(strategy)?, 14, Some(0))? & (1 << 36) == 0,
            "Alternate incoming sync unsupported"
        );
        // Original entries below bind identities only. They do not fabricate an
        // accepted roster when the initial ACK sequence is absent/stale.
        let mut original_members = BTreeMap::from([(
            self.base.own_username.clone(),
            Member {
                member,
                status: 0,
                openid: self.invite.callee_openid.clone(),
            },
        )]);
        if let Some(caller_member) = self.invite.caller_member {
            original_members.insert(
                self.invite.caller.clone(),
                Member {
                    member: caller_member,
                    status: 0,
                    openid: self.invite.caller_openid.clone(),
                },
            );
        }
        self.base.active = Some(ActiveRoom {
            identity: self.invite.room,
            peer: self.invite.caller.clone(),
            live_id,
            cookies: p::optional_data(&ack, 5)?.unwrap_or_default().to_vec(),
            strategy: Zeroizing::new(strategy.to_vec()),
            members,
            original_members,
            unbound_peer_openid: self
                .invite
                .caller_member
                .is_none()
                .then(|| self.invite.caller_openid.clone()),
            member_sequence: sequence,
            cap_sequence: 0,
            engine: vec![],
            channel: vec![],
            av_sequence: 0,
            av: BTreeMap::new(),
            video_mode: self.invite.video_mode,
            media_taken: false,
        });
        self.base.phase = PersonalPhase::Ringing;
        self.phase = IncomingPhase::Acknowledged;
        Ok(())
    }
    /// The broker winner accepts with actual callee Join3361. Timestamp8 is the
    /// source-selected literal0; this does not reuse a caller Invite response.
    pub fn accept(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<()> {
        self.accept_with_camera(client, state, current, self.invite.video_mode, tasks)
    }

    /// Accept an incoming direct call with explicit initial camera state (ignored for voice offers).
    pub fn accept_with_camera(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        camera_enabled: bool,
        tasks: TaskIds,
    ) -> Result<()> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Acknowledged && !self.join_spent,
            "Incoming call not acknowledged or Join spent"
        );
        self.base.reserve(tasks)?;
        self.join_spent = true;
        self.phase = IncomingPhase::Joining;
        let result = self.accept_once(client, state, current, camera_enabled, tasks);
        if let Err(error) = &result {
            if error.is::<CallRpcNotSubmitted>() {
                self.phase = IncomingPhase::Acknowledged;
                self.base.phase = PersonalPhase::Ringing;
            } else if !error.is::<UnsupportedCallMedia>() {
                self.phase = IncomingPhase::Uncertain;
                self.base.phase = PersonalPhase::Uncertain;
            }
        }
        result
    }
    fn accept_once(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        camera_enabled: bool,
        tasks: TaskIds,
    ) -> Result<()> {
        let mode = if self.invite.video_mode {
            personal::CallMediaMode::Video { camera_enabled }
        } else {
            personal::CallMediaMode::Voice
        };
        let request = personal::join_with_mode(
            &self.base.parameters.inputs(),
            self.invite.room,
            mode,
            0,
            tasks.sdk,
        )?;
        let raw = self.transfer(
            client,
            state,
            current,
            CallOperation::Join,
            request.body.as_deref().expect("prepared Join"),
            tasks.host,
        )?;
        let joined = fields(&raw)?;
        only(
            &joined,
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18],
        )?;
        ensure!(
            number(&joined, 1, None)? == self.invite.room.room
                && number(&joined, 2, None)? == self.invite.room.room_key,
            "Incoming Join room mismatch"
        );
        let expected_room_type = mode.room_type();
        ensure!(
            number(&joined, 8, Some(expected_room_type))? == expected_room_type
                && number(&joined, 18, Some(0))? == 0,
            "Unsupported incoming Join mode"
        );
        // Tags5/6 are opaque compatibility fields in this selected message.
        if let Some(value) = p::optional(&joined, 5)? {
            ensure!(
                matches!(value, Value::Varint(_)),
                "Invalid incoming opaque field"
            );
        }
        repeated(&joined, 6, 16)?;
        let own_member = u16::try_from(number(&joined, 3, None)?)?;
        let room = VoiceRoom {
            room: self.invite.room.room,
            room_key: self.invite.room.room_key,
            own_member: u32::from(own_member),
        };
        let raw_members = data(&joined, 13)?;
        let members = roster(
            raw_members,
            &self.base.own_username,
            &self.invite.caller,
            own_member,
        )?;
        ensure!(
            members[&self.invite.caller].status == 1
                && members[&self.invite.caller].openid == self.invite.caller_openid
                && members[&self.base.own_username].openid == self.invite.callee_openid
                && self
                    .invite
                    .caller_member
                    .is_none_or(|member| member == members[&self.invite.caller].member),
            "Incoming Join participant mismatch"
        );
        let control = self.base.control.as_mut().expect("incoming control");
        control.identity = room;
        control.peer_joined = Some(true);
        self.invite.room = room;
        self.base.phase = PersonalPhase::Joined;
        self.phase = IncomingPhase::Joined;
        let strategy = data(&joined, 4)?;
        let parsed_strategy = fields(strategy)?;
        ensure!(
            number(&parsed_strategy, 14, None)? & (1 << 36) == 0,
            "Alternate incoming sync unsupported"
        );
        let live_id = number(&joined, 11, None)?;
        ensure!(live_id != 0, "Missing incoming live identity");
        let old_group = fields(&self.base.parameters.group)?;
        let cloud_group = std::str::from_utf8(data(&old_group, 4)?)?;
        self.base.parameters.group =
            replace_group_with_flag(&self.base.parameters.group, live_id, cloud_group, 1)?;
        let (cap_sequence, engine, channel) = cap(data(&parsed_strategy, 13)?)?;
        let (av_sequence, av) = av(
            data(&joined, 9)?,
            own_member,
            members[&self.invite.caller].member,
        )?;
        let member_sequence = u32::try_from(number(&fields(raw_members)?, 1, Some(0))?)?;
        if let Some(acked) = self.base.active.as_ref() {
            ensure!(
                member_sequence >= acked.member_sequence,
                "Incoming Join roster sequence regressed"
            );
            if member_sequence == acked.member_sequence && member_sequence != 0 {
                ensure!(
                    members
                        .iter()
                        .all(|(name, entry)| acked
                            .members
                            .get(name)
                            .is_some_and(|old| old.member == entry.member
                                && old.openid == entry.openid
                                && old.status == entry.status)),
                    "Incoming Join changed a stale roster"
                );
            }
        }

        self.base.active = Some(ActiveRoom {
            identity: room,
            peer: self.invite.caller.clone(),
            live_id,
            cookies: data(&joined, 12)?.to_vec(),
            strategy: Zeroizing::new(strategy.to_vec()),
            original_members: members.clone(),
            unbound_peer_openid: None,
            members,
            member_sequence,
            cap_sequence,
            engine,
            channel,
            av_sequence,
            av,
            video_mode: self.invite.video_mode,
            media_taken: false,
        });
        let _ = self.base.media_ready(state, current)?;
        Ok(())
    }
    fn transfer(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        operation: CallOperation,
        inner: &[u8],
        host_task: u32,
    ) -> Result<Vec<u8>> {
        let parameters = AppFrameParameters {
            sdk_version: self.base.parameters.sdk_version()?,
            cloud_device_id: &self.base.parameters.cloud_device_id,
            host_client_version: state.device.client_version as u32,
            app_config_version: self.base.parameters.app_config_version,
        };
        let body =
            app_frame::prepare_transfer(&self.base.app, current, operation, inner, &parameters)?;
        let reply = self
            .base
            .host(client, state, CallHostRoute::Transfer, &body, host_task)?;
        app_frame::decode_transfer_reply(&self.base.app, current, operation, &reply)
    }
    /// Decline only the source ACKed-callee state. Pre-ACK busy/other-device
    /// paths have separate operations and are not substituted here.
    pub fn reject(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<()> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Acknowledged && !self.reject_spent,
            "Incoming rejection unavailable"
        );
        self.base.reserve(tasks)?;
        self.reject_spent = true;
        self.phase = IncomingPhase::Ending;
        let result: Result<()> = (|| {
            let request =
                personal::reject(&self.base.parameters.inputs(), self.invite.room, tasks.sdk)?;
            let raw = self.transfer(
                client,
                state,
                current,
                CallOperation::Reject,
                request.body.as_deref().expect("prepared Reject"),
                tasks.host,
            )?;
            let reply = fields(&raw)?;
            only(&reply, &[1, 2, 3])?;
            if let Some(members) = p::optional_data(&reply, 3)? {
                fields(members)?;
            }
            ensure!(
                number(&reply, 1, None)? == self.invite.room.room
                    && number(&reply, 2, None)? == self.invite.room.room_key,
                "Incoming Reject room mismatch"
            );
            Ok(())
        })();
        let unsent = result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>());
        self.phase = if result.is_ok() {
            IncomingPhase::Finished
        } else if unsent {
            IncomingPhase::Acknowledged
        } else {
            IncomingPhase::Uncertain
        };
        self.base.phase = if result.is_ok() {
            PersonalPhase::Finished
        } else if unsent {
            PersonalPhase::Ringing
        } else {
            PersonalPhase::Uncertain
        };
        result
    }
    pub fn poll(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<SyncProgress> {
        ensure!(
            matches!(
                self.phase,
                IncomingPhase::Acknowledged | IncomingPhase::Joined
            ),
            "Incoming sync unavailable"
        );
        let result = self.base.poll(client, state, current, tasks);
        if result.is_ok() && self.invite.caller_member.is_none() {
            self.invite.caller_member = self
                .base
                .active
                .as_ref()
                .and_then(|active| active.original_members.get(&self.invite.caller))
                .map(|member| member.member);
        }
        if self.base.phase == PersonalPhase::Uncertain {
            self.phase = IncomingPhase::Uncertain;
        }
        if let Ok(SyncProgress::Terminal(action)) = result.as_ref() {
            self.phase = if matches!(action, RemoteTermination::LocalStop(_)) {
                IncomingPhase::Finished
            } else {
                IncomingPhase::TerminalPending
            };
        }
        result
    }
    /// Source-classified remote cleanup, separate from local user hangup.
    pub fn finish_remote(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
        talk_success: bool,
    ) -> Result<()> {
        ensure!(
            self.phase == IncomingPhase::TerminalPending,
            "No incoming remote teardown"
        );
        self.phase = IncomingPhase::Ending;
        let result = self
            .base
            .finish_remote(client, state, current, tasks, talk_success);
        self.phase = if result.is_ok() {
            IncomingPhase::Finished
        } else {
            IncomingPhase::Uncertain
        };
        result
    }
    pub fn media_ready(&self, state: &AccountState, current: AppAuthority) -> Result<bool> {
        ensure!(
            self.phase == IncomingPhase::Joined,
            "Incoming media unavailable"
        );
        self.base.media_ready(state, current)
    }
    pub fn relay_candidates(&self) -> Result<Vec<(usize, usize, std::net::SocketAddr)>> {
        ensure!(
            self.phase == IncomingPhase::Joined,
            "Incoming media unavailable"
        );
        self.base.relay_candidates()
    }
    /// List valid UDP relay candidates from the ringing `ConfAck` strategy while
    /// awaiting Answer/Reject, or an empty list if the ACK omitted relay endpoints.
    pub fn ringing_relay_candidates(&self) -> Result<Vec<(usize, usize, std::net::SocketAddr)>> {
        ensure!(
            self.phase == IncomingPhase::Acknowledged,
            "Incoming ringing relay unavailable"
        );
        self.base.relay_candidates()
    }
    /// Extract a UDP relay check-in target from the ringing `ConfAck` strategy so
    /// the callee can complete relay check-in ahead of `Join` and capture the
    /// caller's initial video IDR keyframe. Returns `Ok(None)` when the ACK
    /// strategy does not carry relay candidates.
    pub fn ringing_relay_target(
        &self,
        state: &AccountState,
        current: AppAuthority,
        connection_index: usize,
        udp_index: usize,
    ) -> Result<Option<RelayTarget>> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Acknowledged,
            "Incoming ringing relay unavailable"
        );
        self.base.ringing_relay_target_for_active(
            connection_index,
            udp_index,
            "Missing incoming room",
        )
    }
    pub fn take_media(
        &mut self,
        state: &AccountState,
        current: AppAuthority,
        connection_index: usize,
        udp_index: usize,
    ) -> Result<NegotiatedMedia> {
        ensure!(
            self.phase == IncomingPhase::Joined,
            "Incoming media unavailable"
        );
        self.base
            .take_media(state, current, connection_index, udp_index)
    }
    pub fn exit(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
        talk_success: bool,
    ) -> Result<()> {
        ensure!(
            self.phase == IncomingPhase::Joined,
            "Incoming exit unavailable"
        );
        self.phase = IncomingPhase::Ending;
        let result = self.base.exit(client, state, current, tasks, talk_success);
        self.phase = if result.is_ok() {
            IncomingPhase::Finished
        } else {
            IncomingPhase::Uncertain
        };
        result
    }
    /// End an ACKed, unanswered offer at its ring limit as the official client
    /// does (AcceptTimeout): one Exit3380 with wire reason 4 and `talk_fail`
    /// set. Never Reject and no ACK update. The owner ends the call locally
    /// whatever the outcome; a failed or uncertain Exit is not retried.
    pub fn accept_timeout(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<()> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Acknowledged && !self.timeout_spent,
            "Incoming ring timeout unavailable"
        );
        self.base.reserve(tasks)?;
        self.timeout_spent = true;
        self.phase = IncomingPhase::Ending;
        let room = self.invite.room;
        let result: Result<()> = (|| {
            let inputs = self.base.parameters.inputs();
            let request = personal::exit_accept_timeout(&inputs, room, tasks.sdk)?;
            let inner = request.body.as_deref().expect("prepared ring-timeout Exit");
            let operation = CallOperation::Exit;
            let raw = self.transfer(client, state, current, operation, inner, tasks.host)?;
            let exit = fields(&raw)?;
            ensure!(
                number(&exit, 1, None)? == room.room
                    && number(&exit, 2, None)? == room.room_key
                    && number(&exit, 3, None)? == u64::from(room.own_member),
                "Incoming ring-timeout Exit identity mismatch"
            );
            Ok(())
        })();
        let unsent = result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>());
        // A known unsent Exit keeps the ACKed phase for a later Cancel, as Reject does.
        let (phase, base) = match (&result, unsent) {
            (Ok(()), _) => (IncomingPhase::Finished, PersonalPhase::Finished),
            (Err(_), true) => (IncomingPhase::Acknowledged, PersonalPhase::Ringing),
            (Err(_), false) => (IncomingPhase::Uncertain, PersonalPhase::Uncertain),
        };
        self.phase = phase;
        self.base.phase = base;
        result
    }
    /// Only a separately authenticated, matching cancellation while invited or
    /// ACKed retires this callee. Joined calls need their own terminal evidence.
    pub fn retire_cancel(
        &mut self,
        state: &AccountState,
        current: AppAuthority,
        cancel: &CancelNotification,
    ) -> Result<bool> {
        self.base.check(state, current)?;
        if !matches!(
            self.phase,
            IncomingPhase::Invited | IncomingPhase::Acknowledged
        ) {
            return Ok(false);
        }
        ensure!(
            cancel.unknown_fields.is_empty(),
            "Unknown incoming cancellation fields"
        );
        if cancel.room_id != Some(self.invite.room.room)
            || cancel.room_key != Some(self.invite.room.room_key)
            || cancel.member_id != Some(self.invite.room.own_member)
        {
            return Ok(false);
        }
        self.phase = IncomingPhase::Finished;
        self.base.phase = PersonalPhase::Finished;
        Ok(true)
    }
}
fn bind_owner_group(raw: &[u8], owner: &[u8]) -> Result<Vec<u8>> {
    let values = fields(raw)?;
    let old = p::optional_data(&values, 6)?.unwrap_or_default();
    ensure!(
        old.is_empty() || old == owner,
        "Incoming owner-group mismatch"
    );
    let mut encoded = Vec::new();
    for field in values {
        if field.number == 6 {
            continue;
        }
        encoded.push(match field.value {
            Value::Varint(value) => p::uint(field.number, value),
            Value::Bytes(value) => p::bytes(field.number, &value),
            _ => bail!("Unsupported incoming group wire type"),
        });
    }
    encoded.push(p::bytes(6, owner));
    p::message(&encoded)
}

#[cfg(test)]
mod tests;
