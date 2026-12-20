use super::*;
use wechat_call_contracts::call_types::CallVideoCapabilities;

pub(super) fn desktop_video(
    local: CallVideoCapabilities,
    host: Option<&CallVideoCapabilities>,
) -> CallVideoCapabilities {
    wechat_call_client::video::adopt_host_video_limits(local, host)
}

pub(super) fn spawn_stage1_camera(
    camera_id: Option<String>,
    ffmpeg: Option<PathBuf>,
    retire: Option<tokio::task::JoinHandle<()>>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        if let Some(retire) = retire {
            let _ = retire.await;
        }
        tokio::task::spawn_blocking(move || {
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())
                .map_err(|message| anyhow::anyhow!(message))?;
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            // The send track is unknown while ringing. Upgrade when attaching it.
            LocalCameraCapture::start(&source, 640, 480, 15, ffmpeg.as_deref())
        })
        .await
        .context("camera capture task panicked")?
    })
}

pub(super) fn spawn_stage1_and_encoder(
    camera_id: Option<String>,
    format: CallVideoFormat,
    ffmpeg: Option<PathBuf>,
    retire: Option<tokio::task::JoinHandle<()>>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        if let Some(retire) = retire {
            let _ = retire.await;
        }
        tokio::task::spawn_blocking(move || {
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())
                .map_err(|message| anyhow::anyhow!(message))?;
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let mut capture = LocalCameraCapture::start(
                &source,
                format.max_width,
                format.max_height,
                format.max_fps,
                ffmpeg.as_deref(),
            )?;
            if cancel.is_cancelled() {
                drop(capture);
                anyhow::bail!("camera startup superseded");
            }
            capture.attach_encoder(format)?;
            Ok(capture)
        })
        .await
        .context("camera capture task panicked")?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_requests_hd_on_capable_servers_and_keeps_legacy_limits() {
        let local = CallVideoCapabilities {
            max_width: Some(640),
            max_height: Some(480),
            max_fps: Some(15),
            ..Default::default()
        };
        assert_eq!(desktop_video(local.clone(), None), local);
        for (w, h, host_fps, expected_fps) in [
            (640, 480, None, 15),
            (1280, 720, Some(24), 24),
            (1920, 1080, Some(30), 24),
        ] {
            let host = CallVideoCapabilities {
                max_width: Some(w),
                max_height: Some(h),
                max_fps: host_fps,
                ..Default::default()
            };
            let ready = desktop_video(local.clone(), Some(&host));
            assert_eq!(
                (ready.max_width, ready.max_height, ready.max_fps),
                (Some(w), Some(h), Some(expected_fps))
            );
        }
    }
}
