//! `wx favorites download`: download all attachments from one or more stored
//! favorites as a raw file, ZIP archive or extracted directory, driving the
//! per-item Favorites media routes and reusing `downloads_cli` / `media_cli`.
use super::super::*;
use super::media::{
    classify_item_kind, favorite_folder_name, favorite_item_filename, fetch_favorite,
    fetch_item_assets, select_favorite_copy, FavoriteDownloadItemKind, FavoriteDownloadItemState,
};
use clap::Args;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wechat_core::{
    downloads::zip_stream::dos_datetime, DownloadPackaging, DownloadQuality, Favorite,
    FavoriteDataItem, FavoriteDataType, FavoriteMediaTransferRequest, MediaAsset, MediaJob,
    MediaVariant,
};

#[path = "favorites_download_channels.rs"]
mod channels;
#[path = "favorites_download_report.rs"]
mod report;

use report::{
    assign_archive_paths, build_group_views, count_ready_items, failure_reason_for_empty,
    refresh_resolved_filenames, suggested_download_filename, summarize_groups,
    FavoriteDownloadPreview, FavoriteDownloadResult, FavoriteDownloadState,
};

const MAX_DOWNLOAD_WAIT_SECS: u64 = 3600;

/// Arguments for `wx favorites download`.
#[derive(Args)]
pub struct FavoriteDownloadArgs {
    /// One or more favorite IDs from wx favorites list.
    #[arg(required = true, value_name = "FAVORITE_ID")]
    pub favorite_ids: Vec<u32>,
    /// Prefer a smaller copy when offered (thumbnail or cover for pictures, videos, sights and Channels favorites); otherwise download the original.
    #[arg(long)]
    pub standard: bool,
    /// Use only copies the daemon has already saved; never start a transfer.
    #[arg(long)]
    pub cached_only: bool,
    /// Preview included files, kinds, advertised sizes and states without retrieving media or writing files.
    #[arg(long)]
    pub dry_run: bool,
    /// Output format for multi-item downloads: zip archive (default) or extracted directory.
    #[arg(long, default_value = "zip", value_parser = ["zip", "dir"], value_name = "FORMAT")]
    pub format: String,
    /// Save the downloaded file, archive or directory to this new path; existing paths are not overwritten.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// Seconds to wait for media retrieval before returning; work continues after the wait ends.
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    pub wait: u64,
}

struct PlannedFavoriteGroup {
    favorite: Favorite,
    folder: String,
    items: Vec<PlannedFavoriteItem>,
}

enum PlannedItemSource {
    Asset,
    Channels {
        thumb: bool,
        media_type: Option<String>,
        byte_length: Option<u64>,
        staged_temp: Option<tempfile::NamedTempFile>,
    },
}

struct PlannedFavoriteItem {
    data_item: Option<FavoriteDataItem>,
    data_id: String,
    kind: FavoriteDownloadItemKind,
    filename: String,
    archive_path: Option<String>,
    requested_variant: MediaVariant,
    asset: Option<MediaAsset>,
    state: FavoriteDownloadItemState,
    job_id: Option<String>,
    reason: Option<String>,
    is_thumbnail: bool,
    source: PlannedItemSource,
}

/// Runs `wx favorites download <FAVORITE_ID>...`.
pub async fn run_download(r: &Remote, args: FavoriteDownloadArgs) -> Result<Value> {
    if args.wait > MAX_DOWNLOAD_WAIT_SECS {
        return Err(outcome::failure(
            2,
            "invalid_configuration_or_input",
            &format!("wait must be at most {MAX_DOWNLOAD_WAIT_SECS} seconds"),
        ));
    }
    let favorite_ids = downloads_cli::deduplicate_ordered(&args.favorite_ids);
    let quality = if args.standard {
        DownloadQuality::Standard
    } else {
        DownloadQuality::Original
    };
    let want_dir = args.format == "dir";
    if !args.dry_run {
        if let Some(path) = &args.output {
            downloads_cli::check_output_noclobber(path)?;
        }
    }

    let mut groups = discover_favorites(r, &favorite_ids, quality, args.cached_only).await?;
    let total_items: usize = groups.iter().map(|g| g.items.len()).sum();
    let packaging = if total_items == 1 {
        DownloadPackaging::SingleFile
    } else {
        DownloadPackaging::Zip
    };
    assign_archive_paths(&mut groups, packaging);
    let suggested_filename = suggested_download_filename(&groups, packaging);

    if args.dry_run {
        let preview = FavoriteDownloadPreview {
            suggested_filename,
            packaging,
            quality,
            summary: summarize_groups(&groups),
            favorites: build_group_views(&groups),
        };
        return Ok(serde_json::to_value(preview)?);
    }

    let initial_dest = downloads_cli::resolve_output_path(
        &suggested_filename,
        packaging == DownloadPackaging::Zip,
        args.output.clone(),
        want_dir,
        "wechat-favorites",
    );
    downloads_cli::check_output_noclobber(&initial_dest)?;

    let wait_deadline = (args.wait > 0).then(|| Instant::now() + Duration::from_secs(args.wait));
    if let Some(early) = run_transfers_and_wait(r, &mut groups, wait_deadline).await? {
        return finalize_early_result(early, packaging, quality, suggested_filename, &groups);
    }
    let mut stage_dir = None;
    if let Some(early) = channels::stream_channels_items(
        r,
        &mut groups,
        &mut stage_dir,
        &initial_dest,
        wait_deadline,
    )
    .await?
    {
        return finalize_early_result(early, packaging, quality, suggested_filename, &groups);
    }

    refresh_resolved_filenames(&mut groups, packaging);
    let suggested_filename = suggested_download_filename(&groups, packaging);
    let dest = downloads_cli::resolve_output_path(
        &suggested_filename,
        packaging == DownloadPackaging::Zip,
        args.output,
        want_dir,
        "wechat-favorites",
    );
    if count_ready_items(&groups) == 0 {
        let result = FavoriteDownloadResult {
            state: FavoriteDownloadState::Failed,
            packaging,
            quality,
            suggested_filename,
            output: None,
            content_bytes: None,
            reason: Some(failure_reason_for_empty(&groups)),
            client_wait_expired: None,
            client_interrupted: None,
            summary: summarize_groups(&groups),
            favorites: build_group_views(&groups),
        };
        return Ok(serde_json::to_value(result)?);
    }
    downloads_cli::check_output_noclobber(&dest)?;

    let written_bytes =
        write_ready_output(r, &mut groups, stage_dir, packaging, want_dir, &dest).await?;
    let summary = summarize_groups(&groups);
    let has_unavailable = summary.skipped_items > 0 || summary.failed_items > 0;
    let state = if has_unavailable {
        FavoriteDownloadState::Partial
    } else {
        FavoriteDownloadState::Ready
    };
    let result = FavoriteDownloadResult {
        state,
        packaging,
        quality,
        suggested_filename,
        output: Some(dest),
        content_bytes: Some(written_bytes),
        reason: None,
        client_wait_expired: None,
        client_interrupted: None,
        summary,
        favorites: build_group_views(&groups),
    };
    Ok(serde_json::to_value(result)?)
}

enum EarlyStop {
    WaitExpired,
    Interrupted,
}

fn finalize_early_result(
    stop: EarlyStop,
    packaging: DownloadPackaging,
    quality: DownloadQuality,
    suggested_filename: String,
    groups: &[PlannedFavoriteGroup],
) -> Result<Value> {
    let (wait_expired, interrupted) = match stop {
        EarlyStop::WaitExpired => (Some(true), None),
        EarlyStop::Interrupted => {
            outcome::set_exit(130);
            (None, Some(true))
        }
    };
    let result = FavoriteDownloadResult {
        state: FavoriteDownloadState::Preparing,
        packaging,
        quality,
        suggested_filename,
        output: None,
        content_bytes: None,
        reason: None,
        client_wait_expired: wait_expired,
        client_interrupted: interrupted,
        summary: summarize_groups(groups),
        favorites: build_group_views(groups),
    };
    Ok(serde_json::to_value(result)?)
}

async fn discover_favorites(
    r: &Remote,
    favorite_ids: &[u32],
    quality: DownloadQuality,
    cached_only: bool,
) -> Result<Vec<PlannedFavoriteGroup>> {
    let mut used_folders = BTreeSet::new();
    let mut groups = Vec::with_capacity(favorite_ids.len());
    for &fav_id in favorite_ids {
        let favorite = fetch_favorite(r, fav_id).await?;
        let folder = favorite_folder_name(&favorite, &mut used_folders);
        let mut used_names = BTreeSet::new();
        let mut items = Vec::new();
        for data_item in &favorite.data_items {
            let Some(data_id) = data_item.data_id.as_deref() else {
                continue;
            };
            if data_item.data_type == FavoriteDataType::Text {
                continue;
            }
            let assets = fetch_item_assets(r, fav_id, data_id).await?;
            if assets.is_empty() {
                continue;
            }
            let selection = select_favorite_copy(&assets, quality, cached_only);
            let is_thumbnail = selection.requested_variant == MediaVariant::Thumbnail;
            let filename = favorite_item_filename(
                data_item,
                data_id,
                selection.asset.as_ref(),
                is_thumbnail,
                &mut used_names,
            );
            items.push(PlannedFavoriteItem {
                data_item: Some(data_item.clone()),
                data_id: data_id.to_owned(),
                kind: classify_item_kind(data_item),
                filename,
                archive_path: None,
                requested_variant: selection.requested_variant,
                asset: selection.asset,
                state: selection.state,
                job_id: None,
                reason: selection.reason,
                is_thumbnail,
                source: PlannedItemSource::Asset,
            });
        }
        if items.is_empty() {
            if let Some(channels_meta) = favorite.channels.as_ref() {
                items.push(channels::plan_channels_item(
                    &favorite,
                    channels_meta,
                    quality,
                    cached_only,
                    &mut used_names,
                ));
            }
        }
        groups.push(PlannedFavoriteGroup {
            favorite,
            folder,
            items,
        });
    }
    Ok(groups)
}

async fn run_transfers_and_wait(
    r: &Remote,
    groups: &mut [PlannedFavoriteGroup],
    wait_deadline: Option<Instant>,
) -> Result<Option<EarlyStop>> {
    let mut active: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (g_idx, group) in groups.iter_mut().enumerate() {
        let fav_id = group.favorite.summary.id;
        for (i_idx, item) in group.items.iter_mut().enumerate() {
            if item.state != FavoriteDownloadItemState::NeedsFetch
                || !matches!(item.source, PlannedItemSource::Asset)
            {
                continue;
            }
            let path = r.path(&format!(
                "favorites/{fav_id}/items/{}/media-transfers",
                encode(&item.data_id)
            ))?;
            let req = FavoriteMediaTransferRequest {
                asset_id: item.asset.as_ref().map(|a| a.id.clone()),
                quality: item.requested_variant,
            };
            match r.post(&path, serde_json::to_value(&req)?).await {
                Ok(raw) => {
                    let job: MediaJob =
                        serde_json::from_value(raw).context("invalid media job response")?;
                    apply_job_update(r, item, &job, &mut active, (g_idx, i_idx)).await?;
                }
                Err(err) => {
                    let described = outcome::describe(&err);
                    if matches!(described.exit, 3..=5) {
                        return Err(err);
                    }
                    mark_item_error(item, &described.code);
                }
            }
        }
    }

    if active.is_empty() {
        return Ok(None);
    }
    let Some(deadline) = wait_deadline else {
        return Ok(Some(EarlyStop::WaitExpired));
    };

    let mut ctrl_c = crate::ctrl_c::CtrlC::register()?;
    while !active.is_empty() {
        if ctrl_c.check()? {
            return Ok(Some(EarlyStop::Interrupted));
        }
        if Instant::now() >= deadline {
            return Ok(Some(EarlyStop::WaitExpired));
        }
        tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result?;
                return Ok(Some(EarlyStop::Interrupted));
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
        let job_ids: Vec<String> = active.keys().cloned().collect();
        for job_id in job_ids {
            if ctrl_c.check()? {
                return Ok(Some(EarlyStop::Interrupted));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(Some(EarlyStop::WaitExpired));
            }
            let path = r.path(&format!("media-jobs/{}", encode(&job_id)))?;
            let polled = tokio::select! {
                biased;
                result = &mut ctrl_c => {
                    result?;
                    return Ok(Some(EarlyStop::Interrupted));
                }
                res = tokio::time::timeout(remaining, r.get(&path)) => res,
            };
            let raw = match polled {
                Ok(res) => res?,
                Err(_) => return Ok(Some(EarlyStop::WaitExpired)),
            };
            let job: MediaJob =
                serde_json::from_value(raw).context("invalid media job response")?;
            if let Some(&(g_idx, i_idx)) = active.get(&job_id) {
                let item = &mut groups[g_idx].items[i_idx];
                tokio::select! {
                    biased;
                    result = &mut ctrl_c => {
                        result?;
                        return Ok(Some(EarlyStop::Interrupted));
                    }
                    res = apply_job_update(r, item, &job, &mut active, (g_idx, i_idx)) => res?,
                }
            }
        }
    }
    if ctrl_c.check()? {
        return Ok(Some(EarlyStop::Interrupted));
    }
    Ok(None)
}

async fn apply_job_update(
    r: &Remote,
    item: &mut PlannedFavoriteItem,
    job: &MediaJob,
    active: &mut BTreeMap<String, (usize, usize)>,
    coords: (usize, usize),
) -> Result<()> {
    item.job_id = Some(job.id.clone());
    match job.state.as_str() {
        "queued" => {
            item.state = FavoriteDownloadItemState::Queued;
            active.insert(job.id.clone(), coords);
        }
        "running" => {
            item.state = FavoriteDownloadItemState::Downloading;
            active.insert(job.id.clone(), coords);
        }
        "available" | "succeeded" | "completed" => {
            active.remove(&job.id);
            let asset_id = job
                .asset_id
                .as_deref()
                .or_else(|| item.asset.as_ref().map(|a| a.id.as_str()))
                .context("completed transfer asset missing")?;
            let raw = r
                .get(&r.path(&format!("media/{}", encode(asset_id)))?)
                .await?;
            let asset: MediaAsset =
                serde_json::from_value(raw).context("invalid media asset response")?;
            if asset.state == "available" {
                item.asset = Some(asset);
                item.state = FavoriteDownloadItemState::Ready;
                item.reason = None;
            } else {
                let code = asset
                    .reason
                    .clone()
                    .unwrap_or_else(|| "media_unavailable".into());
                item.asset = Some(asset);
                mark_item_error(item, &code);
            }
        }
        "expired" => {
            active.remove(&job.id);
            item.state = FavoriteDownloadItemState::Expired;
            item.reason = job.reason.clone().or_else(|| Some("media_expired".into()));
            item.archive_path = None;
        }
        "unsupported" => {
            active.remove(&job.id);
            item.state = FavoriteDownloadItemState::Unsupported;
            item.reason = job
                .reason
                .clone()
                .or_else(|| Some("unsupported_media".into()));
            item.archive_path = None;
        }
        "cancelled" => {
            active.remove(&job.id);
            item.state = FavoriteDownloadItemState::Cancelled;
            item.reason = job
                .reason
                .clone()
                .or_else(|| Some("media_cancelled".into()));
            item.archive_path = None;
        }
        _ => {
            active.remove(&job.id);
            let code = job
                .reason
                .clone()
                .unwrap_or_else(|| "media_transfer_failed".into());
            mark_item_error(item, &code);
        }
    }
    Ok(())
}

fn mark_item_error(item: &mut PlannedFavoriteItem, code: &str) {
    item.archive_path = None;
    item.reason = Some(code.to_owned());
    item.state = if code == "media_expired" {
        FavoriteDownloadItemState::Expired
    } else if code == "image_size_limit"
        || code == "moment_media_full_not_offered"
        || code == "moments_media_too_large"
        || code == "unsupported_simulator_operation"
        || code.starts_with("unsupported")
        || code.ends_with("_unsupported")
    {
        FavoriteDownloadItemState::Unsupported
    } else if code == "media_cancelled" {
        FavoriteDownloadItemState::Cancelled
    } else {
        FavoriteDownloadItemState::Failed
    };
}

async fn write_ready_output(
    r: &Remote,
    groups: &mut [PlannedFavoriteGroup],
    stage_dir: Option<tempfile::TempDir>,
    packaging: DownloadPackaging,
    want_dir: bool,
    dest: &Path,
) -> Result<u64> {
    downloads_cli::check_output_noclobber(dest)?;
    let stage_dir = match stage_dir {
        Some(existing) => existing,
        None => downloads_cli::create_staging_dir(dest)?,
    };
    let mut staged = Vec::new();
    for group in groups.iter_mut() {
        let ts = group
            .favorite
            .summary
            .created_at
            .unwrap_or(group.favorite.summary.updated_at);
        let mtime = dos_datetime(i64::from(ts));
        for item in &mut group.items {
            if item.state != FavoriteDownloadItemState::Ready {
                continue;
            }
            let archive_path = item
                .archive_path
                .as_deref()
                .unwrap_or(&item.filename)
                .to_owned();
            match &mut item.source {
                PlannedItemSource::Asset => {
                    let asset = item.asset.as_ref().context("ready asset missing")?;
                    let entry = downloads_cli::MediaOutputEntry {
                        folder: &group.folder,
                        filename: &item.filename,
                        archive_path: &archive_path,
                        mtime,
                        asset,
                    };
                    staged.push(
                        downloads_cli::stage_media_output_entry(r, &entry, stage_dir.path())
                            .await?,
                    );
                }
                PlannedItemSource::Channels {
                    byte_length,
                    staged_temp,
                    ..
                } => {
                    let temp = staged_temp
                        .take()
                        .context("ready channels media tempfile missing")?;
                    staged.push(downloads_cli::StagedOutputEntry {
                        folder: group.folder.clone(),
                        filename: item.filename.clone(),
                        archive_path,
                        mtime,
                        byte_length: byte_length.unwrap_or(0),
                        temp,
                    });
                }
            }
        }
    }
    let written =
        downloads_cli::write_staged_entries_output(staged, packaging, want_dir, dest).await?;
    drop(stage_dir);
    Ok(written)
}

#[cfg(test)]
#[path = "favorites_media_cli_tests.rs"]
mod tests;
