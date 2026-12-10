//! `wx favorites download`: download all attachments from one or more stored
//! favorites as a raw file, ZIP archive or extracted directory, driving the
//! per-item Favorites media routes and reusing `downloads_cli` / `media_cli`.
use super::super::*;
use super::media::{
    channels_item_filename, classify_item_kind, favorite_folder_name, favorite_item_filename,
    fetch_favorite, fetch_favorite_channels_media_to_tempfile, fetch_item_assets,
    select_favorite_copy, FavoriteDownloadItemKind, FavoriteDownloadItemState,
};
use clap::Args;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wechat_core::{
    downloads::zip_stream::dos_datetime, DownloadPackaging, DownloadQuality, Favorite,
    FavoriteDataItem, FavoriteDataType, FavoriteMediaTransferRequest, FavoriteType, MediaAsset,
    MediaJob, MediaVariant,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum FavoriteDownloadState {
    Preparing,
    Ready,
    Partial,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDownloadSummary {
    total_items: u32,
    included_items: u32,
    skipped_items: u32,
    failed_items: u32,
    cached_bytes: u64,
    fetch_bytes: u64,
    unknown_size_count: u32,
    fetch_count: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDownloadItemView {
    data_id: String,
    kind: FavoriteDownloadItemKind,
    filename: String,
    archive_path: Option<String>,
    requested_variant: MediaVariant,
    resolved_variant: Option<MediaVariant>,
    state: FavoriteDownloadItemState,
    advertised_bytes: Option<u64>,
    actual_bytes: Option<u64>,
    asset_id: Option<String>,
    job_id: Option<String>,
    reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDownloadGroupView {
    favorite_id: u32,
    #[serde(rename = "type")]
    favorite_type: FavoriteType,
    title: Option<String>,
    folder: String,
    items: Vec<FavoriteDownloadItemView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDownloadPreview {
    suggested_filename: String,
    packaging: DownloadPackaging,
    quality: DownloadQuality,
    summary: FavoriteDownloadSummary,
    favorites: Vec<FavoriteDownloadGroupView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteDownloadResult {
    state: FavoriteDownloadState,
    packaging: DownloadPackaging,
    quality: DownloadQuality,
    suggested_filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_wait_expired: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_interrupted: Option<bool>,
    summary: FavoriteDownloadSummary,
    favorites: Vec<FavoriteDownloadGroupView>,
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

    if let Some(early) = run_transfers_and_wait(r, &mut groups, args.wait).await? {
        return finalize_early_result(early, packaging, quality, suggested_filename, &groups);
    }
    let mut stage_dir = None;
    if let Some(early) =
        stream_channels_items(r, &mut groups, &mut stage_dir, &initial_dest).await?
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
            if let Some(channels) = favorite.channels.as_ref() {
                items.push(plan_channels_item(
                    &favorite,
                    channels,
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

fn plan_channels_item(
    favorite: &Favorite,
    channels: &wechat_core::FavoriteChannels,
    quality: DownloadQuality,
    cached_only: bool,
    used_names: &mut BTreeSet<String>,
) -> PlannedFavoriteItem {
    let choice = match quality {
        DownloadQuality::Standard => {
            if channels.has_cover {
                Some(true)
            } else if channels.playable {
                Some(false)
            } else {
                None
            }
        }
        DownloadQuality::Original => {
            if channels.playable {
                Some(false)
            } else if channels.has_cover {
                Some(true)
            } else {
                None
            }
        }
    };
    let (thumb, state, reason) = match choice {
        Some(thumb) if cached_only => (
            thumb,
            FavoriteDownloadItemState::NotCached,
            Some("media_not_cached".into()),
        ),
        Some(thumb) => (thumb, FavoriteDownloadItemState::NeedsFetch, None),
        None => (
            false,
            FavoriteDownloadItemState::Unsupported,
            Some("moment_media_full_not_offered".into()),
        ),
    };
    let requested_variant = if thumb {
        MediaVariant::Thumbnail
    } else {
        MediaVariant::Original
    };
    let kind = if thumb {
        FavoriteDownloadItemKind::Image
    } else {
        FavoriteDownloadItemKind::Video
    };
    let filename = channels_item_filename(favorite, Some(channels), thumb, None, used_names);
    PlannedFavoriteItem {
        data_item: None,
        data_id: "channels".to_owned(),
        kind,
        filename,
        archive_path: None,
        requested_variant,
        asset: None,
        state,
        job_id: None,
        reason,
        is_thumbnail: thumb,
        source: PlannedItemSource::Channels {
            thumb,
            media_type: None,
            byte_length: None,
            staged_temp: None,
        },
    }
}

async fn run_transfers_and_wait(
    r: &Remote,
    groups: &mut [PlannedFavoriteGroup],
    wait_secs: u64,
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
    if wait_secs == 0 {
        return Ok(Some(EarlyStop::WaitExpired));
    }

    let mut ctrl_c = crate::ctrl_c::CtrlC::register()?;
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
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

async fn stream_channels_items(
    r: &Remote,
    groups: &mut [PlannedFavoriteGroup],
    stage_dir: &mut Option<tempfile::TempDir>,
    dest: &Path,
) -> Result<Option<EarlyStop>> {
    let has_channels = groups.iter().any(|g| {
        g.items.iter().any(|i| {
            i.state == FavoriteDownloadItemState::NeedsFetch
                && matches!(i.source, PlannedItemSource::Channels { .. })
        })
    });
    if !has_channels {
        return Ok(None);
    }
    let dir = match stage_dir {
        Some(existing) => existing,
        None => stage_dir.insert(downloads_cli::create_staging_dir(dest)?),
    };
    let mut ctrl_c = crate::ctrl_c::CtrlC::register()?;
    for group in groups.iter_mut() {
        let fav_id = group.favorite.summary.id;
        for item in &mut group.items {
            if ctrl_c.check()? {
                return Ok(Some(EarlyStop::Interrupted));
            }
            if item.state != FavoriteDownloadItemState::NeedsFetch {
                continue;
            }
            let PlannedItemSource::Channels { thumb, .. } = item.source else {
                continue;
            };
            let fetched = tokio::select! {
                biased;
                result = &mut ctrl_c => {
                    result?;
                    return Ok(Some(EarlyStop::Interrupted));
                }
                res = fetch_favorite_channels_media_to_tempfile(r, fav_id, thumb, dir.path()) => res,
            };
            match fetched {
                Ok(streamed) => {
                    if let PlannedItemSource::Channels {
                        media_type,
                        byte_length,
                        staged_temp,
                        ..
                    } = &mut item.source
                    {
                        *media_type =
                            (!streamed.media_type.is_empty()).then_some(streamed.media_type);
                        *byte_length = Some(streamed.byte_length);
                        *staged_temp = Some(streamed.temp);
                    }
                    item.state = FavoriteDownloadItemState::Ready;
                    item.reason = None;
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
    if ctrl_c.check()? {
        return Ok(Some(EarlyStop::Interrupted));
    }
    Ok(None)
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

fn assign_archive_paths(groups: &mut [PlannedFavoriteGroup], packaging: DownloadPackaging) {
    for group in groups {
        for item in &mut group.items {
            if matches!(
                item.state,
                FavoriteDownloadItemState::Ready
                    | FavoriteDownloadItemState::NeedsFetch
                    | FavoriteDownloadItemState::Queued
                    | FavoriteDownloadItemState::Downloading
            ) {
                item.archive_path = Some(if packaging == DownloadPackaging::SingleFile {
                    item.filename.clone()
                } else {
                    format!("{}/{}", group.folder, item.filename)
                });
            } else {
                item.archive_path = None;
            }
        }
    }
}

fn refresh_resolved_filenames(groups: &mut [PlannedFavoriteGroup], packaging: DownloadPackaging) {
    for group in groups {
        let mut used = BTreeSet::new();
        for item in &mut group.items {
            if item.state != FavoriteDownloadItemState::Ready {
                item.archive_path = None;
                continue;
            }
            match &item.source {
                PlannedItemSource::Asset => {
                    if let Some(data_item) = item.data_item.as_ref() {
                        item.filename = favorite_item_filename(
                            data_item,
                            &item.data_id,
                            item.asset.as_ref(),
                            item.is_thumbnail,
                            &mut used,
                        );
                    }
                }
                PlannedItemSource::Channels {
                    thumb, media_type, ..
                } => {
                    item.filename = channels_item_filename(
                        &group.favorite,
                        group.favorite.channels.as_ref(),
                        *thumb,
                        media_type.as_deref(),
                        &mut used,
                    );
                }
            }
            item.archive_path = Some(if packaging == DownloadPackaging::SingleFile {
                item.filename.clone()
            } else {
                format!("{}/{}", group.folder, item.filename)
            });
        }
    }
}

fn suggested_download_filename(
    groups: &[PlannedFavoriteGroup],
    packaging: DownloadPackaging,
) -> String {
    if packaging == DownloadPackaging::SingleFile {
        if let Some(item) = groups.iter().flat_map(|g| g.items.iter()).next() {
            return item.filename.clone();
        }
    }
    let date = chrono::Utc::now().format("%Y-%m-%d");
    if groups.len() == 1 {
        format!(
            "wechat-favorite-{}-{date}.zip",
            groups[0].favorite.summary.id
        )
    } else {
        format!("wechat-favorites-{date}.zip")
    }
}

fn count_ready_items(groups: &[PlannedFavoriteGroup]) -> usize {
    groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter(|i| i.state == FavoriteDownloadItemState::Ready)
        .count()
}

fn failure_reason_for_empty(groups: &[PlannedFavoriteGroup]) -> String {
    downloads_cli::single_failure_reason(
        groups
            .iter()
            .flat_map(|g| g.items.iter())
            .filter_map(|i| i.reason.as_deref()),
    )
}

fn summarize_groups(groups: &[PlannedFavoriteGroup]) -> FavoriteDownloadSummary {
    let mut summary = FavoriteDownloadSummary::default();
    for item in groups.iter().flat_map(|g| g.items.iter()) {
        summary.total_items += 1;
        let known_bytes = match &item.source {
            PlannedItemSource::Asset => item
                .asset
                .as_ref()
                .and_then(|a| a.byte_length.or(a.advertised_byte_length))
                .or_else(|| item.data_item.as_ref().and_then(|d| d.size)),
            PlannedItemSource::Channels { byte_length, .. } => *byte_length,
        };
        match item.state {
            FavoriteDownloadItemState::Ready => {
                summary.included_items += 1;
                match known_bytes {
                    Some(b) => summary.cached_bytes = summary.cached_bytes.saturating_add(b),
                    None => summary.unknown_size_count += 1,
                }
            }
            FavoriteDownloadItemState::NeedsFetch
            | FavoriteDownloadItemState::Queued
            | FavoriteDownloadItemState::Downloading => {
                summary.included_items += 1;
                summary.fetch_count += 1;
                match known_bytes {
                    Some(b) => summary.fetch_bytes = summary.fetch_bytes.saturating_add(b),
                    None => summary.unknown_size_count += 1,
                }
            }
            FavoriteDownloadItemState::Expired
            | FavoriteDownloadItemState::Unsupported
            | FavoriteDownloadItemState::NotCached
            | FavoriteDownloadItemState::Cancelled => {
                summary.skipped_items += 1;
            }
            FavoriteDownloadItemState::Failed => {
                summary.failed_items += 1;
            }
        }
    }
    summary
}

fn build_group_views(groups: &[PlannedFavoriteGroup]) -> Vec<FavoriteDownloadGroupView> {
    groups
        .iter()
        .map(|group| FavoriteDownloadGroupView {
            favorite_id: group.favorite.summary.id,
            favorite_type: group.favorite.summary.favorite_type,
            title: group.favorite.summary.title.clone(),
            folder: group.folder.clone(),
            items: group
                .items
                .iter()
                .map(|item| {
                    let is_active = matches!(
                        item.state,
                        FavoriteDownloadItemState::Ready
                            | FavoriteDownloadItemState::NeedsFetch
                            | FavoriteDownloadItemState::Queued
                            | FavoriteDownloadItemState::Downloading
                    );
                    let (advertised_bytes, actual_bytes, resolved_variant) = match &item.source {
                        PlannedItemSource::Asset => {
                            let advertised = item
                                .asset
                                .as_ref()
                                .and_then(|a| a.advertised_byte_length.or(a.byte_length))
                                .or_else(|| item.data_item.as_ref().and_then(|d| d.size));
                            let actual = item.asset.as_ref().and_then(|a| a.byte_length);
                            let resolved = item
                                .asset
                                .as_ref()
                                .and_then(|a| a.actual_variant.or(Some(a.variant)))
                                .filter(|_| is_active);
                            (advertised, actual, resolved)
                        }
                        PlannedItemSource::Channels { byte_length, .. } => (
                            *byte_length,
                            *byte_length,
                            is_active.then_some(item.requested_variant),
                        ),
                    };
                    FavoriteDownloadItemView {
                        data_id: item.data_id.clone(),
                        kind: item.kind,
                        filename: item.filename.clone(),
                        archive_path: item.archive_path.clone(),
                        requested_variant: item.requested_variant,
                        resolved_variant,
                        state: item.state,
                        advertised_bytes,
                        actual_bytes,
                        asset_id: item.asset.as_ref().map(|a| a.id.clone()),
                        job_id: item.job_id.clone(),
                        reason: item.reason.clone(),
                    }
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
#[path = "favorites_media_cli_tests.rs"]
mod tests;
