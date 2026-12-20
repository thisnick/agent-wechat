//! The account actor's attach, early-camera and prewarm steps: starting and
//! finishing a media attach, and the camera and audio it opens ahead of one.
use super::*;

impl AccountActor {
    pub(super) fn start_attach(&mut self, request: Box<AttachMediaRequest>) {
        let call_id = request.call_id.clone();
        if self
            .active_media
            .as_ref()
            .is_some_and(|m| m.call_id == call_id)
        {
            let _ = request.reply.send(Ok(()));
            return;
        }
        if let Some(task) = self
            .attaching
            .as_mut()
            .filter(|task| task.request.call_id == call_id)
        {
            task.additional_replies.push(request.reply);
            return;
        }
        cancel_attach(
            &mut self.attaching,
            &mut self.audio_tasks,
            Err("superseded".into()),
        );
        self.audio_tasks.cancel_switch("superseded");
        self.camera.stop(self.active_media.as_mut());
        if let Some(old) = self.active_media.take() {
            old.close(&mut self.audio_tasks);
        }
        let Some(owner_token) = self.owner_tokens.get(&call_id).cloned() else {
            let _ = self.channel.send(DesktopCallPacket::MediaError {
                code: "media_attach_failed".into(),
                message: Some("missing_owner_token".into()),
            });
            let _ = request.reply.send(Err("missing_owner_token".into()));
            return;
        };
        let audio_format = match AudioFormat::new(
            self.control.format.sample_rate,
            self.control.format.channels,
            self.control.format.frame_ms,
        ) {
            Ok(fmt) => fmt,
            Err(error) => {
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "unsupported".into(),
                    message: Some(error.to_string()),
                });
                let _ = request.reply.send(Err("unsupported".into()));
                return;
            }
        };
        let audio_opts = audio_options(&request.devices);
        let warm = PrewarmAudio::take_matching(
            &mut self.prewarm,
            &call_id,
            &audio_opts,
            &mut self.audio_tasks,
        );
        let prev_audio_retiring = self.audio_tasks.retiring.take();
        let AttachAudioStartup {
            cancel: audio_cancel,
            handle: audio_handle,
            result: audio_result,
        } = spawn_attach_audio(warm, prev_audio_retiring, audio_opts);
        let client_id = self.control.client_id.clone();
        let control_format = self.control.format;
        let endpoint_clone = self.endpoint.clone();
        let attach_call_id = call_id.clone();
        let attach_ffmpeg = self.ffmpeg.clone();
        let media_handle = AbortOnDropHandle::new(tokio::spawn(async move {
            MediaClient::attach_passthrough_parts_with_ffmpeg(
                &endpoint_clone,
                &client_id,
                control_format,
                &attach_call_id,
                &owner_token,
                attach_ffmpeg,
            )
            .await
        }));
        self.attaching = Some(PendingAttachTask {
            request,
            audio_format,
            media_handle: Some(media_handle),
            media_result: None,
            audio_cancel,
            audio_handle,
            audio_result,
            switch: None,
            additional_replies: Vec::new(),
            pending_track_events: VecDeque::new(),
        });
    }

    pub(super) fn set_early_camera(
        &mut self,
        call_id: String,
        enabled: bool,
        devices: DeviceSelection,
        reply: MediaReply,
    ) {
        if self
            .active_media
            .as_ref()
            .is_some_and(|s| s.call_id == call_id)
        {
            let _ = reply.send(Ok(()));
            return;
        }
        if let Some(task) = self
            .attaching
            .as_mut()
            .filter(|t| t.request.call_id == call_id)
        {
            task.request.initial_camera_enabled =
                enabled && task.request.call_type == CallType::Video;
        }
        if !enabled {
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.call_id.as_deref().is_none_or(|id| id == call_id))
            {
                self.camera.retire_early(self.early_camera.take());
            }
            let _ = reply.send(Ok(()));
        } else {
            // Refuse stale enable requests once the call has ended, lost ownership,
            // or another call owns active media so the webcam can never leak open.
            let call_is_preconnected_video = self.active_media.is_none()
                && self.attaching.as_ref().is_none_or(|t| {
                    t.request.call_id == call_id && t.request.call_type == CallType::Video
                })
                && self.control.call.as_ref().is_some_and(|c| {
                    c.call_id == call_id
                        && c.owned_by_this_client
                        && c.call_type == CallType::Video
                        && matches!(
                            c.state,
                            CallState::Dialing | CallState::Ringing | CallState::Connecting
                        )
                });
            if !call_is_preconnected_video {
                let _ = reply.send(Ok(()));
                return;
            }
            let already_matching = self.early_camera.as_ref().is_some_and(|e| {
                e.call_id.as_deref() == Some(call_id.as_str())
                    && e.camera_device_id == devices.camera_device_id
            });
            if !already_matching {
                self.camera.retire_early(self.early_camera.take());
                self.early_camera = Some(self.camera.start_early(
                    None,
                    Some(call_id),
                    devices.camera_device_id,
                    None,
                    self.ffmpeg.clone(),
                ));
            }
            let _ = reply.send(Ok(()));
        }
    }

    pub(in crate::calls) fn expire_prewarm(&mut self) {
        let now = tokio::time::Instant::now();
        if self
            .prewarm
            .as_ref()
            .and_then(|w| w.deadline)
            .is_some_and(|d| d <= now)
        {
            PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
        }
        if self
            .early_camera
            .as_ref()
            .and_then(|e| e.deadline)
            .is_some_and(|d| d <= now)
        {
            self.camera.retire_early(self.early_camera.take());
        }
        if let Some((call_id, deadline)) = self.pending_alert_deadline.as_ref() {
            if *deadline <= now {
                let call_id = call_id.clone();
                self.pending_alert_deadline = None;
                self.call_alerts
                    .clear_pending_offer(&self.endpoint.account, &call_id);
            }
        }
    }

    pub(in crate::calls) fn on_prewarm_opened(
        &mut self,
        opened: Result<Result<LocalAudio>, tokio::task::JoinError>,
    ) {
        match opened {
            Ok(Ok(audio)) if self.active_media.is_none() => {
                if let Some(warm) = self.prewarm.as_mut() {
                    warm.audio = WarmAudio::Ready(audio);
                }
            }
            Ok(Ok(audio)) => {
                self.audio_tasks.retire_audio(Some(audio));
                self.prewarm = None;
            }
            _ => {
                // Attach retries cold if pre-warm could not acquire a device.
                self.prewarm = None;
            }
        }
    }

    pub(in crate::calls) fn on_early_camera_opened(
        &mut self,
        early_res: Result<Result<LocalCameraCapture>, tokio::task::JoinError>,
    ) {
        match early_res {
            Ok(Ok(capture)) if self.active_media.is_none() => {
                if let Some(early) = self.early_camera.as_mut() {
                    early.state = EarlyCameraState::Ready(Box::new(capture));
                }
            }
            Ok(Ok(capture)) => {
                self.camera.retire_capture(Some(capture));
                self.early_camera = None;
            }
            Ok(Err(error)) => {
                self.early_camera = None;
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "camera_unavailable".into(),
                    message: Some(error.to_string()),
                });
            }
            Err(_) => {
                self.early_camera = None;
            }
        }
    }

    pub(in crate::calls) fn on_attach_step(&mut self, step: AttachStep) {
        if let Some(task) = self.attaching.as_mut() {
            match step {
                AttachStep::Media(res) => task.media_result = Some(*res),
                AttachStep::Audio(res) => task.audio_result = Some(res),
            }
            if task.has_pending_work() {
                return;
            }
        }
        let Some(task) = self.attaching.take() else {
            return;
        };
        self.finish_attach(task);
    }

    fn finish_attach(&mut self, mut task: PendingAttachTask) {
        let media_res = task
            .media_result
            .take()
            .unwrap_or_else(|| Err(anyhow::anyhow!("media attach missing")));
        let audio_res = task
            .audio_result
            .take()
            .unwrap_or_else(|| Err(anyhow::anyhow!("audio attach missing")));
        let AttachMediaRequest {
            call_id,
            call_type,
            initial_muted,
            initial_camera_enabled,
            devices,
            speaker_muted,
            reply,
        } = *task.request;
        if reply.is_closed() && task.additional_replies.iter().all(|r| r.is_closed()) {
            self.discard_attach(&call_id, media_res, audio_res);
            return;
        }
        let replies = std::iter::once(reply).chain(task.additional_replies);
        let mut media = match media_res {
            Ok(media) => media,
            Err(error) => {
                if self
                    .early_camera
                    .as_ref()
                    .is_some_and(|e| e.call_id.as_deref() == Some(call_id.as_str()))
                {
                    self.camera.retire_early(self.early_camera.take());
                }
                if let Ok(audio) = audio_res {
                    self.audio_tasks.retire_audio(Some(audio));
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "media_attach_failed".into(),
                    message: Some(error.to_string()),
                });
                for r in replies {
                    let _ = r.send(Err("media_attach_failed".into()));
                }
                if let Some((_, switch_reply)) = task.switch {
                    let _ = switch_reply.send(Err("media_attach_failed".into()));
                }
                return;
            }
        };
        let local_audio = audio_res;
        let _ = media.synchronize_tracks(&self.control, &call_id);
        replay_pending_track_events(
            task.pending_track_events,
            &mut media.receive,
            &mut media.receive_video,
            &call_id,
            &self.channel,
        );
        if let Some(call) = self.control.call.as_ref().filter(|c| c.call_id == call_id) {
            let _ = media.receive.roster(call);
            media.receive_video.roster(call);
        }
        let _ = self.channel.send(DesktopCallPacket::TracksSynced {
            tracks: all_media_tracks(&media),
        });
        let local_audio = match local_audio {
            Ok(mut audio) => {
                // Do not transmit samples captured during signaling or attachment.
                audio.discard_capture();
                Some(audio)
            }
            Err(error) => {
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "microphone_unavailable".into(),
                    message: Some(error.to_string()),
                });
                None
            }
        };
        let state = self.active_media.insert(ActiveMediaState {
            call_id,
            call_type,
            media,
            audio_format: task.audio_format,
            local_audio,
            local_video: None,
            video_gen: 0,
            active_camera_id: None,
            active_video_format: None,
            devices,
            muted: initial_muted,
            camera_enabled: initial_camera_enabled && call_type == CallType::Video,
            speaker_muted,
            local_media_stopped: false,
            mic_level: SignalLevel::default(),
            speaker_level: SignalLevel::default(),
            track_levels: BTreeMap::new(),
            last_sent_levels: None,
            last_local_jpeg: None,
            pending_local_jpeg: None,
            video_visible: self.video_visibility.is_visible(),
            video_in_flight_since: None,
        });
        for r in replies {
            let _ = r.send(Ok(()));
        }
        if let Some((selection, switch_reply)) = task.switch {
            let camera_changed = state.devices.camera_device_id != selection.camera_device_id;
            if camera_changed {
                self.camera.retire_early(self.early_camera.take());
            }
            switch_media_devices(
                state,
                selection,
                switch_reply,
                &mut self.audio_tasks,
                &mut self.camera,
                self.ffmpeg.clone(),
            );
            // If the mid-attach switch only changed audio devices, still adopt/start video.
            if !camera_changed {
                self.camera.adopt_early_or_start(
                    state,
                    &mut self.early_camera,
                    self.ffmpeg.clone(),
                    None,
                );
            }
        } else {
            // Seamlessly hand off ringing Stage 1 camera into connected Stage 2 without reopening.
            self.camera.adopt_early_or_start(
                state,
                &mut self.early_camera,
                self.ffmpeg.clone(),
                None,
            );
        }
    }

    /// Release what an attach acquired after everyone waiting for it left.
    fn discard_attach(
        &mut self,
        call_id: &str,
        media_res: Result<MediaClient>,
        audio_res: Result<LocalAudio>,
    ) {
        if self
            .early_camera
            .as_ref()
            .is_some_and(|e| e.call_id.as_deref() == Some(call_id))
        {
            self.camera.retire_early(self.early_camera.take());
        }
        if let Ok(mut media) = media_res {
            tokio::spawn(async move {
                let _ = timeout(Duration::from_secs(2), media.socket.close(None)).await;
            });
        }
        if let Ok(audio) = audio_res {
            self.audio_tasks.retire_audio(Some(audio));
        }
    }
}
