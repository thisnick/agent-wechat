//! The filter of `wx calls session wait`: which session events and media
//! reports end a wait.
use super::*;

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
    /// Only consider events with sequence number strictly greater than this value.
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
    /// Match call.state events reaching one of these states (repeatable).
    #[arg(long = "state", value_parser = ["offered", "dialing", "ringing", "connecting", "connected", "ending", "ended", "uncertain"])]
    pub(crate) states: Vec<String>,
    /// Match call.peer_status events reaching one of these kinds (repeatable).
    #[arg(long = "peer-status", value_parser = ["undefined", "joined", "invited", "acknowledged", "left", "cancelled", "busy", "rejected", "no_response", "unknown"])]
    pub(crate) peer_statuses: Vec<String>,
    /// Match call.control events with this control kind (microphone or camera).
    #[arg(long, value_parser = ["microphone", "camera"])]
    pub(crate) control_kind: Option<String>,
    /// Match call.control events with this muted/enabled boolean value.
    #[arg(long)]
    pub(crate) control_value: Option<bool>,
    /// Match participant.updated, call.control, or call.peer_status for this participant or contact ID.
    #[arg(long)]
    pub(crate) participant: Option<String>,
    /// Match participant.updated events with this membership (invited, joined, left, unknown).
    #[arg(long, value_parser = ["invited", "joined", "left", "unknown"])]
    pub(crate) membership: Option<String>,
    /// Match participant.updated events with this status kind.
    #[arg(long, value_parser = ["undefined", "joined", "invited", "acknowledged", "left", "cancelled", "busy", "rejected", "no_response", "unknown"])]
    pub(crate) participant_status: Option<String>,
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
        !self.events.is_empty()
            || !self.states.is_empty()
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
        if !self.states.is_empty() {
            if kind != "call.state" {
                return false;
            }
            let Some(state) = event.pointer("/call/state").and_then(Value::as_str) else {
                return false;
            };
            if !self.states.iter().any(|s| s == state) {
                return false;
            }
        }
        if !self.peer_statuses.is_empty() {
            if kind != "call.peer_status" {
                return false;
            }
            let Some(status_kind) = event.pointer("/status/kind").and_then(Value::as_str) else {
                return false;
            };
            if !self.peer_statuses.iter().any(|s| s == status_kind) {
                return false;
            }
        }
        if self.control_kind.is_some() || self.control_value.is_some() {
            if kind != "call.control" {
                return false;
            }
            let ev_ctrl_kind = event.pointer("/control/kind").and_then(Value::as_str);
            if let Some(want) = self.control_kind.as_deref() {
                if ev_ctrl_kind != Some(want) {
                    return false;
                }
            }
            if let Some(want_val) = self.control_value {
                let actual = match ev_ctrl_kind {
                    Some("microphone") => event.pointer("/control/muted").and_then(Value::as_bool),
                    Some("camera") => event.pointer("/control/enabled").and_then(Value::as_bool),
                    _ => None,
                };
                if actual != Some(want_val) {
                    return false;
                }
            }
        }
        if self.membership.is_some()
            || self.participant_status.is_some()
            || self.mic.is_some()
            || self.camera.is_some()
        {
            if kind != "participant.updated" {
                return false;
            }
            if let Some(want) = self.membership.as_deref() {
                if event
                    .pointer("/participant/membership")
                    .and_then(Value::as_str)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.participant_status.as_deref() {
                if event
                    .pointer("/participant/status/kind")
                    .and_then(Value::as_str)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.mic {
                if event
                    .pointer("/participant/microphoneEnabled")
                    .and_then(Value::as_bool)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.camera {
                if event
                    .pointer("/participant/cameraEnabled")
                    .and_then(Value::as_bool)
                    != Some(want)
                {
                    return false;
                }
            }
        }
        if let Some(want_participant) = self.participant.as_deref() {
            let matched = match kind {
                "participant.updated" => {
                    event
                        .pointer("/participant/participantId")
                        .and_then(Value::as_str)
                        == Some(want_participant)
                        || event
                            .pointer("/participant/contactId")
                            .and_then(Value::as_str)
                            == Some(want_participant)
                }
                "call.control" | "call.peer_status" => {
                    event.get("participantId").and_then(Value::as_str) == Some(want_participant)
                }
                _ => false,
            };
            if !matched {
                return false;
            }
        }
        if let Some(want_group) = self.group.as_deref() {
            if kind != "conference.invitations" {
                return false;
            }
            let Some(list) = event.get("invitations").and_then(Value::as_array) else {
                return false;
            };
            if !list
                .iter()
                .any(|inv| inv.get("groupId").and_then(Value::as_str) == Some(want_group))
            {
                return false;
            }
        }
        true
    }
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

    #[test]
    fn wait_matcher_filters_events_and_media_predicates() {
        let peer_ev = json!({
            "seq": 5,
            "type": "call.peer_status",
            "callId": "call-1",
            "participantId": "wxid_bob",
            "status": { "code": 3, "kind": "acknowledged" }
        });
        let args = SessionWaitArgs {
            peer_statuses: vec!["acknowledged".into()],
            participant: Some("wxid_bob".into()),
            ..Default::default()
        };
        assert!(args.matches_event(&peer_ev));
        let wrong = SessionWaitArgs {
            peer_statuses: vec!["joined".into()],
            ..Default::default()
        };
        assert!(!wrong.matches_event(&peer_ev));

        let ctrl_ev = json!({
            "seq": 6,
            "type": "call.control",
            "callId": "call-1",
            "participantId": "wxid_bob",
            "control": { "kind": "microphone", "muted": true }
        });
        let mic_wait = SessionWaitArgs {
            control_kind: Some("microphone".into()),
            control_value: Some(true),
            ..Default::default()
        };
        assert!(mic_wait.matches_event(&ctrl_ev));
        let unmute_wait = SessionWaitArgs {
            control_kind: Some("microphone".into()),
            control_value: Some(false),
            ..Default::default()
        };
        assert!(!unmute_wait.matches_event(&ctrl_ev));

        let part_ev = json!({
            "seq": 7,
            "type": "participant.updated",
            "callId": "conf-1",
            "revision": 2,
            "participant": {
                "participantId": "p-bob",
                "contactId": "wxid_bob",
                "membership": "joined",
                "microphoneEnabled": false,
                "cameraEnabled": true,
                "status": { "code": 1, "kind": "joined" }
            }
        });
        let part_wait = SessionWaitArgs {
            participant: Some("wxid_bob".into()),
            membership: Some("joined".into()),
            mic: Some(false),
            camera: Some(true),
            ..Default::default()
        };
        assert!(part_wait.matches_event(&part_ev));
    }
}
