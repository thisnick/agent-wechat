use super::*;

pub(super) fn dimensions(width: u16, height: u16) -> (u16, u16) {
    (width.clamp(64, 1920) & !1, height.clamp(64, 1080) & !1)
}

pub(super) fn encoder_kbps(format: CallVideoFormat) -> u32 {
    if format.max_width <= 640 && format.max_height <= 480 {
        return format.bitrate_kbps.unwrap_or(350).clamp(120, 1500);
    }
    format
        .bitrate_kbps
        .unwrap_or_else(|| {
            wechat_call_contracts::video_send_kbps(format.max_width, format.max_height)
        })
        .clamp(120, 3375)
}

// Camera devices can reject an unsupported size after FFmpeg starts.
// Retry with the previous device defaults while retaining the output ceiling.
pub(super) fn camera_input(
    source: &CameraSource,
    width: u16,
    height: u16,
    recovering: bool,
) -> (u16, u16) {
    if recovering
        && matches!(source, CameraSource::Device(_) | CameraSource::Auto)
        && (width > 640 || height > 480)
    {
        (640, 480)
    } else {
        (width, height)
    }
}

impl LocalCameraCapture {
    pub(super) fn fit_capture(&mut self, format: CallVideoFormat) -> Result<()> {
        let (width, height) = dimensions(format.max_width, format.max_height);
        let fps = format.max_fps.clamp(1, 24);
        if (self.capture_width, self.capture_height, self.capture_fps) != (width, height, fps) {
            self.capture_width = width;
            self.capture_height = height;
            self.capture_fps = fps;
            self.open_capture()?;
        }
        Ok(())
    }

    pub(super) fn open_capture(&mut self) -> Result<()> {
        self.restart_capture(false)?;
        let size = (self.capture_width, self.capture_height);
        if camera_input(&self.source, size.0, size.1, true) == size {
            return Ok(());
        }
        // FFmpeg may start successfully and then reject the requested device mode.
        // This runs on the blocking camera worker, before attaching the encoder.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let stage = self.stage1.as_ref().context("camera stage missing")?;
            let (ready, closed) = {
                let state = stage
                    .self_view
                    .state
                    .lock()
                    .map_err(|_| anyhow::anyhow!("camera preview unavailable"))?;
                (state.0.is_some(), state.1)
            };
            if closed || !self.is_camera_alive() {
                debug_call(
                    "video-cam",
                    format_args!(
                        "HD capture closed during startup; retrying the default device mode"
                    ),
                );
                return self.restart_capture(true);
            }
            if ready {
                return Ok(());
            }
            if Instant::now() >= deadline {
                // A cold device can take longer than the startup check. Let the
                // encoder attach and consume its first frame when it arrives.
                debug_call("video-cam", format_args!("HD capture still open after 3s without a frame; keeping the requested mode"));
                return Ok(());
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    pub(super) fn restart_capture(&mut self, recovering: bool) -> Result<()> {
        #[cfg(target_os = "macos")]
        let reopening = self.stage1.is_some() || recovering;
        self.stop_stage1();
        #[cfg(target_os = "macos")]
        if let CameraSource::Device(id) = &self.source {
            if reopening && id.bytes().all(|byte| byte.is_ascii_digit()) {
                ensure!(
                    list_cameras_fresh_with_ffmpeg(Some(&self.ffmpeg_path))
                        .iter()
                        .any(|camera| camera.id == *id),
                    "camera_unavailable"
                );
            }
        }
        let stage1 = spawn_camera_stage(
            &self.ffmpeg_path,
            &self.source,
            self.capture_width,
            self.capture_height,
            self.capture_fps,
            self.started_at,
            recovering,
        )?;
        self.stage1 = Some(stage1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn slow_hd_camera_keeps_its_mode_after_the_startup_check() {
        let fake = crate::video::tests::TempFakeFfmpeg::new(
            "hd-slow",
            r#"#!/bin/sh
case "$*" in
  *"-video_size 1920x1080"*)
    sleep 4
    while true; do
      printf '\377\330\377\332\000\004\001\002\021\377\331'
      sleep 0.03
    done ;;
esac
exit 1
"#,
        );
        let source = CameraSource::Device("test-camera".into());
        let mut camera =
            LocalCameraCapture::start_inner(&source, 1920, 1080, 15, Some(&fake.bin), false)
                .unwrap();
        camera
            .attach_encoder(format(CallVideoCodec::Jpeg, 1920, 1080))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while camera.try_recv_encoded().is_none() {
            assert!(
                Instant::now() < deadline,
                "slow HD camera failed to deliver"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejected_hd_device_mode_retries_before_any_keyframe_request() {
        let fake = crate::video::tests::TempFakeFfmpeg::new(
            "hd-retry",
            r#"#!/bin/sh
case "$*" in
  *"-video_size 1920x1080"*) echo hd >> "$0.opens"; exit 1 ;;
  *"mjpeg pipe:1"*)
    echo default >> "$0.opens"
    while true; do
      printf '\377\330\377\332\000\004\001\002\021\377\331'
      sleep 0.03
    done ;;
esac
exit 1
"#,
        );
        let source = CameraSource::Device("test-camera".into());
        let mut camera =
            LocalCameraCapture::start_inner(&source, 1920, 1080, 15, Some(&fake.bin), false)
                .unwrap();
        camera
            .attach_encoder(format(CallVideoCodec::Jpeg, 1920, 1080))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while camera.try_recv_encoded().is_none() {
            assert!(Instant::now() < deadline, "no frame after fallback");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            std::fs::read_to_string(fake.bin.with_extension("opens")).unwrap(),
            "hd\ndefault\n"
        );
    }

    #[test]
    fn hd_camera_retry_only_changes_device_input() {
        let hd = (1920, 1080);
        assert_eq!(camera_input(&CameraSource::Auto, 1920, 1080, false), hd);
        assert_eq!(
            camera_input(&CameraSource::Auto, 1920, 1080, true),
            (640, 480)
        );
        assert_eq!(camera_input(&CameraSource::Test, 1920, 1080, true), hd);
    }

    #[test]
    fn large_intermediate_jpeg_reaches_encoder_but_not_wire() {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xda, 0, 4, 1, 2];
        bytes.resize(MAX_VIDEO_PAYLOAD_BYTES + 1, 0);
        bytes.extend([0xff, 0xd9]);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let wire = Arc::new(LatestJpegSlot::new());
        for sink in [
            CameraFrameSink::Encoder(tx),
            CameraFrameSink::JpegPassthrough(wire.clone()),
        ] {
            let preview = LatestJpegSlot::new();
            read_camera_mjpeg_stream(
                bytes.as_slice(),
                &AtomicBool::new(false),
                Instant::now(),
                &preview,
                &Mutex::new(Some(sink)),
            );
            assert_eq!(preview.try_take().unwrap().bytes, bytes);
        }
        assert_eq!(rx.try_recv().unwrap(), bytes);
        assert!(wire.try_take().is_none());
    }

    fn format(codec: CallVideoCodec, max_width: u16, max_height: u16) -> CallVideoFormat {
        CallVideoFormat {
            codec,
            mode: CallVideoMode::Passthrough,
            max_width,
            max_height,
            max_fps: 15,
            bitrate_kbps: None,
            rotation_degrees: None,
        }
    }

    #[test]
    fn bitrate_follows_negotiated_send_size() {
        for (w, h, expected) in [(640, 480, 350), (1280, 720, 1500), (1920, 1080, 3375)] {
            let mut f = format(CallVideoCodec::H265, w, h);
            assert_eq!(encoder_kbps(f), expected);
            f.bitrate_kbps = Some(320);
            assert_eq!(encoder_kbps(f), 320);
        }
    }

    #[test]
    fn early_camera_sends_rotated_hd_and_respects_sd_jpeg_limits() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        let caps = probe_ffmpeg_capabilities(Some(&ffmpeg));
        if !caps.jpeg_encode {
            return;
        }
        let mut camera = LocalCameraCapture::start_inner(
            &CameraSource::Smpte,
            640,
            480,
            15,
            Some(&ffmpeg),
            false,
        )
        .unwrap();
        for (codec, available) in [
            (CallVideoCodec::H264, caps.h264_encode),
            (CallVideoCodec::H265, caps.h265_encode),
            (CallVideoCodec::Jpeg, true),
        ] {
            if !available {
                continue;
            }
            let jpeg = codec == CallVideoCodec::Jpeg;
            let (width, height) = if jpeg { (640, 480) } else { (1920, 1080) };
            camera.attach_encoder(format(codec, width, height)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let frame = loop {
                if let Some(frame) = camera.try_recv_encoded() {
                    break frame;
                }
                assert!(Instant::now() < deadline, "no {codec:?} output");
                thread::sleep(Duration::from_millis(20));
            };
            let mut decoder = Command::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-i",
                    "pipe:0",
                    "-frames:v",
                    "1",
                    "-c:v",
                    "png",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            decoder
                .stdin
                .take()
                .unwrap()
                .write_all(&frame.bytes)
                .unwrap();
            let output = decoder.wait_with_output().unwrap();
            assert!(output.status.success());
            let picture = image::load_from_memory(&output.stdout).unwrap();
            assert_eq!(
                (picture.width(), picture.height()),
                if jpeg { (640, 480) } else { (1080, 1920) },
                "{codec:?}"
            );
        }
    }

    #[test]
    fn desktop_rotation_zero_keeps_local_camera_and_capture_upright_without_rotate_flag() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        let caps = probe_ffmpeg_capabilities(Some(&ffmpeg));
        let codec = if caps.h264_encode {
            CallVideoCodec::H264
        } else if caps.h265_encode {
            CallVideoCodec::H265
        } else {
            return;
        };
        let upright_fmt = CallVideoFormat {
            rotation_degrees: Some(0),
            ..format(codec, 320, 240)
        };
        assert!(!upright_fmt.pre_rotate_send_ccw());
        assert!(format(codec, 320, 240).pre_rotate_send_ccw());

        let decode_size = |bytes: &[u8]| {
            let mut decoder = Command::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-i",
                    "pipe:0",
                    "-frames:v",
                    "1",
                    "-c:v",
                    "png",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            decoder.stdin.take().unwrap().write_all(bytes).unwrap();
            let output = decoder.wait_with_output().unwrap();
            assert!(output.status.success());
            let picture = image::load_from_memory(&output.stdout).unwrap();
            (picture.width(), picture.height())
        };

        // Direct LocalVideoCapture (`wx calls` / headless sessions).
        let mut direct =
            LocalVideoCapture::start_inner(&CameraSource::Smpte, upright_fmt, Some(&ffmpeg), false)
                .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let direct_frame = loop {
            if let Some(frame) = direct.try_recv() {
                break frame;
            }
            assert!(
                Instant::now() < deadline,
                "no upright LocalVideoCapture output"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            direct_frame.flags & wechat_call_contracts::pcm_envelope::FLAG_ROTATION_MASK,
            0
        );
        assert_eq!(decode_size(&direct_frame.bytes), (320, 240));
        drop(direct);

        // Two-stage LocalCameraCapture (Desktop app).
        if !caps.jpeg_encode {
            return;
        }
        let mut camera = LocalCameraCapture::start_inner(
            &CameraSource::Smpte,
            320,
            240,
            15,
            Some(&ffmpeg),
            false,
        )
        .unwrap();
        camera.attach_encoder(upright_fmt).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let stage2_frame = loop {
            if let Some(frame) = camera.try_recv_encoded() {
                break frame;
            }
            assert!(
                Instant::now() < deadline,
                "no upright LocalCameraCapture output"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            stage2_frame.flags & wechat_call_contracts::pcm_envelope::FLAG_ROTATION_MASK,
            0
        );
        assert_eq!(decode_size(&stage2_frame.bytes), (320, 240));
    }
}
