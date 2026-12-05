//! The filter of `wx calls session wait`: which session events and media
//! reports end a wait.
use super::*;

use clap::builder::{PossibleValuesParser, TypedValueParser};
use serde::de::DeserializeOwned;
use wechat_core::call_types::{
    CallControl, CallMembership, CallParticipant, CallParticipantStatusKind,
};

/// The `--state` values: the serde names of [`CallState`].
const CALL_STATES: &[&str] = &[
    "offered",
    "dialing",
    "ringing",
    "connecting",
    "connected",
    "ending",
    "ended",
    "uncertain",
];
/// The `--peer-status` and `--participant-status` values: the serde names of
/// [`CallParticipantStatusKind`].
const STATUS_KINDS: &[&str] = &[
    "undefined",
    "joined",
    "invited",
    "acknowledged",
    "left",
    "cancelled",
    "busy",
    "rejected",
    "no_response",
    "unknown",
];
/// The `--membership` values: the serde names of [`CallMembership`].
const MEMBERSHIPS: &[&str] = &["invited", "joined", "left", "unknown"];
/// The `--control-kind` values: the serde names of [`ControlKind`].
const CONTROL_KINDS: &[&str] = &["microphone", "camera"];

/// The control a `--control-kind` wait looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ControlKind {
    /// The microphone: [`CallControl::Microphone`] or `microphoneEnabled`.
    Microphone,
    /// The camera: [`CallControl::Camera`] or `cameraEnabled`.
    Camera,
}

/// A parser that accepts one of `names` and reads it as the value with that
/// serde name, so `--help` keeps listing the names.
fn serde_value<T>(names: &'static [&'static str]) -> impl TypedValueParser<Value = T>
where
    T: DeserializeOwned + Clone + Send + Sync + 'static,
{
    PossibleValuesParser::new(names.iter().copied())
        .try_map(|name| serde_json::from_value::<T>(Value::String(name)))
}

fn default_wait_timeout() -> u64 {
    30
}

fn default_hz_tolerance() -> f64 {
    25.0
}

#[derive(Args, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SessionWaitArgs {
    #[command(flatten)]
    #[serde(skip)]
    pub(crate) target: SessionTargetArgs,
    /// Only consider events with sequence number strictly greater than this value; 0 counts every buffered event, earlier calls' too.
    ///
    /// The default, 0, also matches events the session buffered before the
    /// wait started: a state reached just before `wait` counts, and so do the
    /// events of earlier calls in the same session. For a later call, pass
    /// --call-id, or pass the `eventSeq` that `dial`, `answer` or the previous
    /// `wait` printed.
    #[arg(long, default_value_t = 0)]
    pub(crate) after: u64,
    /// Seconds to wait before failing with a timeout error.
    #[arg(long, default_value_t = 30)]
    #[serde(default = "default_wait_timeout")]
    pub(crate) timeout: u64,
    /// Match events whose type equals one of these values (repeatable).
    #[arg(long = "event")]
    pub(crate) events: Vec<String>,
    /// Restrict matching to events for this call ID.
    #[arg(long)]
    pub(crate) call_id: Option<String>,
    /// Match call.state events reaching one of these states (repeatable); offered also matches call.offered.
    ///
    /// An incoming call that can be answered arrives as a call.offered event,
    /// not as a call.state event, so `offered` matches both.
    #[arg(long = "state", value_parser = serde_value::<CallState>(CALL_STATES))]
    pub(crate) states: Vec<CallState>,
    /// Match call.peer_status events reaching one of these kinds (repeatable).
    #[arg(long = "peer-status", value_parser = serde_value::<CallParticipantStatusKind>(STATUS_KINDS))]
    pub(crate) peer_statuses: Vec<CallParticipantStatusKind>,
    /// Match reports of this control (microphone or camera); in a conference, give --control-value too.
    ///
    /// A direct call reports the other side's control as a call.control event.
    /// A conference reports each member's microphone and camera in
    /// participant.updated, which carries the member's whole state rather than
    /// which control changed. With --control-value, a participant.updated event
    /// matches when this control has that value. Without it, only call.control
    /// events match. Pass --participant to watch one member, since every
    /// member's updates (this account's own included) match otherwise, and pass
    /// --after, since a buffered update where the value was already set
    /// matches at once.
    #[arg(long, value_parser = serde_value::<ControlKind>(CONTROL_KINDS))]
    pub(crate) control_kind: Option<ControlKind>,
    /// Match a control with this value: true means a muted microphone or a camera that is on.
    ///
    /// With --control-kind, this also matches a conference member's
    /// participant.updated event. Without it, only call.control events match.
    #[arg(long)]
    pub(crate) control_value: Option<bool>,
    /// Match participant.updated, call.control, or call.peer_status for this participant or contact ID.
    #[arg(long)]
    pub(crate) participant: Option<String>,
    /// Match participant.updated events with this membership (invited, joined, left, unknown).
    #[arg(long, value_parser = serde_value::<CallMembership>(MEMBERSHIPS))]
    pub(crate) membership: Option<CallMembership>,
    /// Match participant.updated events with this status kind.
    #[arg(long, value_parser = serde_value::<CallParticipantStatusKind>(STATUS_KINDS))]
    pub(crate) participant_status: Option<CallParticipantStatusKind>,
    /// Match participant.updated events where microphoneEnabled equals this value.
    #[arg(long)]
    pub(crate) mic: Option<bool>,
    /// Match participant.updated events where cameraEnabled equals this value.
    #[arg(long)]
    pub(crate) camera: Option<bool>,
    /// Match conference.invitations events containing an invitation for this group ID.
    #[arg(long)]
    pub(crate) group: Option<String>,
    /// Wait until received audio frame count reaches at least this value.
    #[arg(long)]
    pub(crate) audio_frames: Option<u64>,
    /// Wait until received audio RMS level reaches at least this dBFS value (e.g. -35).
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) min_rms_db: Option<f64>,
    /// Wait until received audio dominant tone frequency is within --hz-tolerance of this Hz value.
    #[arg(long)]
    pub(crate) dominant_hz: Option<f64>,
    /// Frequency tolerance in Hz used with --dominant-hz.
    #[arg(long, default_value_t = 25.0)]
    #[serde(default = "default_hz_tolerance")]
    pub(crate) hz_tolerance: f64,
    /// Wait until received video frame count reaches at least this value.
    #[arg(long)]
    pub(crate) video_frames: Option<u64>,
    /// Restrict --audio-frames, --min-rms-db, --dominant-hz, or --video-frames to this track ID.
    #[arg(long)]
    pub(crate) track: Option<u32>,
}

impl SessionWaitArgs {
    pub(super) fn has_media_predicate(&self) -> bool {
        self.audio_frames.is_some()
            || self.min_rms_db.is_some()
            || self.dominant_hz.is_some()
            || self.video_frames.is_some()
    }

    pub(super) fn has_event_predicate(&self) -> bool {
        !self.events.is_empty() || self.has_call_event_predicate()
    }

    /// True when a filter reads the daemon event itself, not only its type
    /// and call ID.
    fn has_call_event_predicate(&self) -> bool {
        !self.states.is_empty()
            || !self.peer_statuses.is_empty()
            || self.control_kind.is_some()
            || self.control_value.is_some()
            || self.participant.is_some()
            || self.membership.is_some()
            || self.participant_status.is_some()
            || self.mic.is_some()
            || self.camera.is_some()
            || self.group.is_some()
    }

    pub(super) fn matches_media(&self, report: &MediaInspectionReport) -> bool {
        if let Some(min_frames) = self.audio_frames {
            let frames = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(0, |t| t.frames),
                None => report.audio_receive.iter().map(|t| t.frames).sum(),
            };
            if frames < min_frames {
                return false;
            }
        }
        if let Some(min_rms) = self.min_rms_db {
            let rms = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(-90.0, |t| t.rms_db),
                None => report
                    .audio_receive
                    .iter()
                    .map(|t| t.rms_db)
                    .fold(-90.0f64, f64::max),
            };
            if rms < min_rms {
                return false;
            }
        }
        if let Some(target_hz) = self.dominant_hz {
            let tol = self.hz_tolerance.abs().max(1.0);
            let matched = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .and_then(|t| t.dominant_hz)
                    .is_some_and(|hz| (hz - target_hz).abs() <= tol),
                None => report
                    .audio_receive
                    .iter()
                    .filter_map(|t| t.dominant_hz)
                    .any(|hz| (hz - target_hz).abs() <= tol),
            };
            if !matched {
                return false;
            }
        }
        if let Some(min_vframes) = self.video_frames {
            let frames = match self.track {
                Some(id) => report
                    .video_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(0, |t| t.frames),
                None => report.video_receive.iter().map(|t| t.frames).sum(),
            };
            if frames < min_vframes {
                return false;
            }
        }
        true
    }

    /// True when a session event passes every event filter. `--event` and
    /// `--call-id` read the session's envelope, so they also apply to the
    /// session's own events; the other filters read the daemon event.
    pub(super) fn matches_event(&self, event: &Value) -> bool {
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return false;
        };
        if let Some(want_call) = self.call_id.as_deref() {
            let ev_call = event
                .get("callId")
                .and_then(Value::as_str)
                .or_else(|| event.pointer("/call/callId").and_then(Value::as_str))
                .or_else(|| event.pointer("/offer/callId").and_then(Value::as_str));
            if ev_call != Some(want_call) {
                return false;
            }
        }
        if !self.events.is_empty() && !self.events.iter().any(|e| e == kind) {
            return false;
        }
        if !self.has_call_event_predicate() {
            return true;
        }
        call_event(event).is_some_and(|event| self.matches_call_event(&event))
    }

    fn matches_call_event(&self, event: &CallEvent) -> bool {
        self.matches_state(event)
            && self.matches_peer_status(event)
            && self.matches_control(event)
            && self.matches_member(event)
            && self.matches_participant(event)
            && self.matches_group(event)
    }

    /// `--state`. An incoming call that can be answered arrives as
    /// `call.offered`, so `offered` matches that event too.
    fn matches_state(&self, event: &CallEvent) -> bool {
        if self.states.is_empty() {
            return true;
        }
        match event {
            CallEvent::State { call } => self.states.contains(&call.state),
            CallEvent::Offered { .. } => self.states.contains(&CallState::Offered),
            _ => false,
        }
    }

    fn matches_peer_status(&self, event: &CallEvent) -> bool {
        if self.peer_statuses.is_empty() {
            return true;
        }
        matches!(event, CallEvent::PeerStatus { status, .. } if self.peer_statuses.contains(&status.kind))
    }

    /// `--control-kind` and `--control-value`. A direct call reports a control
    /// as `call.control`; a conference reports a member's state in
    /// `participant.updated`, which says what the value is, not what changed,
    /// so it takes both flags.
    fn matches_control(&self, event: &CallEvent) -> bool {
        if self.control_kind.is_none() && self.control_value.is_none() {
            return true;
        }
        match event {
            CallEvent::Control { control, .. } => {
                let (kind, value) = match *control {
                    CallControl::Microphone { muted } => (ControlKind::Microphone, muted),
                    CallControl::Camera { enabled } => (ControlKind::Camera, enabled),
                };
                self.control_kind.is_none_or(|want| want == kind)
                    && self.control_value.is_none_or(|want| want == value)
            }
            CallEvent::ParticipantUpdated { participant, .. } => {
                let (Some(kind), Some(want)) = (self.control_kind, self.control_value) else {
                    return false;
                };
                let value = match kind {
                    ControlKind::Microphone => participant.microphone_enabled.map(|on| !on),
                    ControlKind::Camera => participant.camera_enabled,
                };
                value == Some(want)
            }
            _ => false,
        }
    }

    /// `--membership`, `--participant-status`, `--mic` and `--camera`, which
    /// read a conference member's `participant.updated` event.
    fn matches_member(&self, event: &CallEvent) -> bool {
        if self.membership.is_none()
            && self.participant_status.is_none()
            && self.mic.is_none()
            && self.camera.is_none()
        {
            return true;
        }
        let CallEvent::ParticipantUpdated { participant, .. } = event else {
            return false;
        };
        let CallParticipant {
            membership,
            status,
            microphone_enabled,
            camera_enabled,
            ..
        } = participant;
        self.membership.is_none_or(|want| want == *membership)
            && self
                .participant_status
                .is_none_or(|want| status.is_some_and(|status| status.kind == want))
            && self
                .mic
                .is_none_or(|want| *microphone_enabled == Some(want))
            && self.camera.is_none_or(|want| *camera_enabled == Some(want))
    }

    fn matches_participant(&self, event: &CallEvent) -> bool {
        let Some(want) = self.participant.as_deref() else {
            return true;
        };
        match event {
            CallEvent::ParticipantUpdated { participant, .. } => {
                participant.participant_id == want || participant.contact_id == want
            }
            CallEvent::Control { participant_id, .. }
            | CallEvent::PeerStatus { participant_id, .. } => participant_id == want,
            _ => false,
        }
    }

    fn matches_group(&self, event: &CallEvent) -> bool {
        let Some(want) = self.group.as_deref() else {
            return true;
        };
        matches!(event, CallEvent::ConferenceInvitations { invitations }
            if invitations.iter().any(|invitation| invitation.group_id == want))
    }
}

/// The daemon event inside a session event, without the `seq` and `ts` the
/// session adds; `None` for the session's own events, such as
/// `session.started` or `media.attached`.
fn call_event(event: &Value) -> Option<CallEvent> {
    let mut fields = event.as_object()?.clone();
    fields.remove("seq");
    fields.remove("ts");
    serde_json::from_value(Value::Object(fields)).ok()
}

pub(super) fn matches_media_entry(
    args: &SessionWaitArgs,
    entry: &(String, MediaInspectionReport),
) -> bool {
    args.call_id.as_deref().is_none_or(|id| id == entry.0) && args.matches_media(&entry.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_core::call_types::{
        CallKind, CallOffer, CallParticipantStatus, CallPendingOffer, CallPendingPhase, CallView,
    };

    /// `event` as the session buffers it: the daemon's JSON plus `seq` and `ts`.
    fn buffered(event: &CallEvent) -> Value {
        let bus = SharedEventBus::new(None, None).unwrap();
        bus.emit_call_event(event);
        bus.events_after(0, 1).remove(0)
    }

    fn offer(call_id: &str) -> CallEvent {
        CallEvent::Offered {
            offer: CallOffer {
                call_id: call_id.into(),
                revision: 3,
                kind: CallKind::Direct,
                call_type: CallType::Voice,
                caller_id: "wxid_alice".into(),
            },
        }
    }

    fn call_state(call_id: &str, state: CallState) -> CallEvent {
        CallEvent::State {
            call: CallView {
                call_id: call_id.into(),
                revision: 4,
                kind: CallKind::Direct,
                call_type: CallType::Voice,
                direction: CallDirection::Incoming,
                state,
                owned_by_this_client: false,
                group_id: None,
                participants: vec![],
                controls: vec![],
            },
        }
    }

    /// A conference member's `participant.updated` with these camera and
    /// microphone values.
    fn member(camera: Option<bool>, microphone: Option<bool>) -> CallEvent {
        CallEvent::ParticipantUpdated {
            call_id: "conf-1".into(),
            revision: 2,
            participant: CallParticipant {
                participant_id: "p-bob".into(),
                contact_id: "wxid_bob".into(),
                membership: CallMembership::Joined,
                status: Some(CallParticipantStatus::from_code(1)),
                microphone_enabled: microphone,
                camera_enabled: camera,
            },
        }
    }

    fn control(control: CallControl) -> CallEvent {
        CallEvent::Control {
            call_id: "call-1".into(),
            participant_id: "wxid_bob".into(),
            control,
        }
    }

    fn matches(args: &SessionWaitArgs, event: &CallEvent) -> bool {
        args.matches_event(&buffered(event))
    }

    #[test]
    fn wait_matcher_filters_events_and_media_predicates() {
        let peer = CallEvent::PeerStatus {
            call_id: "call-1".into(),
            participant_id: "wxid_bob".into(),
            status: CallParticipantStatus::from_code(3),
        };
        let args = SessionWaitArgs {
            peer_statuses: vec![CallParticipantStatusKind::Acknowledged],
            participant: Some("wxid_bob".into()),
            ..Default::default()
        };
        assert!(matches(&args, &peer));
        let wrong = SessionWaitArgs {
            peer_statuses: vec![CallParticipantStatusKind::Joined],
            ..Default::default()
        };
        assert!(!matches(&wrong, &peer));

        let muted = control(CallControl::Microphone { muted: true });
        let mic_wait = SessionWaitArgs {
            control_kind: Some(ControlKind::Microphone),
            control_value: Some(true),
            ..Default::default()
        };
        assert!(matches(&mic_wait, &muted));
        let unmute_wait = SessionWaitArgs {
            control_kind: Some(ControlKind::Microphone),
            control_value: Some(false),
            ..Default::default()
        };
        assert!(!matches(&unmute_wait, &muted));

        let part_wait = SessionWaitArgs {
            participant: Some("wxid_bob".into()),
            membership: Some(CallMembership::Joined),
            participant_status: Some(CallParticipantStatusKind::Joined),
            mic: Some(false),
            camera: Some(true),
            ..Default::default()
        };
        assert!(matches(&part_wait, &member(Some(true), Some(false))));
        assert!(!matches(&part_wait, &member(None, Some(false))));
    }

    #[test]
    fn state_offered_matches_an_incoming_offer() {
        let offered = SessionWaitArgs {
            states: vec![CallState::Offered],
            ..Default::default()
        };
        assert!(matches(&offered, &offer("call-9")));
        assert!(matches(&offered, &call_state("call-9", CallState::Offered)));
        assert!(!matches(
            &offered,
            &call_state("call-9", CallState::Ringing)
        ));
        let pending = CallEvent::Pending {
            offer: Some(CallPendingOffer {
                call_id: "call-9".into(),
                revision: 1,
                kind: CallKind::Direct,
                call_type: CallType::Voice,
                caller_id: "wxid_alice".into(),
                phase: CallPendingPhase::WaitingForReady,
            }),
        };
        assert!(
            !matches(&offered, &pending),
            "a pending offer cannot be answered yet"
        );

        let this_call = SessionWaitArgs {
            call_id: Some("call-9".into()),
            ..offered.clone()
        };
        assert!(matches(&this_call, &offer("call-9")));
        assert!(!matches(&this_call, &offer("call-8")));
        let connected = SessionWaitArgs {
            states: vec![CallState::Connected],
            ..Default::default()
        };
        assert!(!matches(&connected, &offer("call-9")));
    }

    #[test]
    fn control_flags_match_direct_calls_and_conference_members() {
        let camera_on = SessionWaitArgs {
            control_kind: Some(ControlKind::Camera),
            control_value: Some(true),
            ..Default::default()
        };
        assert!(matches(
            &camera_on,
            &control(CallControl::Camera { enabled: true })
        ));
        assert!(!matches(
            &camera_on,
            &control(CallControl::Camera { enabled: false })
        ));
        assert!(!matches(
            &camera_on,
            &control(CallControl::Microphone { muted: true })
        ));
        assert!(matches(&camera_on, &member(Some(true), Some(true))));
        assert!(!matches(&camera_on, &member(Some(false), Some(true))));
        assert!(
            !matches(&camera_on, &member(None, Some(true))),
            "camera not reported"
        );

        // A participant.updated event says what a member's camera is, not that it
        // changed, so a kind without a value matches only call.control (see --help).
        let camera_kind = SessionWaitArgs {
            control_kind: Some(ControlKind::Camera),
            ..Default::default()
        };
        assert!(matches(
            &camera_kind,
            &control(CallControl::Camera { enabled: false })
        ));
        assert!(!matches(&camera_kind, &member(Some(true), None)));
        let value_only = SessionWaitArgs {
            control_value: Some(true),
            ..Default::default()
        };
        assert!(matches(
            &value_only,
            &control(CallControl::Microphone { muted: true })
        ));
        assert!(!matches(&value_only, &member(Some(true), Some(false))));

        // For the microphone the value is "muted", the opposite of microphoneEnabled.
        let mic_muted = SessionWaitArgs {
            control_kind: Some(ControlKind::Microphone),
            control_value: Some(true),
            ..Default::default()
        };
        assert!(matches(&mic_muted, &member(None, Some(false))));
        assert!(!matches(&mic_muted, &member(None, Some(true))));

        for (participant, expected) in [("p-bob", true), ("wxid_bob", true), ("wxid_carol", false)]
        {
            let args = SessionWaitArgs {
                participant: Some(participant.into()),
                ..camera_on.clone()
            };
            assert_eq!(
                matches(&args, &member(Some(true), None)),
                expected,
                "{participant}"
            );
        }
    }

    #[test]
    fn session_events_match_only_type_and_call_id_filters() {
        let bus = SharedEventBus::new(None, None).unwrap();
        bus.emit(json!({ "type": "media.attached", "callId": "call-1" }));
        let attached = bus.events_after(0, 1).remove(0);
        let by_type = SessionWaitArgs {
            events: vec!["media.attached".into()],
            call_id: Some("call-1".into()),
            ..Default::default()
        };
        assert!(by_type.matches_event(&attached));
        let by_state = SessionWaitArgs {
            states: vec![CallState::Connected],
            ..by_type
        };
        assert!(!by_state.matches_event(&attached));
    }

    #[tokio::test]
    async fn wait_for_state_offered_returns_the_incoming_offer() {
        let bus = SharedEventBus::new(None, None).unwrap();
        bus.emit_call_event(&offer("call-1"));
        let request = json!({ "timeout": 5, "states": ["offered"] });
        let buffered = run_wait_request(&bus, &request).await.unwrap();
        assert_eq!(buffered["event"]["offer"]["callId"], "call-1");

        // A later offer, whether it lands before or after the wait subscribes.
        let request = json!({ "timeout": 5, "states": ["offered"], "after": 1 });
        let waiter = {
            let bus = bus.clone();
            tokio::spawn(async move { run_wait_request(&bus, &request).await })
        };
        bus.emit_call_event(&call_state("call-1", CallState::Ended));
        bus.emit_call_event(&offer("call-2"));
        let live = waiter.await.unwrap().unwrap();
        assert_eq!(live["event"]["type"], "call.offered");
        assert_eq!(live["event"]["offer"]["callId"], "call-2");
    }

    #[test]
    fn wait_flags_parse_every_listed_value() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: SessionWaitArgs,
        }
        let parse = |flag: &str, names: &[&str]| {
            let mut argv = vec!["wait"];
            for name in names {
                argv.extend([flag, *name]);
            }
            let args = Wrapper::try_parse_from(argv).unwrap_or_else(|err| panic!("{flag}: {err}"));
            serde_json::to_value(args.args).unwrap()
        };
        assert_eq!(parse("--state", CALL_STATES)["states"], json!(CALL_STATES));
        assert_eq!(
            parse("--peer-status", STATUS_KINDS)["peerStatuses"],
            json!(STATUS_KINDS)
        );
        for (flag, names, field) in [
            ("--membership", MEMBERSHIPS, "membership"),
            ("--participant-status", STATUS_KINDS, "participantStatus"),
            ("--control-kind", CONTROL_KINDS, "controlKind"),
        ] {
            for name in names {
                assert_eq!(parse(flag, &[name])[field], *name, "{flag}");
            }
        }
        assert!(Wrapper::try_parse_from(["wait", "--state", "answered"]).is_err());
    }
}
