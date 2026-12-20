//! The account actor's media steps: connected media messages and ticks, and
//! the camera and audio tasks it waits for.
use super::*;

impl AccountActor {
    pub(in crate::calls) fn on_media_message(&mut self, media_msg: Result<Message>) {
        match media_msg {
            Ok(Message::Binary(bytes)) => self.receive_media_binary(&bytes),
            Ok(Message::Text(text)) => self.receive_media_text(&text),
            Ok(_) => {}
            Err(error) => {
                debug_call(
                    "desktop-media",
                    format_args!("media socket closed: {error:#}"),
                );
                self.audio_tasks.cancel_switch("closed");
                self.camera.stop(self.active_media.as_mut());
                if let Some(old) = self.active_media.take() {
                    old.close(&mut self.audio_tasks);
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "media_closed".into(),
                    message: Some(error.to_string()),
                });
            }
        }
    }

    fn receive_media_binary(&mut self, bytes: &[u8]) {
        if let Some(state) = self.active_media.as_mut() {
            match WireMediaFrame::decode(bytes) {
                Ok(wire) => match wire.kind {
                    MediaPayloadKind::PcmS16le => {
                        let elapsed = state.media.attached_elapsed();
                        let track_levels = &mut state.track_levels;
                        let _ = state.media.receive.wire_frame(
                            &wire,
                            elapsed,
                            |track_id, _, samples| {
                                track_levels
                                    .entry(track_id)
                                    .or_default()
                                    .observe_i16(samples);
                            },
                        );
                    }
                    MediaPayloadKind::Jpeg
                    | MediaPayloadKind::H265AnnexB
                    | MediaPayloadKind::H264AnnexB => {
                        if state.media.receive_video.binary_frame(&wire) {
                            state.flush_video_frames(&self.channel, self.video_channel.as_ref());
                        }
                    }
                },
                Err(error) => {
                    debug_call(
                        "desktop-media",
                        format_args!("dropped malformed media frame: {error:#}"),
                    );
                }
            }
        }
    }

    fn receive_media_text(&mut self, text: &str) {
        if let Ok(Some(event)) = wechat_call_client::transport::parse_call_event_str(text) {
            match event {
                CallEvent::VideoKeyframeRequested { .. } => {
                    if self.camera.keyframe.is_none() && self.camera.starting.is_none() {
                        if let Some(state) = self
                            .active_media
                            .as_mut()
                            .filter(|s| !s.local_media_stopped && s.camera_enabled)
                        {
                            if state
                                .local_video
                                .as_mut()
                                .is_some_and(LocalCameraCapture::has_exited)
                            {
                                if let Some(mut capture) = state.local_video.take() {
                                    let target_call_id = state.call_id.clone();
                                    let target_video_gen = state.video_gen;
                                    let handle = tokio::task::spawn_blocking(move || {
                                        let result = capture.request_keyframe();
                                        (capture, result)
                                    });
                                    self.camera.keyframe = Some(PendingKeyframeTask {
                                        call_id: target_call_id,
                                        video_gen: target_video_gen,
                                        handle,
                                    });
                                }
                            }
                        }
                    }
                }
                CallEvent::Error { code } => {
                    let code = serde_json::to_value(code)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "media_error".into());
                    let _ = self.channel.send(DesktopCallPacket::MediaError {
                        code,
                        message: None,
                    });
                }
                _ => {}
            }
        }
    }

    pub(in crate::calls) async fn on_audio_tick(&mut self) {
        if let Some(state) = self.active_media.as_mut() {
            let media_write_failed = send_media_frames(
                state,
                &self.channel,
                &self.video_channel,
                &self.early_camera,
                &mut self.audio_tasks,
            )
            .await;
            if let Some(message) = media_write_failed {
                self.audio_tasks.cancel_switch("closed");
                self.camera.retire_early(self.early_camera.take());
                self.camera.stop(self.active_media.as_mut());
                if let Some(old) = self.active_media.take() {
                    old.close(&mut self.audio_tasks);
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "media_closed".into(),
                    message: Some(message),
                });
            }
        } else if let Some(early) = self.early_camera.as_mut() {
            early.flush_self_view(
                self.video_visibility.is_visible(),
                &self.channel,
                self.video_channel.as_ref(),
            );
        }
    }

    pub(in crate::calls) fn on_audio_switch_done(
        &mut self,
        result: Result<Result<LocalAudio>, tokio::task::JoinError>,
    ) {
        let Some(task) = self.audio_tasks.switching.take() else {
            return;
        };
        let outcome = match result
            .context("audio switch task failed")
            .and_then(|res| res)
        {
            Ok(mut audio) => {
                if let Some(state) = self
                    .active_media
                    .as_mut()
                    .filter(|s| !s.local_media_stopped)
                {
                    audio.discard_capture();
                    let prev = state.local_audio.replace(audio);
                    self.audio_tasks.retire_audio(prev);
                } else {
                    self.audio_tasks.retire_audio(Some(audio));
                }
                Ok(())
            }
            Err(error) => {
                if let Some(state) = self.active_media.as_mut() {
                    // Clear stored audio selection on failure so retrying the same device works.
                    let old = state.local_audio.as_ref().map(|a| &a.options);
                    state.devices.input_device_id = old.and_then(|o| o.input_device.clone());
                    state.devices.output_device_id = old.and_then(|o| o.output_device.clone());
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "microphone_unavailable".into(),
                    message: Some(error.to_string()),
                });
                Err("microphone_unavailable".into())
            }
        };
        let _ = task.reply.send(outcome);
    }

    pub(in crate::calls) fn on_camera_started(
        &mut self,
        result: Result<Result<LocalCameraCapture>, tokio::task::JoinError>,
    ) {
        let Some(task) = self.camera.starting.take() else {
            return;
        };
        let outcome = match result
            .context("camera startup task failed")
            .and_then(|res| res)
        {
            Ok(capture) => {
                if let Some(state) = self.active_media.as_mut().filter(|s| {
                    s.call_id == task.call_id
                        && s.video_gen == task.video_gen
                        && !s.local_media_stopped
                        && s.camera_enabled
                        && s.video_track_is_active()
                }) {
                    state.local_video = Some(capture);
                    state.active_camera_id = task.camera_device_id;
                    state.active_video_format = Some(task.format);
                    Ok(())
                } else {
                    self.camera.retire_capture(Some(capture));
                    Err("superseded".into())
                }
            }
            Err(error) => {
                if let Some(state) = self
                    .active_media
                    .as_mut()
                    .filter(|s| s.call_id == task.call_id && s.video_gen == task.video_gen)
                {
                    state.active_camera_id = None;
                    state.active_video_format = None;
                    state.pending_local_jpeg = None;
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "camera_unavailable".into(),
                    message: Some(error.to_string()),
                });
                Err("camera_unavailable".into())
            }
        };
        for reply in task.replies {
            let _ = reply.send(outcome.clone());
        }
    }

    pub(in crate::calls) fn on_keyframe_done(
        &mut self,
        keyframe_res: Result<(LocalCameraCapture, Result<()>), tokio::task::JoinError>,
    ) {
        if let Some(task) = self.camera.keyframe.take() {
            if let Ok((capture, result)) = keyframe_res {
                let still_valid = self.active_media.as_ref().is_some_and(|state| {
                    state.call_id == task.call_id
                        && state.video_gen == task.video_gen
                        && !state.local_media_stopped
                        && state.camera_enabled
                        && state.video_track_is_active()
                        && state.local_video.is_none()
                });
                if still_valid {
                    if let Err(error) = result {
                        debug_call(
                            "desktop-media",
                            format_args!("camera keyframe recovery failed: {error:#}"),
                        );
                    }
                    if let Some(state) = self.active_media.as_mut() {
                        state.local_video = Some(capture);
                    }
                } else {
                    self.camera.retire_capture(Some(capture));
                }
            }
        }
    }

    pub(in crate::calls) fn on_level_tick(&mut self) {
        if let Some(state) = self.active_media.as_mut() {
            state.mic_level.advance();
            state.speaker_level.advance();
            let mut track_levels = BTreeMap::new();
            for (&track_id, level) in &mut state.track_levels {
                level.advance();
                track_levels.insert(track_id, level.normalized());
            }
            let mic_level = state.mic_level.normalized();
            let speaker_level = state.speaker_level.normalized();
            let quantized =
                QuantizedLevels::from_normalized(mic_level, speaker_level, &track_levels);
            if state.last_sent_levels.as_ref() != Some(&quantized) {
                state.last_sent_levels = Some(quantized);
                let _ = self.channel.send(DesktopCallPacket::Levels {
                    mic_level,
                    speaker_level,
                    track_levels,
                });
            }
        }
    }
}

/// Send one microphone frame, play due audio and pump camera frames and the
/// self-view; the error text when a media write failed.
async fn send_media_frames(
    state: &mut ActiveMediaState,
    channel: &Channel<DesktopCallPacket>,
    video_channel: &Option<Channel<InvokeResponseBody>>,
    early_camera: &Option<EarlyCamera>,
    audio_tasks: &mut AudioTasks,
) -> Option<String> {
    let mut media_write_failed: Option<String> = None;
    let frame_samples = state.audio_format.samples_per_frame();
    if let Some(audio) = state.local_audio.as_mut() {
        match audio.frame(frame_samples, state.muted) {
            Ok(samples) => {
                if !state.muted {
                    state.mic_level.observe_i16(&samples);
                }
                if let Err(error) = state.media.send_pcm(&samples, state.audio_format).await {
                    debug_call("desktop-media", format_args!("pcm send failed: {error:#}"));
                    media_write_failed = Some(error.to_string());
                }
            }
            Err(error) => {
                let _ = channel.send(DesktopCallPacket::MediaError {
                    code: "microphone_unavailable".into(),
                    message: Some(error.to_string()),
                });
                audio_tasks.retire_audio(state.local_audio.take());
            }
        }
    }

    if media_write_failed.is_none() {
        // Advance receive mixer monotonically even when local audio is absent.
        let elapsed = state.media.attached_elapsed();
        if let Ok(frames) = state.media.receive.render_due(elapsed) {
            for frame in frames {
                if state.speaker_muted {
                    continue;
                }
                state.speaker_level.observe_i16(&frame);
                if let Some(audio) = &state.local_audio {
                    let floats: Vec<f32> = frame
                        .iter()
                        .map(|&sample| f32::from(sample) / 32768.0)
                        .collect();
                    let _ = audio.playback.enqueue(
                        audio.playback_token,
                        &floats,
                        state.audio_format.sample_rate(),
                    );
                }
            }
        }

        // Pump outgoing video frames (capped per tick so audio never starves).
        for _ in 0..4 {
            let next_frame = state
                .local_video
                .as_mut()
                .and_then(LocalCameraCapture::try_recv_encoded);
            let Some(frame) = next_frame else {
                break;
            };
            if let Err(error) = state.media.send_video(&frame).await {
                debug_call(
                    "desktop-media",
                    format_args!("video send failed: {error:#}"),
                );
                media_write_failed = Some(error.to_string());
                break;
            }
        }
        if media_write_failed.is_none() {
            let local_jpeg = state
                .local_video
                .as_ref()
                .and_then(LocalCameraCapture::try_recv_self_view)
                .or_else(|| {
                    early_camera
                        .as_ref()
                        .filter(|e| e.call_id.as_deref().is_none_or(|id| id == state.call_id))
                        .and_then(EarlyCamera::try_recv_self_view)
                });
            if let Some(jpeg) = local_jpeg {
                state.pending_local_jpeg = Some(jpeg);
            }
            state.flush_video_frames(channel, video_channel.as_ref());
            for track_id in state.media.receive_video.take_keyframe_requests() {
                if let Err(error) = state.media.request_keyframe(track_id).await {
                    debug_call(
                        "desktop-media",
                        format_args!("video keyframe request failed track={track_id}: {error:#}"),
                    );
                }
            }
        }
    }
    media_write_failed
}
