use super::*;

impl CallService {
    /// Start an application send generation for an audio (`1`) or video (`65537`) track.
    /// This does not reset transport counters.
    pub async fn start_media_track(&self, id: &str, track: u32, generation: u32) -> Result<()> {
        let mut state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        if track == AUDIO_SEND_TRACK_ID {
            let current = call.send_generation;
            let media = state.media.get_mut(id).expect("current media");
            if let Some(sync) = media.sync.as_mut() {
                sync.audio
                    .start(generation, current)
                    .map_err(|_| error(CallErrorCode::Stale))?;
            }
            return media
                .output
                .start(generation, current)
                .map_err(|_| error(CallErrorCode::Stale));
        }
        if track == VIDEO_SEND_TRACK_ID {
            if call.video_send_format.is_none() {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            let current = call.video_send_generation;
            if generation == 0 || generation > current {
                return Err(error(CallErrorCode::Stale));
            }
            if generation < current {
                // Superseded track.start raced with a control-socket camera toggle; absorb
                // without activating the stale generation or tearing down the active call.
                return Ok(());
            }
            state
                .media
                .get_mut(id)
                .expect("current media")
                .video_started_generation = Some(generation);
            return Ok(());
        }
        Err(error(CallErrorCode::InvalidRequest))
    }

    /// Backwards-compatible helper for starting the audio send track.
    pub async fn start_media_audio(&self, id: &str, track: u32, generation: u32) -> Result<()> {
        if track != AUDIO_SEND_TRACK_ID {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        self.start_media_track(id, track, generation).await
    }

    /// Inspect the active call's negotiated video send track, if any.
    pub async fn video_send_track(&self, id: &str) -> Result<Option<(u32, CallVideoFormat, bool)>> {
        let state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        Ok(call
            .video_send_format
            .map(|format| (call.video_send_generation, format, call.camera_enabled)))
    }

    /// Accept a whole variable-size PCM chunk or return backpressure without
    /// accepting any samples. Framing and scheduling belong to this runtime.
    pub async fn submit_pcm(
        &self,
        id: &str,
        track: u32,
        generation: u32,
        bytes: &[u8],
    ) -> Result<usize> {
        self.submit_pcm_at(id, track, generation, 0, bytes).await
    }

    /// Accept a whole variable-size PCM chunk tagged with its sender-clock
    /// `timestamp_micros` (used when `mediaSync: "shared_clock"` is enabled).
    pub async fn submit_pcm_at(
        &self,
        id: &str,
        track: u32,
        generation: u32,
        timestamp_micros: u64,
        bytes: &[u8],
    ) -> Result<usize> {
        let mut state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        let current = call.send_generation;
        let ending = call.state == CallState::Ending;
        if track != AUDIO_SEND_TRACK_ID || bytes.len() > frame::MAX_AUDIO_PAYLOAD_BYTES {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        if ending {
            // Nothing drains the queue now, so holding late PCM would fill it
            // and detach an owner that is still waiting for termination.
            if generation == 0 || generation > current {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            return Ok(0);
        }
        let media = state.media.get_mut(id).expect("current media");
        if let Some(sync) = media.sync.as_mut() {
            let now = Instant::now();
            sync.audio
                .push(
                    generation,
                    current,
                    timestamp_micros,
                    bytes,
                    now,
                    &mut sync.clock,
                )
                .map_err(|full| {
                    if full {
                        error(CallErrorCode::Capacity)
                    } else {
                        error(CallErrorCode::InvalidRequest)
                    }
                })?;
            sync.video_notify.notify_one();
            return Ok(sync.audio.pending_bytes());
        }
        let output = &mut media.output;
        output
            .push(generation, current, bytes)
            .map_err(|error_value| match error_value {
                wechat_calls::audio::MediaError::QueueFull => error(CallErrorCode::Capacity),
                _ => error(CallErrorCode::InvalidRequest),
            })?;
        Ok(output.pending_bytes())
    }

    /// Admit and forward one client-sent video frame on the outgoing video track.
    #[allow(clippy::too_many_arguments)]
    pub async fn submit_video(
        &self,
        id: &str,
        track: u32,
        generation: u32,
        kind: frame::MediaPayloadKind,
        flags: u16,
        timestamp_micros: u64,
        payload: &[u8],
    ) -> Result<()> {
        self.maintenance().await;
        let immediate = {
            let mut state = self.lock()?;
            let call = self.media_transport(&state, id)?;
            if track != VIDEO_SEND_TRACK_ID {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            let Some(format) = call.video_send_format else {
                return Err(error(CallErrorCode::InvalidRequest));
            };
            if kind != frame::MediaPayloadKind::from_video_codec(format.codec) {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            if payload.is_empty() || payload.len() > frame::MAX_VIDEO_PAYLOAD_BYTES {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            if generation == 0 || generation > call.video_send_generation {
                return Err(error(CallErrorCode::Stale));
            }
            if generation < call.video_send_generation {
                // Frame from a superseded camera generation still in flight on the media socket.
                return Ok(());
            }
            let ending = call.state == CallState::Ending;
            let camera_enabled = call.camera_enabled;
            let call_id = call.identity.call_id().to_owned();
            let identity = call.identity.clone();
            let lease = call.video_lease.clone();
            let media = state.media.get_mut(id).expect("current media");
            if media.video_started_generation != Some(generation) {
                return Err(error(CallErrorCode::Stale));
            }
            if ending || !camera_enabled {
                return Ok(());
            }
            let request = BackendVideoRequest {
                identity,
                codec: format.codec,
                generation,
                flags,
                timestamp_micros,
                payload: payload.to_vec(),
                lease,
            };
            if let Some(sync) = media.sync.as_mut() {
                let passthrough = format.mode == CallVideoMode::Passthrough
                    && video_rotation_degrees(flags) == 90;
                let lead = if passthrough {
                    Duration::ZERO
                } else {
                    VIDEO_TRANSCODE_LEAD
                };
                let epoch =
                    sync.clock
                        .observe(SyncStream::Video, timestamp_micros, Instant::now(), lead);
                let mut dropped_interframe = false;
                while sync.video.front().is_some_and(|item| item.epoch != epoch) {
                    if let Some(dropped) = sync.video.pop_front() {
                        if dropped.request.codec != CallVideoCodec::Jpeg {
                            dropped_interframe = true;
                        }
                    }
                }
                let is_keyframe =
                    format.codec == CallVideoCodec::Jpeg || (flags & frame::FLAG_KEYFRAME) != 0;
                if dropped_interframe && !is_keyframe {
                    if !sync.video_drop_until_keyframe {
                        sync.video_drop_until_keyframe = true;
                        let _ = media.frames.control(CallEvent::VideoKeyframeRequested {
                            call_id,
                            track_id: VIDEO_SEND_TRACK_ID,
                            generation,
                        });
                    }
                    return Ok(());
                }
                if sync.video_drop_until_keyframe {
                    if is_keyframe {
                        sync.video_drop_until_keyframe = false;
                    } else {
                        // Keep dropping the truncated GOP's remaining P-frames
                        // across clock epoch changes and even after slots free.
                        return Ok(());
                    }
                }
                if sync.video.len() >= MAX_SYNCED_VIDEO_FRAMES {
                    if format.codec == CallVideoCodec::Jpeg {
                        sync.video.pop_front();
                    } else if let Some(next_kf) = sync
                        .video
                        .iter()
                        .skip(1)
                        .position(|item| (item.request.flags & frame::FLAG_KEYFRAME) != 0)
                        .map(|idx| idx + 1)
                    {
                        // Evict the entire oldest GOP so remaining P-frames keep intact references.
                        sync.video.drain(..next_kf);
                    } else if is_keyframe {
                        // Incoming keyframe replaces the saturated single-GOP backlog cleanly.
                        sync.video.clear();
                    } else {
                        // Drop the incoming tail P-frame and the rest of this GOP until a
                        // fresh keyframe arrives so no frame references a dropped frame.
                        if !sync.video_drop_until_keyframe {
                            sync.video_drop_until_keyframe = true;
                            let _ = media.frames.control(CallEvent::VideoKeyframeRequested {
                                call_id,
                                track_id: VIDEO_SEND_TRACK_ID,
                                generation,
                            });
                        }
                        return Ok(());
                    }
                }
                sync.video.push_back(QueuedSyncedVideo {
                    request,
                    lead,
                    epoch,
                });
                sync.video_notify.notify_one();
                None
            } else {
                Some(request)
            }
        };
        let Some(request) = immediate else {
            return Ok(());
        };
        self.dispatch_video_request(id, request).await
    }

    async fn dispatch_video_request(&self, id: &str, request: BackendVideoRequest) -> Result<()> {
        let generation = request.generation;
        let identity = request.identity.clone();
        let result = self.backend.send_video(request).await;
        if result.is_err() {
            let state = self.lock()?;
            if let Ok(call) = self.media_transport(&state, id) {
                if call.identity == identity
                    && (call.state == CallState::Ending
                        || !call.camera_enabled
                        || (matches!(result, Err(CallServiceError(CallErrorCode::Stale)))
                            && call.video_send_generation > generation))
                {
                    return Ok(());
                }
            }
        }
        // Video backpressure drops the frame rather than tearing down the call.
        if matches!(result, Err(CallServiceError(CallErrorCode::Capacity))) {
            return Ok(());
        }
        result
    }

    /// Ask the backend to send an `IRequest` keyframe trigger for an active receive video track.
    pub async fn request_video_keyframe(&self, id: &str, track_id: u32) -> Result<()> {
        self.maintenance().await;
        let identity = {
            let state = self.lock()?;
            let call = self.media_transport(&state, id)?;
            let Some(track) = call.receive_tracks.get(&track_id) else {
                if track_id < VIDEO_RECEIVE_TRACK_BASE {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                // In-flight keyframe request for a receive video track that was just removed
                // (peer toggled camera off or left); ignore instead of tearing down the call.
                return Ok(());
            };
            if !track.is_video() {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            if call.state != CallState::Connected {
                return Ok(());
            }
            call.identity.clone()
        };
        let _ = self
            .backend
            .request_video_keyframe(identity, track_id)
            .await;
        Ok(())
    }

    fn next_output(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let mut state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        let generation = call.send_generation;
        if call.state != CallState::Connected {
            return Ok(None);
        }
        let media = state.media.get_mut(id).expect("current media");
        if let Some(sync) = media.sync.as_mut() {
            let Some(frame) = sync.audio.pop_due(generation, Instant::now(), &sync.clock) else {
                return Ok(None);
            };
            return frame::encode_pcm(
                MediaHeader {
                    track_id: AUDIO_SEND_TRACK_ID,
                    generation,
                    sequence: frame.sequence,
                    timestamp_micros: frame.sample_timestamp * 1_000_000
                        / u64::from(Self::format().sample_rate),
                },
                Self::media_format(),
                &frame.samples,
            )
            .map(Some)
            .map_err(|_| error(CallErrorCode::InvalidRequest));
        }
        let frame = media
            .output
            .pop(generation)
            .map_err(|_| error(CallErrorCode::Capacity))?;
        frame
            .map(|frame| {
                frame::encode_pcm(
                    MediaHeader {
                        track_id: AUDIO_SEND_TRACK_ID,
                        generation,
                        sequence: frame.sequence,
                        timestamp_micros: frame.timestamp * 1_000_000
                            / u64::from(Self::format().sample_rate),
                    },
                    Self::media_format(),
                    &frame.samples,
                )
                .map_err(|_| error(CallErrorCode::InvalidRequest))
            })
            .transpose()
    }

    fn next_synced_video(&self, id: &str) -> Result<SyncedVideoStep> {
        let mut state = self.lock()?;
        let call = self.media_transport(&state, id)?;
        let call_id = call.identity.call_id().to_owned();
        let current_gen = call.video_send_generation;
        let active = call.state == CallState::Connected && call.camera_enabled;
        let media = state.media.get_mut(id).expect("current media");
        let Some(sync) = media.sync.as_mut() else {
            return Ok(SyncedVideoStep::Exit);
        };
        if !active {
            sync.video.clear();
            sync.video_drop_until_keyframe = false;
            return Ok(SyncedVideoStep::WaitEmpty);
        }
        let now = Instant::now();
        let current_epoch = sync.clock.epoch();
        while let Some(front) = sync.video.front() {
            if front.request.generation != current_gen || !front.request.is_current() {
                sync.video.pop_front();
                continue;
            }
            if front.epoch != current_epoch {
                if let Some(dropped) = sync.video.pop_front() {
                    if dropped.request.codec != CallVideoCodec::Jpeg
                        && !sync.video_drop_until_keyframe
                    {
                        sync.video_drop_until_keyframe = true;
                        let _ = media.frames.control(CallEvent::VideoKeyframeRequested {
                            call_id: call_id.clone(),
                            track_id: VIDEO_SEND_TRACK_ID,
                            generation: current_gen,
                        });
                    }
                }
                continue;
            }
            let due = sync
                .clock
                .release_time(front.request.timestamp_micros, front.lead)
                .unwrap_or(now);
            if due <= now {
                let item = sync.video.pop_front().expect("checked front");
                return Ok(SyncedVideoStep::Send(item.request));
            }
            return Ok(SyncedVideoStep::WaitUntil(due));
        }
        Ok(SyncedVideoStep::WaitEmpty)
    }

    pub(super) fn start_output(&self, id: String) {
        let Some(service) = self.self_weak.get().cloned() else {
            return;
        };
        tokio::spawn(async move {
            let step_ms = u64::from(CallService::format().frame_ms).max(1);
            let frame_step = Duration::from_millis(step_ms);
            let mut next_tick = tokio::time::Instant::now() + frame_step;
            loop {
                tokio::time::sleep_until(next_tick).await;
                let now = tokio::time::Instant::now();
                // Keep a fixed cadence grid so sub-millisecond timer wake overshoots
                // do not accumulate into multi-second audio latency drift. Skip past
                // missed slots on long stalls instead of bursting.
                next_tick += frame_step;
                if next_tick < now {
                    let behind_ms = (now - next_tick).as_millis() as u64;
                    let skip = (behind_ms / step_ms).saturating_add(1);
                    next_tick += frame_step.saturating_mul(u32::try_from(skip).unwrap_or(u32::MAX));
                }
                let Some(service) = service.upgrade() else {
                    return;
                };
                let result = match service.next_output(&id) {
                    Ok(Some(frame)) => service.media_frame(&id, &frame).await,
                    Ok(None) => continue,
                    Err(_) => return,
                };
                if result.is_err() {
                    service.detach_media(&id).await;
                    return;
                }
            }
        });
    }

    pub(super) fn start_video_output(&self, id: String, notify: Arc<tokio::sync::Notify>) {
        let Some(service) = self.self_weak.get().cloned() else {
            return;
        };
        tokio::spawn(async move {
            loop {
                let Some(service) = service.upgrade() else {
                    return;
                };
                // Register interest before checking queue state so a Drop/push/clear
                // between releasing the mutex and awaiting can never lose a wakeup.
                let notified = notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let step = match service.next_synced_video(&id) {
                    Ok(step) => step,
                    Err(_) => return,
                };
                match step {
                    SyncedVideoStep::Exit => return,
                    SyncedVideoStep::Send(request) => {
                        if service.dispatch_video_request(&id, request).await.is_err() {
                            service.detach_media(&id).await;
                            return;
                        }
                    }
                    SyncedVideoStep::WaitEmpty => {
                        notified.await;
                    }
                    SyncedVideoStep::WaitUntil(due) => {
                        tokio::select! {
                            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(due)) => {}
                            _ = notified => {}
                        }
                    }
                }
            }
        });
    }
}

enum SyncedVideoStep {
    Send(BackendVideoRequest),
    WaitUntil(Instant),
    WaitEmpty,
    Exit,
}
