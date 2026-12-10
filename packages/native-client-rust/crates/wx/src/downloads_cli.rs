//! CLI commands and streaming output writers for multi-select message downloads.
use super::{client_actions, encode, media_cli, Remote};
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use wechat_core::{
    downloads::{
        extract_zip_file_to_new_dir,
        zip_stream::{compute_stream_crc32, ZipArchiveStream, ZipEntryData, ZipEntrySpec},
    },
    DownloadBundleState, DownloadPackaging, DownloadQuality, MediaAsset, MessageDownload,
    MessageDownloadPreview, MessageDownloadRequest,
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
    let initial: MessageDownload = serde_json::from_value(raw)?;
    if args.detach {
        return Ok(serde_json::to_value(initial)?);
    }

    let mut waited = client_actions::wait_resource(
        r,
        serde_json::to_value(&initial)?,
        crate::wait::Polled::Download,
        args.wait,
    )
    .await?;
    let bundle: MessageDownload = serde_json::from_value(waited.clone())?;
    if bundle.state != DownloadBundleState::Ready {
        if bundle.state == DownloadBundleState::Preparing && waited["clientInterrupted"] != true {
            waited["clientWaitExpired"] = json!(true);
        }
        return Ok(waited);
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
    let is_zip = bundle.packaging == DownloadPackaging::Zip;
    let dest = resolve_output_path(
        &bundle.suggested_filename,
        is_zip,
        output,
        want_dir,
        "wechat-download",
    );
    check_output_noclobber(&dest)?;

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

    let parent = parent_dir(&dest);
    if want_dir && is_zip {
        let temp = stream_response_to_tempfile(parent, response, expected_bytes).await?;
        let zip_path = temp.path().to_path_buf();
        let dest_clone = dest.clone();
        tokio::task::spawn_blocking(move || extract_zip_file_to_new_dir(&zip_path, &dest_clone))
            .await
            .context("extract worker failed")??;
        return Ok(dest);
    }

    let temp = stream_response_to_tempfile(parent, response, expected_bytes).await?;
    let final_file = if want_dir {
        std::fs::create_dir(&dest).context("cannot create output directory")?;
        dest.join(safe_leaf_name(
            &bundle.suggested_filename,
            "wechat-download.zip",
        ))
    } else {
        dest.clone()
    };
    let persist_dir = if want_dir { dest.as_path() } else { parent };
    if let Err(err) = persist_tempfile_noclobber(temp, &final_file, persist_dir) {
        if want_dir {
            let _ = std::fs::remove_dir(&dest);
        }
        return Err(err);
    }
    Ok(dest)
}

/// Refuses to overwrite an existing output file or directory.
pub(crate) fn check_output_noclobber(dest: &Path) -> Result<()> {
    ensure!(
        !dest.exists(),
        "output path already exists: {}",
        dest.display()
    );
    Ok(())
}

/// Parent directory for a destination path, defaulting to `.` when bare.
pub(crate) fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Resolves the output path for a raw file, ZIP archive, or extracted directory.
pub(crate) fn resolve_output_path(
    suggested_filename: &str,
    is_zip: bool,
    output: Option<PathBuf>,
    want_dir: bool,
    default_dir_fallback: &str,
) -> PathBuf {
    if let Some(path) = output {
        return path;
    }
    let fallback_leaf = if is_zip {
        format!("{default_dir_fallback}.zip")
    } else {
        default_dir_fallback.to_owned()
    };
    let leaf = safe_leaf_name(suggested_filename, &fallback_leaf);
    if want_dir {
        let dir_name = if is_zip {
            leaf.strip_suffix(".zip").unwrap_or(&leaf)
        } else {
            Path::new(&leaf)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&leaf)
        };
        let dir_name = if dir_name.is_empty() {
            default_dir_fallback
        } else {
            dir_name
        };
        PathBuf::from(dir_name)
    } else {
        PathBuf::from(leaf)
    }
}

/// Extracts a safe single filename component from a suggested filename.
pub(crate) fn safe_leaf_name(suggested: &str, fallback: &str) -> String {
    Path::new(suggested)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains(['/', '\\', '\0']) && *n != "." && *n != "..")
        .unwrap_or(fallback)
        .to_owned()
}

/// Atomically installs a private tempfile at `final_file` without overwriting,
/// then fsyncs `sync_dir`.
pub(crate) fn persist_tempfile_noclobber(
    temp: tempfile::NamedTempFile,
    final_file: &Path,
    sync_dir: &Path,
) -> Result<()> {
    temp.persist_noclobber(final_file).map_err(|err| {
        anyhow::anyhow!(
            "output already exists or cannot be installed: {}",
            err.error
        )
    })?;
    wechat_platform::sync_dir(sync_dir)?;
    Ok(())
}

/// Streams a `ZipArchiveStream` directly to disk at `dest` via a private tempfile
/// with no-clobber install, never buffering the whole archive in memory.
pub(crate) fn write_zip_stream_noclobber(dest: &Path, specs: Vec<ZipEntrySpec>) -> Result<u64> {
    check_output_noclobber(dest)?;
    let parent = parent_dir(dest);
    let mut stream = ZipArchiveStream::new(specs)?;
    let expected = stream.total_bytes();
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-download-")?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        temp.write_all(&buf[..n])?;
        written = written
            .checked_add(n as u64)
            .context("archive size overflow")?;
    }
    ensure!(written == expected, "archive stream ended early");
    temp.as_file().sync_all()?;
    persist_tempfile_noclobber(temp, dest, parent)?;
    Ok(written)
}

/// Sanitizes a title or author label for use inside a multi-item folder name.
pub(crate) fn clean_folder_label(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|ch| {
            if ch == '/' || ch == '\\' || ch.is_control() {
                '-'
            } else {
                ch
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(['.', ' ', '-']);
    if trimmed.len() <= 60 {
        return trimmed.to_owned();
    }
    let mut end = 60;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].trim_matches(['.', ' ', '-']).to_owned()
}

/// Deduplicates IDs while preserving the first-seen order.
pub(crate) fn deduplicate_ordered<T: Eq + Ord + Clone>(ids: &[T]) -> Vec<T> {
    let mut seen = BTreeSet::new();
    ids.iter()
        .filter(|id| seen.insert((*id).clone()))
        .cloned()
        .collect()
}

/// Returns the shared failure reason when every skipped/failed item failed for
/// the same reason, or `"no_downloadable_items"` otherwise.
pub(crate) fn single_failure_reason<'a>(reasons: impl Iterator<Item = &'a str>) -> String {
    let unique: BTreeSet<&str> = reasons.collect();
    if unique.len() == 1 {
        return (*unique.iter().next().unwrap()).to_owned();
    }
    "no_downloadable_items".into()
}

/// Strips parameters such as `; charset=...` from an HTTP `Content-Type` header.
pub(crate) fn strip_mime_params(content_type: &str) -> Option<&str> {
    let base = content_type.split(';').next()?.trim();
    (!base.is_empty()).then_some(base)
}

/// Creates a private staging directory in `parent_dir(dest)` so staged files sit
/// on the same filesystem as `dest` for atomic no-clobber install.
pub(crate) fn create_staging_dir(dest: &Path) -> Result<tempfile::TempDir> {
    let parent = parent_dir(dest);
    tempfile::Builder::new()
        .prefix(".wx-download-stage-")
        .tempdir_in(parent)
        .context("cannot create download staging directory")
}

/// One already-streamed private temporary file ready to persist into a raw file,
/// directory tree, or streaming ZIP archive.
pub(crate) struct StagedOutputEntry {
    pub folder: String,
    pub filename: String,
    pub archive_path: String,
    pub mtime: (u16, u16),
    pub byte_length: u64,
    pub temp: tempfile::NamedTempFile,
}

/// One verified media asset ready to stream into a raw file, directory, or ZIP archive.
pub(crate) struct MediaOutputEntry<'a> {
    pub folder: &'a str,
    pub filename: &'a str,
    pub archive_path: &'a str,
    pub mtime: (u16, u16),
    pub asset: &'a MediaAsset,
}

/// Streams one verified `/media/{assetId}/content` response into a private
/// tempfile under `stage_dir`, ready for [`write_staged_entries_output`].
pub(crate) async fn stage_media_output_entry(
    r: &Remote,
    entry: &MediaOutputEntry<'_>,
    stage_dir: &Path,
) -> Result<StagedOutputEntry> {
    let response = fetch_asset_content(r, &entry.asset.id).await?;
    let limit = media_cli::media_output_limit_for_kind(entry.asset.kind);
    let (temp, size) = media_cli::stream_asset_to_tempfile(
        stage_dir,
        response,
        limit,
        entry.asset.byte_length,
        entry.asset.sha256.as_deref(),
    )
    .await?;
    Ok(StagedOutputEntry {
        folder: entry.folder.to_owned(),
        filename: entry.filename.to_owned(),
        archive_path: entry.archive_path.to_owned(),
        mtime: entry.mtime,
        byte_length: size,
        temp,
    })
}

/// Streams verified `/media/{assetId}/content` responses into a raw file,
/// per-folder directory tree, or streaming ZIP archive with no-clobber install.
pub(crate) async fn write_media_entries_output(
    r: &Remote,
    entries: &[MediaOutputEntry<'_>],
    packaging: DownloadPackaging,
    want_dir: bool,
    dest: &Path,
) -> Result<u64> {
    check_output_noclobber(dest)?;
    let stage_dir = create_staging_dir(dest)?;
    let mut staged = Vec::with_capacity(entries.len());
    for entry in entries {
        staged.push(stage_media_output_entry(r, entry, stage_dir.path()).await?);
    }
    let written = write_staged_entries_output(staged, packaging, want_dir, dest).await?;
    drop(stage_dir);
    Ok(written)
}

/// Persists already-streamed private tempfiles into a raw file, per-folder
/// directory tree, or streaming ZIP archive with no-clobber install.
pub(crate) async fn write_staged_entries_output(
    staged: Vec<StagedOutputEntry>,
    packaging: DownloadPackaging,
    want_dir: bool,
    dest: &Path,
) -> Result<u64> {
    if packaging == DownloadPackaging::SingleFile {
        let entry = staged
            .into_iter()
            .next()
            .context("ready download item missing")?;
        return write_single_staged_entry(entry, want_dir, dest);
    }
    if want_dir {
        write_directory_staged_entries(staged, dest)
    } else {
        write_zip_staged_entries(staged, dest).await
    }
}

async fn fetch_asset_content(r: &Remote, asset_id: &str) -> Result<reqwest::Response> {
    r.response_with_timeout(
        reqwest::Method::GET,
        &r.path(&format!("media/{}/content", encode(asset_id)))?,
        None,
        None,
        Duration::from_secs(3600),
    )
    .await
}

fn write_single_staged_entry(entry: StagedOutputEntry, want_dir: bool, dest: &Path) -> Result<u64> {
    check_output_noclobber(dest)?;
    let parent = parent_dir(dest);
    let final_file = if want_dir {
        std::fs::create_dir(dest).context("cannot create output directory")?;
        dest.join(safe_leaf_name(&entry.filename, "wechat-download"))
    } else {
        dest.to_path_buf()
    };
    let sync_dir = if want_dir { dest } else { parent };
    if let Err(err) = persist_tempfile_noclobber(entry.temp, &final_file, sync_dir) {
        if want_dir {
            let _ = std::fs::remove_dir(dest);
        }
        return Err(err);
    }
    Ok(entry.byte_length)
}

fn write_directory_staged_entries(staged: Vec<StagedOutputEntry>, dest: &Path) -> Result<u64> {
    check_output_noclobber(dest)?;
    std::fs::create_dir(dest).context("cannot create output directory")?;
    let mut total = 0u64;
    let write_res: Result<()> = (|| {
        for entry in staged {
            let folder = safe_leaf_name(&entry.folder, "item");
            let filename = safe_leaf_name(&entry.filename, "wechat-download");
            let folder_path = dest.join(folder);
            std::fs::create_dir_all(&folder_path)?;
            let target = folder_path.join(filename);
            persist_tempfile_noclobber(entry.temp, &target, &folder_path)?;
            total = total.saturating_add(entry.byte_length);
        }
        wechat_platform::sync_dir(parent_dir(dest))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_dir_all(dest);
        return Err(err);
    }
    Ok(total)
}

async fn write_zip_staged_entries(staged: Vec<StagedOutputEntry>, dest: &Path) -> Result<u64> {
    check_output_noclobber(dest)?;
    let dest_owned = dest.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<u64> {
        let mut specs = Vec::with_capacity(staged.len());
        for entry in &staged {
            let file = std::fs::File::open(entry.temp.path())?;
            let crc32 = compute_stream_crc32(file, entry.byte_length)?;
            let path = entry.temp.path().to_path_buf();
            specs.push(ZipEntrySpec {
                name: entry.archive_path.clone(),
                mtime: entry.mtime,
                data: ZipEntryData::Stream {
                    byte_length: entry.byte_length,
                    crc32,
                    opener: Box::new(move || Ok(Box::new(std::fs::File::open(&path)?))),
                },
            });
        }
        let bytes = write_zip_stream_noclobber(&dest_owned, specs)?;
        drop(staged);
        Ok(bytes)
    })
    .await
    .context("archive worker failed")?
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
