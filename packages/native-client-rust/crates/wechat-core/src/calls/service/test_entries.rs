//! Shorter forms of the service's entry points, one inspector
//! (`video_send_track`) and one clock stand-in (`expire_incoming`), for this
//! crate's tests only. Clients reach each
//! operation through its one full form: `connect_with_protocol`,
//! `offer_with_type`, `attach_media_with_options`, `start_media_track` and
//! `submit_pcm_at`.
use super::*;

impl CallService {
    /// [`Self::connect_with_protocol`] at the current call protocol version.
    pub(crate) async fn connect(
        self: &Arc<Self>,
        account: &str,
        principal: &str,
        can_control: bool,
    ) -> Result<ControlConnection> {
        self.connect_with_protocol(account, principal, can_control, CALL_PROTOCOL_VERSION)
            .await
    }
    /// [`Self::offer_with_type`] for a voice call. Incoming offers never
    /// auto-answer.
    pub(crate) async fn offer(
        self: &Arc<Self>,
        authority: AccountAuthority,
        call_id: String,
        caller: String,
        ttl: std::time::Duration,
    ) -> Result<CallIdentity> {
        self.offer_with_type(authority, call_id, caller, CallType::Voice, ttl)
            .await
    }
    /// [`Self::attach_media_with_options`] at the current call protocol version,
    /// without A/V sync.
    pub(crate) async fn attach_media(
        &self,
        account: &str,
        principal: &str,
        call_id: &str,
        client: &str,
        owner_token: &str,
    ) -> Result<MediaConnection> {
        self.attach_media_with_options(
            account,
            principal,
            call_id,
            client,
            owner_token,
            CALL_PROTOCOL_VERSION,
            None,
        )
        .await
    }
    /// [`Self::start_media_track`] for the audio send track only.
    pub(crate) async fn start_media_audio(
        &self,
        id: &str,
        track: u32,
        generation: u32,
    ) -> Result<()> {
        if track != AUDIO_SEND_TRACK_ID {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        self.start_media_track(id, track, generation).await
    }
    /// Inspect the active call's negotiated video send track, if any.
    pub(crate) async fn video_send_track(
        &self,
        id: &str,
    ) -> Result<Option<(u32, CallVideoFormat, bool)>> {
        let state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        Ok(call
            .video_send_format
            .map(|format| (call.video_send_generation, format, call.camera_enabled)))
    }
    /// [`Self::submit_pcm_at`] without a sender-clock timestamp: accept a whole
    /// variable-size PCM chunk or return backpressure without accepting any
    /// samples.
    pub(crate) async fn submit_pcm(
        &self,
        id: &str,
        track: u32,
        generation: u32,
        bytes: &[u8],
    ) -> Result<usize> {
        self.submit_pcm_at(id, track, generation, 0, bytes).await
    }
    /// Let an incoming offer's ring limit pass now, as if its time had run out,
    /// so tests drive the limit instead of waiting on a short real one. `false`
    /// when the offer has already ended.
    #[must_use]
    pub(crate) fn expire_incoming(&self, call_id: &str) -> bool {
        let mut s = self.lock().unwrap();
        let entry = s.incoming.entries.get_mut(call_id);
        entry.map(|entry| entry.expires = Instant::now()).is_some()
    }
}
