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
        // H.26x encoders can scale down. JPEG is forwarded straight from the camera stage.
        let current = (self.capture_width, self.capture_height);
        if width > current.0
            || height > current.1
            || (format.codec == CallVideoCodec::Jpeg && current != (width, height))
        {
            self.capture_width = width;
            self.capture_height = height;
            self.restart_capture(false)?;
        }
        Ok(())
    }

    pub(super) fn restart_capture(&mut self, recovering: bool) -> Result<()> {
        self.stop_stage1();
        #[cfg(target_os = "macos")]
        if let CameraSource::Device(id) = &self.source {
            if id.bytes().all(|byte| byte.is_ascii_digit()) {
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
            1920,
            1080,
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
}
