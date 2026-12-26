use super::*;
use wechat_calls::session::DirectVideoTxOrientation;

pub(super) fn send_format_for_protocol(
    format: CallVideoFormat,
    protocol_version: u32,
) -> CallVideoFormat {
    if protocol_version >= CALL_PROTOCOL_VERSION {
        format
    } else {
        CallVideoFormat {
            rotation_degrees: None,
            ..format
        }
    }
}

impl BackendSink {
    pub async fn set_video_wire_codec(&self, codec: CallVideoCodec) -> Result<()> {
        self.set_video_wire_profile(codec, DirectVideoTxOrientation::Rotated90Ccw)
            .await
    }
    pub async fn set_video_wire_profile(
        &self,
        codec: CallVideoCodec,
        tx_orientation: DirectVideoTxOrientation,
    ) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .set_video_wire_profile_inner(&self.ticket, codec, tx_orientation)
    }
}

impl CallService {
    fn to_codec(codec: CallVideoCodec) -> wechat_calls::video_codec::VideoCodec {
        match codec {
            CallVideoCodec::H265 => wechat_calls::video_codec::VideoCodec::H265,
            CallVideoCodec::H264 => wechat_calls::video_codec::VideoCodec::H264,
            CallVideoCodec::Jpeg => wechat_calls::video_codec::VideoCodec::Jpeg,
        }
    }
    fn from_codec(codec: wechat_calls::video_codec::VideoCodec) -> CallVideoCodec {
        match codec {
            wechat_calls::video_codec::VideoCodec::H265 => CallVideoCodec::H265,
            wechat_calls::video_codec::VideoCodec::H264 => CallVideoCodec::H264,
            wechat_calls::video_codec::VideoCodec::Jpeg => CallVideoCodec::Jpeg,
        }
    }
    pub(super) fn host_video_capabilities(
        &self,
        capabilities: CallCapabilities,
    ) -> Option<CallVideoCapabilities> {
        if !capabilities.direct_video && !capabilities.conference_video {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let hd = capabilities.direct_video;
        Some(CallVideoCapabilities {
            send_codecs: host
                .supported_send_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            receive_codecs: host
                .supported_receive_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            max_width: Some(if hd { 1920 } else { 640 }),
            max_height: Some(if hd { 1080 } else { 480 }),
            max_fps: Some(if hd { 24 } else { 15 }),
        })
    }
    pub(super) fn validate_video_capabilities(video: &CallVideoCapabilities) -> Result<()> {
        if video.send_codecs.len() > 8 || video.receive_codecs.len() > 8 {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        for list in [&video.send_codecs, &video.receive_codecs] {
            for (index, codec) in list.iter().enumerate() {
                if list[..index].contains(codec) {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
            }
        }
        if video.max_width.is_some_and(|w| !(64..=1920).contains(&w))
            || video.max_height.is_some_and(|h| !(64..=1080).contains(&h))
            || video.max_fps.is_some_and(|fps| !(1..=60).contains(&fps))
        {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        Ok(())
    }
    pub(super) fn set_video_wire_profile_inner(
        &self,
        ticket: &Ticket,
        codec: CallVideoCodec,
        tx_orientation: DirectVideoTxOrientation,
    ) -> Result<()> {
        let mut state = self.lock()?;
        if !self.ticket_current(&state, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = state
            .call
            .as_mut()
            .filter(|call| call.identity == ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let client_video = call.client_video.clone();
        if call.video_wire_codec != codec || call.video_tx_orientation != tx_orientation {
            call.video_wire_codec = codec;
            call.video_tx_orientation = tx_orientation;
            if call.call_type == CallType::Video {
                (call.video_send_format, call.video_receive_format) = self
                    .negotiate_video_formats_with_orientation(
                        codec,
                        tx_orientation,
                        client_video.as_ref(),
                        &call.peer,
                    );
            }
        }
        Ok(())
    }
    pub(super) fn negotiate_video_formats(
        &self,
        wire: CallVideoCodec,
        video: Option<&CallVideoCapabilities>,
        peer: &str,
    ) -> (Option<CallVideoFormat>, Option<CallVideoFormat>) {
        self.negotiate_video_formats_with_orientation(
            wire,
            DirectVideoTxOrientation::Rotated90Ccw,
            video,
            peer,
        )
    }
    pub(super) fn negotiate_video_formats_with_orientation(
        &self,
        wire: CallVideoCodec,
        tx_orientation: DirectVideoTxOrientation,
        video: Option<&CallVideoCapabilities>,
        peer: &str,
    ) -> (Option<CallVideoFormat>, Option<CallVideoFormat>) {
        let hd = !peer.ends_with("@chatroom");
        let send_orientation = if hd {
            tx_orientation
        } else {
            DirectVideoTxOrientation::Rotated90Ccw
        };
        (
            Self::negotiate_video_format(wire, video, true, hd, send_orientation),
            Self::negotiate_video_format(
                wire,
                video,
                false,
                hd,
                DirectVideoTxOrientation::Rotated90Ccw,
            ),
        )
    }
    fn negotiate_video_format(
        wire: CallVideoCodec,
        client_video: Option<&CallVideoCapabilities>,
        is_send: bool,
        hd: bool,
        tx_orientation: DirectVideoTxOrientation,
    ) -> Option<CallVideoFormat> {
        let video = client_video?;
        let codecs = if is_send {
            &video.send_codecs
        } else {
            &video.receive_codecs
        };
        if codecs.is_empty() {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let wanted: Vec<_> = codecs.iter().copied().map(Self::to_codec).collect();
        let (selected, passthrough) = wechat_calls::video_codec::negotiate_video_codec(
            Self::to_codec(wire),
            &wanted,
            &host,
            is_send,
        )?;
        let codec = Self::from_codec(selected);
        // HD requires both dimensions on a direct call. Partial requests retain the SD ceilings.
        // Receive JPEG stays capped at SD so standalone frames stay within the 512 KiB WXCM limit.
        let hd = hd
            && (is_send || codec != CallVideoCodec::Jpeg)
            && video.max_width.is_some()
            && video.max_height.is_some();
        let max_width = video
            .max_width
            .unwrap_or(640)
            .clamp(64, if hd { 1920 } else { 640 });
        let max_height = video
            .max_height
            .unwrap_or(480)
            .clamp(64, if hd { 1080 } else { 480 });
        let max_fps = video
            .max_fps
            .unwrap_or(15)
            .clamp(1, if hd { 24 } else { 15 });
        let rotation_degrees = is_send.then(|| {
            if codec == CallVideoCodec::Jpeg {
                0
            } else {
                tx_orientation.client_rotation_degrees()
            }
        });
        Some(CallVideoFormat {
            codec,
            mode: if passthrough {
                CallVideoMode::Passthrough
            } else {
                CallVideoMode::Transcoded
            },
            max_width,
            max_height,
            max_fps,
            bitrate_kbps: (!passthrough && codec != CallVideoCodec::Jpeg)
                .then(|| wechat_call_contracts::video_send_kbps(max_width, max_height)),
            rotation_degrees,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::ownership::{AccountAuthority, CallIdentity};

    struct DummyBackend;
    impl CallBackend for DummyBackend {
        fn authority(&self, _account: &str) -> Option<AccountAuthority> {
            None
        }
        fn capabilities(&self, _account: &str) -> CallCapabilities {
            CallCapabilities {
                direct_audio: true,
                direct_video: true,
                conference_audio: true,
                conference_video: true,
                ..Default::default()
            }
        }
        fn submit(
            &self,
            _request: BackendRequest,
            _sink: BackendSink,
        ) -> BackendFuture<Result<BackendOutcome>> {
            Box::pin(async { Ok(BackendOutcome::Connected) })
        }
        fn send_audio(&self, _request: BackendAudioRequest) -> BackendFuture<Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn stop(&self, _identity: CallIdentity) -> BackendFuture<Result<BackendOutcome>> {
            Box::pin(async { Ok(BackendOutcome::Ended) })
        }
    }

    #[test]
    fn direct_receive_negotiates_hd_for_compressed_codecs_and_keeps_jpeg_and_legacy_sd() {
        let service = CallService::new(Arc::new(DummyBackend));
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let dims = |fmt: Option<CallVideoFormat>| {
            let f = fmt.expect("negotiated video format");
            (f.codec, f.mode, f.max_width, f.max_height, f.max_fps)
        };

        // Direct HD passthrough for H.265 and H.264 when both client dimensions are provided.
        for wire in [CallVideoCodec::H265, CallVideoCodec::H264] {
            let caps = CallVideoCapabilities {
                send_codecs: vec![wire],
                receive_codecs: vec![wire],
                max_width: Some(1920),
                max_height: Some(1080),
                max_fps: Some(30),
            };
            let (send, recv) = service.negotiate_video_formats(wire, Some(&caps), "peer");
            assert_eq!(
                dims(send),
                (wire, CallVideoMode::Passthrough, 1920, 1080, 24)
            );
            assert_eq!(
                dims(recv),
                (wire, CallVideoMode::Passthrough, 1920, 1080, 24)
            );

            // Group calls remain capped at SD for both send and receive.
            let (room_send, room_recv) =
                service.negotiate_video_formats(wire, Some(&caps), "room@chatroom");
            assert_eq!(
                dims(room_send),
                (wire, CallVideoMode::Passthrough, 640, 480, 15)
            );
            assert_eq!(
                dims(room_recv),
                (wire, CallVideoMode::Passthrough, 640, 480, 15)
            );
        }

        // Older/SD-only clients (omitted, partial, SD, or smaller caps) keep their ceilings.
        for (w, h, expected) in [
            (None, None, (640, 480)),
            (Some(1920), None, (640, 480)),
            (None, Some(1080), (640, 480)),
            (Some(640), Some(480), (640, 480)),
            (Some(320), Some(240), (320, 240)),
            (Some(1280), Some(720), (1280, 720)),
        ] {
            let caps = CallVideoCapabilities {
                send_codecs: vec![CallVideoCodec::H265],
                receive_codecs: vec![CallVideoCodec::H265],
                max_width: w,
                max_height: h,
                max_fps: Some(15),
            };
            let (_, recv) =
                service.negotiate_video_formats(CallVideoCodec::H265, Some(&caps), "peer");
            let f = recv.expect("receive format");
            assert_eq!((f.max_width, f.max_height), expected);
        }

        // Desktop-style JPEG receive stays capped at SD even when requesting 1920x1080 for send.
        if host.can_transcode(
            wechat_calls::video_codec::VideoCodec::H265,
            wechat_calls::video_codec::VideoCodec::Jpeg,
        ) {
            let desktop = CallVideoCapabilities {
                send_codecs: vec![CallVideoCodec::H265],
                receive_codecs: vec![CallVideoCodec::Jpeg],
                max_width: Some(1920),
                max_height: Some(1080),
                max_fps: Some(15),
            };
            let (send, recv) =
                service.negotiate_video_formats(CallVideoCodec::H265, Some(&desktop), "peer");
            assert_eq!(
                dims(send),
                (
                    CallVideoCodec::H265,
                    CallVideoMode::Passthrough,
                    1920,
                    1080,
                    15
                )
            );
            assert_eq!(
                dims(recv),
                (
                    CallVideoCodec::Jpeg,
                    CallVideoMode::Transcoded,
                    640,
                    480,
                    15
                )
            );
            assert_eq!(recv.unwrap().bitrate_kbps, None);
        }

        // Transcoded compressed HD receive (H.265 wire -> H.264 client) carries scaled bitrate.
        if host.can_transcode(
            wechat_calls::video_codec::VideoCodec::H265,
            wechat_calls::video_codec::VideoCodec::H264,
        ) {
            let caps = CallVideoCapabilities {
                send_codecs: vec![CallVideoCodec::H265],
                receive_codecs: vec![CallVideoCodec::H264],
                max_width: Some(1280),
                max_height: Some(720),
                max_fps: Some(15),
            };
            let (_, recv) =
                service.negotiate_video_formats(CallVideoCodec::H265, Some(&caps), "peer");
            assert_eq!(
                dims(recv),
                (
                    CallVideoCodec::H264,
                    CallVideoMode::Transcoded,
                    1280,
                    720,
                    15
                )
            );
            assert_eq!(recv.unwrap().bitrate_kbps, Some(1500));
        }
    }

    #[test]
    fn desktop_orientation_sets_zero_rotation_on_v5_and_omits_for_older_clients_and_conferences() {
        let service = CallService::new(Arc::new(DummyBackend));
        let caps = CallVideoCapabilities {
            send_codecs: vec![CallVideoCodec::H265, CallVideoCodec::H264],
            receive_codecs: vec![CallVideoCodec::H265],
            max_width: Some(1920),
            max_height: Some(1080),
            max_fps: Some(24),
        };

        // Direct desktop peer: send format requests 0° upright on v5, receive keeps None.
        let (desktop_send, desktop_recv) = service.negotiate_video_formats_with_orientation(
            CallVideoCodec::H265,
            DirectVideoTxOrientation::Upright,
            Some(&caps),
            "peer",
        );
        let desktop_send = desktop_send.expect("desktop send format");
        assert_eq!(desktop_send.rotation_degrees, Some(0));
        assert!(!desktop_send.pre_rotate_send_ccw());
        assert_eq!(desktop_recv.expect("desktop recv").rotation_degrees, None);
        // Older v3/v4 clients never see the new `rotationDegrees` field (preventing deny_unknown_fields failure).
        assert_eq!(
            send_format_for_protocol(desktop_send, 4).rotation_degrees,
            None
        );
        assert_eq!(
            send_format_for_protocol(desktop_send, 3).rotation_degrees,
            None
        );
        assert_eq!(
            send_format_for_protocol(desktop_send, CALL_PROTOCOL_VERSION).rotation_degrees,
            Some(0)
        );

        // Direct mobile/unknown peer: send format keeps 90° CCW pre-rotation hint.
        let (mobile_send, _) = service.negotiate_video_formats_with_orientation(
            CallVideoCodec::H265,
            DirectVideoTxOrientation::Rotated90Ccw,
            Some(&caps),
            "peer",
        );
        let mobile_send = mobile_send.expect("mobile send format");
        assert_eq!(mobile_send.rotation_degrees, Some(90));
        assert!(mobile_send.pre_rotate_send_ccw());

        // Conferences always stay on 90° CCW regardless of the passed orientation.
        let (conf_send, _) = service.negotiate_video_formats_with_orientation(
            CallVideoCodec::H265,
            DirectVideoTxOrientation::Upright,
            Some(&caps),
            "room@chatroom",
        );
        let conf_send = conf_send.expect("conference send format");
        assert_eq!(conf_send.rotation_degrees, Some(90));
        assert!(conf_send.pre_rotate_send_ccw());
    }
}
