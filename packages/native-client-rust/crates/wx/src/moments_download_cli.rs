//! `wx moments download`: download all photos or videos from one or more Moments
//! posts as a raw file, ZIP archive or extracted directory, driving the existing
//! Moments read and media routes and reusing `downloads_cli` and `moments_cli`.
use super::super::*;
use super::fetch_moment_media_to_tempfile;
use clap::Args;
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use wechat_core::{
    downloads::{
        deduplicate_name, extension_for_mime, sanitize_filename, zip_stream::dos_datetime,
    },
    DownloadItemKind, DownloadPackaging, Moment, MomentKind, MomentMediaItem, MomentMediaKind,
};

/// Arguments for `wx moments download`.
#[derive(Args)]
pub struct MomentDownloadArgs {
    /// One or more post IDs from wx moments list.
    #[arg(required = true, value_name = "ID")]
    pub ids: Vec<String>,
    /// Save thumbnails (or video covers) instead of full photos and videos.
    #[arg(long)]
    pub thumb: bool,
    /// Preview included posts, media items and planned paths without downloading media or writing files.
    #[arg(long)]
    pub dry_run: bool,
    /// Output format for multi-item downloads: zip archive (default) or extracted directory.
    #[arg(long, default_value = "zip", value_parser = ["zip", "dir"], value_name = "FORMAT")]
    pub format: String,
    /// Save the downloaded file, archive or directory to this new path; existing paths are not overwritten.
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MomentDownloadState {
    Ready,
    Partial,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MomentDownloadVariant {
    Full,
    Thumb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MomentDownloadItemState {
    Pending,
    Ready,
    Unsupported,
    Unavailable,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct MomentDownloadSummary {
    total_posts: u32,
    total_items: u32,
    included_items: u32,
    skipped_items: u32,
    failed_items: u32,
    downloaded_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MomentDownloadItemView {
    index: u32,
    kind: MomentMediaKind,
    filename: String,
    archive_path: Option<String>,
    variant: MomentDownloadVariant,
    state: MomentDownloadItemState,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    byte_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MomentDownloadGroupView {
    id: String,
    kind: MomentKind,
    author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    author_name: Option<String>,
    folder: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
    items: Vec<MomentDownloadItemView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MomentDownloadPreview {
    suggested_filename: String,
    packaging: DownloadPackaging,
    variant: MomentDownloadVariant,
    summary: MomentDownloadSummary,
    moments: Vec<MomentDownloadGroupView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MomentDownloadResult {
    state: MomentDownloadState,
    packaging: DownloadPackaging,
    variant: MomentDownloadVariant,
    suggested_filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_interrupted: Option<bool>,
    summary: MomentDownloadSummary,
    moments: Vec<MomentDownloadGroupView>,
}

struct PlannedMomentGroup {
    moment: Moment,
    folder: String,
    items: Vec<PlannedMomentItem>,
}

struct PlannedMomentItem {
    media: MomentMediaItem,
    filename: String,
    archive_path: Option<String>,
    variant: MomentDownloadVariant,
    state: MomentDownloadItemState,
    media_type: Option<String>,
    byte_length: Option<u64>,
    reason: Option<String>,
    staged_temp: Option<tempfile::NamedTempFile>,
}

/// Runs `wx moments download <ID>...`.
pub async fn run_download(r: &Remote, args: MomentDownloadArgs) -> Result<Value> {
    let ids = downloads_cli::deduplicate_ordered(&args.ids);
    let variant = if args.thumb {
        MomentDownloadVariant::Thumb
    } else {
        MomentDownloadVariant::Full
    };
    let want_dir = args.format == "dir";
    if !args.dry_run {
        if let Some(path) = &args.output {
            downloads_cli::check_output_noclobber(path)?;
        }
    }

    let mut groups = discover_moments(r, &ids, variant).await?;
    let total_items: usize = groups.iter().map(|g| g.items.len()).sum();
    let packaging = if total_items == 1 {
        DownloadPackaging::SingleFile
    } else {
        DownloadPackaging::Zip
    };
    assign_archive_paths(&mut groups, packaging);
    let suggested_filename = suggested_download_filename(&groups, packaging);

    if args.dry_run {
        let preview = MomentDownloadPreview {
            suggested_filename,
            packaging,
            variant,
            summary: summarize_groups(&groups),
            moments: build_group_views(&groups),
        };
        return Ok(serde_json::to_value(preview)?);
    }

    let initial_dest = downloads_cli::resolve_output_path(
        &suggested_filename,
        packaging == DownloadPackaging::Zip,
        args.output.clone(),
        want_dir,
        "wechat-moments",
    );
    downloads_cli::check_output_noclobber(&initial_dest)?;

    if count_pending_items(&groups) == 0 {
        return finalize_empty_result(packaging, variant, suggested_filename, &groups);
    }

    let stage_dir = downloads_cli::create_staging_dir(&initial_dest)?;
    let interrupted = download_planned_items(r, &mut groups, args.thumb, stage_dir.path()).await?;
    if interrupted {
        for group in &mut groups {
            for item in &mut group.items {
                item.staged_temp = None;
            }
        }
        drop(stage_dir);
        outcome::set_exit(130);
        let result = MomentDownloadResult {
            state: MomentDownloadState::Cancelled,
            packaging,
            variant,
            suggested_filename,
            output: None,
            content_bytes: None,
            reason: None,
            client_interrupted: Some(true),
            summary: summarize_groups(&groups),
            moments: build_group_views(&groups),
        };
        return Ok(serde_json::to_value(result)?);
    }

    refresh_resolved_filenames(&mut groups, args.thumb, packaging);
    let suggested_filename = suggested_download_filename(&groups, packaging);
    let dest = downloads_cli::resolve_output_path(
        &suggested_filename,
        packaging == DownloadPackaging::Zip,
        args.output,
        want_dir,
        "wechat-moments",
    );
    if count_ready_items(&groups) == 0 {
        drop(stage_dir);
        return finalize_empty_result(packaging, variant, suggested_filename, &groups);
    }
    downloads_cli::check_output_noclobber(&dest)?;

    let staged = take_staged_entries(&mut groups)?;
    let written_bytes =
        downloads_cli::write_staged_entries_output(staged, packaging, want_dir, &dest).await?;
    drop(stage_dir);

    let summary = summarize_groups(&groups);
    let has_unavailable = summary.skipped_items > 0
        || summary.failed_items > 0
        || groups.iter().any(|g| g.moment.deleted);
    let state = if has_unavailable {
        MomentDownloadState::Partial
    } else {
        MomentDownloadState::Ready
    };
    let result = MomentDownloadResult {
        state,
        packaging,
        variant,
        suggested_filename,
        output: Some(dest),
        content_bytes: Some(written_bytes),
        reason: None,
        client_interrupted: None,
        summary,
        moments: build_group_views(&groups),
    };
    Ok(serde_json::to_value(result)?)
}

fn finalize_empty_result(
    packaging: DownloadPackaging,
    variant: MomentDownloadVariant,
    suggested_filename: String,
    groups: &[PlannedMomentGroup],
) -> Result<Value> {
    let result = MomentDownloadResult {
        state: MomentDownloadState::Failed,
        packaging,
        variant,
        suggested_filename,
        output: None,
        content_bytes: None,
        reason: Some(failure_reason_for_empty(groups)),
        client_interrupted: None,
        summary: summarize_groups(groups),
        moments: build_group_views(groups),
    };
    Ok(serde_json::to_value(result)?)
}

async fn discover_moments(
    r: &Remote,
    ids: &[String],
    variant: MomentDownloadVariant,
) -> Result<Vec<PlannedMomentGroup>> {
    let thumb = variant == MomentDownloadVariant::Thumb;
    let mut used_folders = BTreeSet::new();
    let mut groups = Vec::with_capacity(ids.len());
    for id in ids {
        let raw = r.get(&r.path(&format!("moments/{}", encode(id)))?).await?;
        let moment: Moment = serde_json::from_value(raw).context("invalid moment response")?;
        let folder = moment_folder_name(&moment, &mut used_folders);
        let mut used_names = BTreeSet::new();
        let mut items = Vec::with_capacity(moment.media.len());
        for media in &moment.media {
            let filename = moment_item_filename(&moment.id, media, thumb, None, &mut used_names);
            let (state, reason) = if moment.deleted {
                (
                    MomentDownloadItemState::Unavailable,
                    Some("moment_not_found".into()),
                )
            } else if !thumb && !media.full {
                (
                    MomentDownloadItemState::Unsupported,
                    Some("moment_media_full_not_offered".into()),
                )
            } else {
                (MomentDownloadItemState::Pending, None)
            };
            items.push(PlannedMomentItem {
                media: media.clone(),
                filename,
                archive_path: None,
                variant,
                state,
                media_type: None,
                byte_length: None,
                reason,
                staged_temp: None,
            });
        }
        groups.push(PlannedMomentGroup {
            moment,
            folder,
            items,
        });
    }
    Ok(groups)
}

async fn download_planned_items(
    r: &Remote,
    groups: &mut [PlannedMomentGroup],
    thumb: bool,
    stage_dir: &Path,
) -> Result<bool> {
    let mut ctrl_c = crate::ctrl_c::CtrlC::register()?;
    for group in groups {
        let post_id = group.moment.id.clone();
        for item in &mut group.items {
            if ctrl_c.check()? {
                return Ok(true);
            }
            if item.state != MomentDownloadItemState::Pending {
                continue;
            }
            let fetched = tokio::select! {
                biased;
                result = &mut ctrl_c => {
                    result?;
                    return Ok(true);
                }
                res = fetch_moment_media_to_tempfile(r, &post_id, item.media.index, thumb, stage_dir) => res,
            };
            match fetched {
                Ok(streamed) => {
                    item.media_type =
                        (!streamed.media_type.is_empty()).then_some(streamed.media_type);
                    item.byte_length = Some(streamed.byte_length);
                    item.staged_temp = Some(streamed.temp);
                    item.state = MomentDownloadItemState::Ready;
                    item.reason = None;
                }
                Err(err) => {
                    let described = outcome::describe(&err);
                    if is_fatal_download_error(&described) {
                        return Err(err);
                    }
                    mark_item_error(item, &described.code);
                }
            }
        }
    }
    Ok(false)
}

fn is_fatal_download_error(described: &outcome::ClassifiedError) -> bool {
    matches!(described.exit, 4 | 5)
        || matches!(
            described.code.as_str(),
            "endpoint_unavailable"
                | "daemon_not_running"
                | "account_not_found"
                | "account_sign_out_required"
                | "authorization_generation_changed"
        )
}

fn mark_item_error(item: &mut PlannedMomentItem, code: &str) {
    item.archive_path = None;
    item.reason = Some(code.to_owned());
    item.state = match code {
        "moment_media_full_not_offered"
        | "moments_media_too_large"
        | "unsupported_simulator_operation" => MomentDownloadItemState::Unsupported,
        "moment_media_unavailable" | "moment_not_found" => MomentDownloadItemState::Unavailable,
        _ => MomentDownloadItemState::Failed,
    };
}

fn take_staged_entries(
    groups: &mut [PlannedMomentGroup],
) -> Result<Vec<downloads_cli::StagedOutputEntry>> {
    let mut entries = Vec::new();
    for group in groups {
        let mtime = dos_datetime(group.moment.created_at);
        for item in &mut group.items {
            if item.state != MomentDownloadItemState::Ready {
                continue;
            }
            let temp = item.staged_temp.take().context("staged media missing")?;
            let byte_length = item.byte_length.context("staged media length missing")?;
            let archive_path = item
                .archive_path
                .clone()
                .unwrap_or_else(|| item.filename.clone());
            entries.push(downloads_cli::StagedOutputEntry {
                folder: group.folder.clone(),
                filename: item.filename.clone(),
                archive_path,
                mtime,
                byte_length,
                temp,
            });
        }
    }
    Ok(entries)
}

fn assign_archive_paths(groups: &mut [PlannedMomentGroup], packaging: DownloadPackaging) {
    for group in groups {
        for item in &mut group.items {
            if matches!(
                item.state,
                MomentDownloadItemState::Pending | MomentDownloadItemState::Ready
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

fn refresh_resolved_filenames(
    groups: &mut [PlannedMomentGroup],
    thumb: bool,
    packaging: DownloadPackaging,
) {
    for group in groups {
        let mut used = BTreeSet::new();
        for item in &mut group.items {
            if item.state != MomentDownloadItemState::Ready {
                item.archive_path = None;
                continue;
            }
            item.filename = moment_item_filename(
                &group.moment.id,
                &item.media,
                thumb,
                item.media_type.as_deref(),
                &mut used,
            );
            item.archive_path = Some(if packaging == DownloadPackaging::SingleFile {
                item.filename.clone()
            } else {
                format!("{}/{}", group.folder, item.filename)
            });
        }
    }
}

fn suggested_download_filename(
    groups: &[PlannedMomentGroup],
    packaging: DownloadPackaging,
) -> String {
    if packaging == DownloadPackaging::SingleFile {
        if let Some(item) = groups.iter().flat_map(|g| g.items.iter()).next() {
            return item.filename.clone();
        }
    }
    let date = chrono::Utc::now().format("%Y-%m-%d");
    if groups.len() == 1 {
        let safe_id = sanitize_filename(&groups[0].moment.id, "");
        format!("wechat-moment-{safe_id}-{date}.zip")
    } else {
        format!("wechat-moments-{date}.zip")
    }
}

fn moment_kind_label(kind: MomentKind) -> &'static str {
    match kind {
        MomentKind::Text => "text",
        MomentKind::Images => "images",
        MomentKind::Video => "video",
        MomentKind::Link => "link",
        MomentKind::Article => "article",
        MomentKind::Channels => "channels",
        MomentKind::Music => "music",
        MomentKind::TingListen => "ting_listen",
        MomentKind::TingCategory => "ting_category",
        MomentKind::ChannelsLive => "channels_live",
        MomentKind::MiniProgram => "mini_program",
        MomentKind::LiteApp => "lite_app",
        MomentKind::Note => "note",
        MomentKind::Other => "moment",
    }
}

fn moment_folder_name(moment: &Moment, used: &mut BTreeSet<String>) -> String {
    let fallback = moment_kind_label(moment.kind);
    let raw_label = moment
        .author_name
        .as_deref()
        .map(downloads_cli::clean_folder_label)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    let candidate = sanitize_filename(&format!("{}-{raw_label}", moment.id), "");
    deduplicate_name(candidate, used)
}

fn moment_item_filename(
    post_id: &str,
    item: &MomentMediaItem,
    thumb: bool,
    media_type: Option<&str>,
    used: &mut BTreeSet<String>,
) -> String {
    let dl_kind = if thumb || item.kind == MomentMediaKind::Image {
        DownloadItemKind::Image
    } else {
        DownloadItemKind::Video
    };
    let mime = media_type.and_then(downloads_cli::strip_mime_params);
    let ext = extension_for_mime(mime, dl_kind);
    let raw = if thumb {
        format!("moment-{post_id}-{}-thumb.{ext}", item.index)
    } else {
        format!("moment-{post_id}-{}.{ext}", item.index)
    };
    let sanitized = sanitize_filename(&raw, ext);
    deduplicate_name(sanitized, used)
}

fn count_pending_items(groups: &[PlannedMomentGroup]) -> usize {
    groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter(|i| i.state == MomentDownloadItemState::Pending)
        .count()
}

fn count_ready_items(groups: &[PlannedMomentGroup]) -> usize {
    groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter(|i| i.state == MomentDownloadItemState::Ready)
        .count()
}

fn failure_reason_for_empty(groups: &[PlannedMomentGroup]) -> String {
    let item_reasons = groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter_map(|i| i.reason.as_deref());
    let deleted_reasons = groups
        .iter()
        .filter(|g| g.moment.deleted && g.items.is_empty())
        .map(|_| "moment_not_found");
    downloads_cli::single_failure_reason(item_reasons.chain(deleted_reasons))
}

fn summarize_groups(groups: &[PlannedMomentGroup]) -> MomentDownloadSummary {
    let mut summary = MomentDownloadSummary {
        total_posts: groups.len() as u32,
        ..MomentDownloadSummary::default()
    };
    for item in groups.iter().flat_map(|g| g.items.iter()) {
        summary.total_items += 1;
        match item.state {
            MomentDownloadItemState::Ready => {
                summary.included_items += 1;
                if let Some(bytes) = item.byte_length {
                    summary.downloaded_bytes = summary.downloaded_bytes.saturating_add(bytes);
                }
            }
            MomentDownloadItemState::Pending => {
                summary.included_items += 1;
            }
            MomentDownloadItemState::Unsupported | MomentDownloadItemState::Unavailable => {
                summary.skipped_items += 1;
            }
            MomentDownloadItemState::Failed => {
                summary.failed_items += 1;
            }
        }
    }
    summary
}

fn build_group_views(groups: &[PlannedMomentGroup]) -> Vec<MomentDownloadGroupView> {
    groups
        .iter()
        .map(|group| MomentDownloadGroupView {
            id: group.moment.id.clone(),
            kind: group.moment.kind,
            author: group.moment.author.clone(),
            author_name: group.moment.author_name.clone(),
            folder: group.folder.clone(),
            deleted: group.moment.deleted,
            items: group
                .items
                .iter()
                .map(|item| MomentDownloadItemView {
                    index: item.media.index,
                    kind: item.media.kind,
                    filename: item.filename.clone(),
                    archive_path: item.archive_path.clone(),
                    variant: item.variant,
                    state: item.state,
                    media_type: item.media_type.clone(),
                    byte_length: item.byte_length,
                    reason: item.reason.clone(),
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
#[path = "moments_download_cli_tests.rs"]
mod tests;
