use super::*;
use wechat_call_contracts::call_types::CallVideoCapabilities;

const MAX_WIDTH: u16 = 1920;
const MAX_HEIGHT: u16 = 1080;

pub(super) fn desktop_video(
    mut local: CallVideoCapabilities,
    host: Option<&CallVideoCapabilities>,
) -> CallVideoCapabilities {
    if let Some((width, height)) = host.and_then(|v| v.max_width.zip(v.max_height)) {
        local.max_width = Some(width.min(MAX_WIDTH));
        local.max_height = Some(height.min(MAX_HEIGHT));
    }
    local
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
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080)] {
            let host = CallVideoCapabilities {
                max_width: Some(w),
                max_height: Some(h),
                ..Default::default()
            };
            let ready = desktop_video(local.clone(), Some(&host));
            assert_eq!(
                (ready.max_width, ready.max_height, ready.max_fps),
                (Some(w), Some(h), Some(15))
            );
        }
    }
}
