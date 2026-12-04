//! CLI commands and streaming output writers for multi-select message downloads.
use super::{encode, Remote};
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wechat_core::{
    downloads::extract_zip_file_to_new_dir, DownloadBundleState, DownloadPackaging,
    DownloadQuality, MessageDownload, MessageDownloadPreview, MessageDownloadRequest,
};

/// Arguments for `wx messages download`.
#[derive(Args)]
pub(crate) struct DownloadArgs {
    /// One or more opaque local message IDs from wx messages list (up to 100).
    #[arg(required = true, value_name = "MESSAGE_ID")]
    pub message_ids: Vec<String>,
    /// Optional source chat ID guard; every referenced message must belong to this chat.
    #[arg(long, value_name = "SOURCE_CHAT")]
    pub from: Option<String>,
    /// Prefer compressed standard/normal copies instead of retrieving uncached original files.
    #[arg(long)]
    pub standard: bool,
    /// Use only rendered text and copies the daemon has already saved; never start a transfer.
    #[arg(long)]
    pub cached_only: bool,
    /// Preview included files, fallbacks and likely size without retrieving media or writing files.
    #[arg(long, conflicts_with = "detach")]
    pub dry_run: bool,
    /// Output format for multi-item downloads: zip archive (default) or extracted directory.
    #[arg(long, default_value = "zip", value_parser = ["zip", "dir"], value_name = "FORMAT")]
    pub format: String,
    /// Save the downloaded file, archive or directory to this new path; existing paths are not overwritten.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// Return as soon as the download bundle is created instead of waiting or saving.
    #[arg(long)]
    pub detach: bool,
    /// Seconds to wait for media retrieval before returning; work continues after the wait ends.
    #[arg(
        long,
        default_value_t = 60,
        conflicts_with = "detach",
        value_name = "SECONDS"
    )]
    pub wait: u64,
}

/// Subcommands under `wx messages downloads` for inspecting, saving or cancelling a bundle.
#[derive(Subcommand)]
pub(crate) enum DownloadsAction {
    /// Show the current status, progress and resolved items of a download bundle.
    Get {
        /// Download bundle ID printed by wx messages download --detach.
        id: String,
    },
    /// Save a ready download bundle to a new local file or directory.
    Save {
        /// Download bundle ID printed by wx messages download --detach.
        id: String,
        /// Save the downloaded file, archive or directory to this new path; existing paths are not overwritten.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,
        /// Output format for multi-item downloads: zip archive (default) or extracted directory.
        #[arg(long, default_value = "zip", value_parser = ["zip", "dir"], value_name = "FORMAT")]
        format: String,
    },
    /// Cancel an in-progress download bundle and release its ephemeral state.
    Cancel {
        /// Download bundle ID printed by wx messages download --detach.
        id: String,
    },
}

/// Runs `wx messages download`.
pub(crate) async fn run_download(r: &Remote, args: DownloadArgs) -> Result<Value> {
    let request = MessageDownloadRequest {
        message_ids: args.message_ids,
        source_thread_id: args.from,
        quality: Some(if args.standard {
            DownloadQuality::Standard
        } else {
            DownloadQuality::Original
        }),
        cached_only: args.cached_only.then_some(true),
    };
    let body = serde_json::to_value(&request)?;
    if args.dry_run {
        let raw = r.post(&r.path("downloads/preview")?, body).await?;
        let preview: MessageDownloadPreview = serde_json::from_value(raw)?;
        return Ok(serde_json::to_value(preview)?);
    }

    let raw = r.post(&r.path("downloads")?, body).await?;
    let mut bundle: MessageDownload = serde_json::from_value(raw)?;
    if args.detach {
        return Ok(serde_json::to_value(bundle)?);
    }

    bundle = wait_download_bundle(r, bundle, args.wait).await?;
    if bundle.state != DownloadBundleState::Ready {
        return Ok(serde_json::to_value(bundle)?);
    }
    let saved_path = save_ready_bundle(r, &bundle, args.output, &args.format).await?;
    let _ = r
        .request(
            reqwest::Method::DELETE,
            &r.path(&format!("downloads/{}", encode(&bundle.id)))?,
            None,
            None,
        )
        .await;
    let mut out = serde_json::to_value(&bundle)?;
    out["output"] = json!(saved_path);
    Ok(out)
}

/// Runs `wx messages downloads <get|save|cancel>`.
pub(crate) async fn run_downloads_action(r: &Remote, action: DownloadsAction) -> Result<Value> {
    match action {
        DownloadsAction::Get { id } => {
            let raw = r
                .get(&r.path(&format!("downloads/{}", encode(&id)))?)
                .await?;
            let bundle: MessageDownload = serde_json::from_value(raw)?;
            Ok(serde_json::to_value(bundle)?)
        }
        DownloadsAction::Cancel { id } => {
            let raw = r
                .request(
                    reqwest::Method::DELETE,
                    &r.path(&format!("downloads/{}", encode(&id)))?,
                    None,
                    None,
                )
                .await?;
            let bundle: MessageDownload = serde_json::from_value(raw)?;
            Ok(serde_json::to_value(bundle)?)
        }
        DownloadsAction::Save { id, output, format } => {
            let raw = r
                .get(&r.path(&format!("downloads/{}", encode(&id)))?)
                .await?;
            let bundle: MessageDownload = serde_json::from_value(raw)?;
            ensure!(
                bundle.state == DownloadBundleState::Ready,
                "download bundle is not ready (state: {:?})",
                bundle.state
            );
            let saved_path = save_ready_bundle(r, &bundle, output, &format).await?;
            let _ = r
                .request(
                    reqwest::Method::DELETE,
                    &r.path(&format!("downloads/{}", encode(&bundle.id)))?,
                    None,
                    None,
                )
                .await;
            let mut out = serde_json::to_value(&bundle)?;
            out["output"] = json!(saved_path);
            Ok(out)
        }
    }
}

async fn wait_download_bundle(
    r: &Remote,
    mut bundle: MessageDownload,
    wait_seconds: u64,
) -> Result<MessageDownload> {
    let deadline = Instant::now() + Duration::from_secs(wait_seconds);
    while bundle.state == DownloadBundleState::Preparing && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let raw = r
            .get(&r.path(&format!("downloads/{}", encode(&bundle.id)))?)
            .await?;
        bundle = serde_json::from_value(raw)?;
    }
    Ok(bundle)
}

async fn save_ready_bundle(
    r: &Remote,
    bundle: &MessageDownload,
    output: Option<PathBuf>,
    format: &str,
) -> Result<PathBuf> {
    let expected_bytes = bundle
        .content_bytes
        .context("ready download bundle missing contentBytes")?;
    let want_dir = format == "dir";
    let dest = resolve_destination_path(bundle, output, want_dir)?;
    ensure!(
        !dest.exists(),
        "output path already exists: {}",
        dest.display()
    );

    let response = r
        .response_with_timeout(
            reqwest::Method::GET,
            &r.path(&format!("downloads/{}/content", encode(&bundle.id)))?,
            None,
            None,
            Duration::from_secs(3600),
        )
        .await?;
    if response
        .content_length()
        .is_some_and(|n| n != expected_bytes)
    {
        bail!("download content length mismatch");
    }

    if want_dir && bundle.packaging == DownloadPackaging::Zip {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temp = stream_response_to_tempfile(parent, response, expected_bytes).await?;
        let zip_path = temp.path().to_path_buf();
        let dest_clone = dest.clone();
        tokio::task::spawn_blocking(move || extract_zip_file_to_new_dir(&zip_path, &dest_clone))
            .await
            .context("extract worker failed")??;
        return Ok(dest);
    }

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = stream_response_to_tempfile(parent, response, expected_bytes).await?;
    let final_file = if want_dir {
        std::fs::create_dir(&dest).context("cannot create output directory")?;
        dest.join(safe_leaf_name(&bundle.suggested_filename))
    } else {
        dest.clone()
    };
    let persist_dir = if want_dir { dest.as_path() } else { parent };
    if let Err(err) = temp.persist_noclobber(&final_file) {
        if want_dir {
            let _ = std::fs::remove_dir(&dest);
        }
        return Err(anyhow::anyhow!(
            "output already exists or cannot be installed: {}",
            err.error
        ));
    }
    wechat_platform::sync_dir(persist_dir)?;
    Ok(dest)
}

fn resolve_destination_path(
    bundle: &MessageDownload,
    output: Option<PathBuf>,
    want_dir: bool,
) -> Result<PathBuf> {
    if let Some(path) = output {
        return Ok(path);
    }
    let leaf = safe_leaf_name(&bundle.suggested_filename);
    if want_dir {
        let dir_name = if bundle.packaging == DownloadPackaging::Zip {
            leaf.strip_suffix(".zip").unwrap_or(&leaf)
        } else {
            Path::new(&leaf)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&leaf)
        };
        let dir_name = if dir_name.is_empty() {
            "wechat-download"
        } else {
            dir_name
        };
        Ok(PathBuf::from(dir_name))
    } else {
        Ok(PathBuf::from(leaf))
    }
}

fn safe_leaf_name(suggested: &str) -> String {
    Path::new(suggested)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains(['/', '\\', '\0']) && *n != "." && *n != "..")
        .unwrap_or("wechat-download.zip")
        .to_owned()
}

async fn stream_response_to_tempfile(
    parent: &Path,
    response: reqwest::Response,
    expected_bytes: u64,
) -> Result<tempfile::NamedTempFile> {
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-download-")?;
    let mut stream = response.bytes_stream();
    let mut received = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        received = received
            .checked_add(chunk.len() as u64)
            .context("download size overflow")?;
        ensure!(
            received <= expected_bytes,
            "download size exceeded expected bytes"
        );
        temp.write_all(&chunk)?;
    }
    ensure!(received == expected_bytes, "download stream ended early");
    temp.as_file().sync_all()?;
    Ok(temp)
}

#[cfg(test)]
#[path = "downloads_cli_tests.rs"]
mod tests;
