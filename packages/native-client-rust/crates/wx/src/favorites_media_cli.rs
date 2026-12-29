//! `wx favorites media`: retrieve one favorite attachment or note body, or
//! report its availability, plus shared Favorites media discovery and naming helpers.
use super::super::*;
use clap::Args;
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use wechat_api::contracts::NativeMediaAssets;
use wechat_core::{
    downloads::{deduplicate_name, extension_for_mime, sanitize_filename},
    DownloadItemKind, DownloadQuality, Favorite, FavoriteChannels, FavoriteDataItem,
    FavoriteDataType, FavoriteMediaTransferRequest, FavoriteStatus, FavoriteType, MediaAsset,
    MediaVariant, FAVORITE_NOTE_BODY_HTML_ID,
};

/// Arguments for `wx favorites media`.
#[derive(Args)]
pub struct FavoriteMediaArgs {
    /// Favorite ID from wx favorites list.
    #[arg(value_name = "FAVORITE_ID")]
    pub id: u32,
    /// Data item ID inside the favorite, from wx favorites get --json (optional when the favorite has only one attachment or is a Channels favorite).
    #[arg(long, value_name = "DATA_ID")]
    pub item: Option<String>,
    /// Copy to retrieve: pictures, videos, sights and Channels favorites offer thumbnail (cover) and original; files and note bodies offer original. best picks the best available.
    #[arg(long, default_value = "best", value_parser = ["best", "thumbnail", "original"])]
    pub quality: String,
    /// Save the attachment to this new file; an existing file is not overwritten.
    #[arg(long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Use only a copy the daemon has already saved; never start a download.
    #[arg(long)]
    pub cached_only: bool,
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    pub detach: bool,
    /// Seconds to wait for the download; it keeps running after the wait ends.
    #[arg(long, default_value_t = 20, conflicts_with = "detach")]
    pub wait: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FavoriteDownloadItemKind {
    Image,
    Video,
    Sight,
    File,
    NoteBody,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FavoriteDownloadItemState {
    Ready,
    NeedsFetch,
    Queued,
    Downloading,
    Expired,
    Unsupported,
    NotCached,
    Failed,
    Cancelled,
}

pub(super) struct CopySelection {
    pub requested_variant: MediaVariant,
    pub asset: Option<MediaAsset>,
    pub state: FavoriteDownloadItemState,
    pub reason: Option<String>,
}

pub(super) fn select_favorite_copy(
    assets: &[MediaAsset],
    quality: DownloadQuality,
    cached_only: bool,
) -> CopySelection {
    let orig = assets
        .iter()
        .find(|a| a.variant == MediaVariant::Original)
        .cloned();
    let thumb = assets
        .iter()
        .find(|a| a.variant == MediaVariant::Thumbnail)
        .cloned();

    let chosen = match quality {
        DownloadQuality::Original => orig.or(thumb),
        DownloadQuality::Standard => match (thumb, orig) {
            (Some(t), Some(o)) if cached_only => {
                if t.state == "available" {
                    Some(t)
                } else if o.state == "available" {
                    Some(o)
                } else {
                    Some(t)
                }
            }
            (Some(t), _) => Some(t),
            (None, Some(o)) => Some(o),
            (None, None) => None,
        },
    }
    .or_else(|| assets.first().cloned());

    let Some(asset) = chosen else {
        return CopySelection {
            requested_variant: MediaVariant::Original,
            asset: None,
            state: FavoriteDownloadItemState::Unsupported,
            reason: Some("unsupported_media".into()),
        };
    };
    let requested_variant = asset.variant;
    let (state, reason) = match asset.state.as_str() {
        "available" => (FavoriteDownloadItemState::Ready, None),
        "expired" => (
            FavoriteDownloadItemState::Expired,
            asset
                .reason
                .clone()
                .or_else(|| Some("media_expired".into())),
        ),
        "unsupported" => (
            FavoriteDownloadItemState::Unsupported,
            asset
                .reason
                .clone()
                .or_else(|| Some("unsupported_media".into())),
        ),
        "failed" if !asset.retryable => (
            FavoriteDownloadItemState::Failed,
            asset
                .reason
                .clone()
                .or_else(|| Some("media_transfer_failed".into())),
        ),
        _ if cached_only => (
            FavoriteDownloadItemState::NotCached,
            Some("media_not_cached".into()),
        ),
        _ => (FavoriteDownloadItemState::NeedsFetch, None),
    };
    CopySelection {
        requested_variant,
        asset: Some(asset),
        state,
        reason,
    }
}

/// Runs `wx favorites media <FAVORITE_ID> [--item <DATA_ID>]`.
pub async fn run_media(r: &Remote, args: FavoriteMediaArgs) -> Result<Value> {
    if let Some(path) = &args.output {
        downloads_cli::check_output_noclobber(path)?;
    }
    let favorite = fetch_favorite(r, args.id).await?;
    if args.item.is_none() {
        if let Some(channels) = favorite.channels.as_ref() {
            return run_channels_media(r, &args, channels).await;
        }
    }
    let data_id = resolve_single_item_id(r, &favorite, args.item.as_deref()).await?;
    let variant = media_cli::parse_media_variant(&args.quality)?;
    let transfer_body = serde_json::to_value(FavoriteMediaTransferRequest {
        asset_id: None,
        quality: variant,
    })?;
    let base = format!("favorites/{}/items/{}", args.id, encode(&data_id));
    media_cli::retrieve_media_item(
        r,
        media_cli::MediaRetrieveOptions {
            base: &base,
            quality: variant,
            transfer_body,
            not_cached_payload: json!({
                "state": "not_cached",
                "quality": args.quality,
                "favoriteId": args.id,
                "itemId": data_id,
            }),
            output: args.output,
            cached_only: args.cached_only,
            detach: args.detach,
            wait: args.wait,
        },
    )
    .await
}

pub(super) async fn fetch_favorite_channels_media_to_tempfile(
    r: &Remote,
    favorite_id: u32,
    thumb: bool,
    parent: &Path,
) -> Result<moments_cli::StreamedMomentMedia> {
    let variant = if thumb { "thumb" } else { "full" };
    let path = query(
        r.path(&format!("favorites/{favorite_id}/channels/content"))?,
        &[("variant", Some(variant.to_owned()))],
    );
    moments_cli::fetch_media_content_to_tempfile(r, &path, parent).await
}

async fn run_channels_media(
    r: &Remote,
    args: &FavoriteMediaArgs,
    channels: &FavoriteChannels,
) -> Result<Value> {
    let requested = media_cli::parse_media_variant(&args.quality)?;
    let (thumb, resolved_quality) = match requested {
        MediaVariant::Thumbnail => {
            if !channels.has_cover {
                return Err(outcome::failure(
                    9,
                    "moment_media_unavailable",
                    &format!("favorite {} has no Channels cover image", args.id),
                ));
            }
            (true, "thumbnail")
        }
        MediaVariant::Original => {
            if !channels.playable {
                return Err(outcome::failure(
                    9,
                    "moment_media_full_not_offered",
                    &format!("favorite {} Channels video is not playable", args.id),
                ));
            }
            (false, "original")
        }
        _ => {
            if channels.playable {
                (false, "original")
            } else if channels.has_cover {
                (true, "thumbnail")
            } else {
                return Err(outcome::failure(
                    9,
                    "unsupported_media",
                    &format!("favorite {} has no downloadable Channels media", args.id),
                ));
            }
        }
    };
    let variant = if thumb { "thumb" } else { "full" };
    if args.cached_only {
        return Ok(json!({
            "state": "not_cached",
            "quality": args.quality,
            "favoriteId": args.id,
            "variant": variant,
            "channels": channels,
        }));
    }
    if args.detach {
        return Err(outcome::failure(
            2,
            "invalid_configuration_or_input",
            "--detach is not supported for Channels favorites; stream directly with --output or omit --detach",
        ));
    }
    if let Some(output) = &args.output {
        let parent = downloads_cli::parent_dir(output);
        let streamed = fetch_favorite_channels_media_to_tempfile(r, args.id, thumb, parent).await?;
        downloads_cli::persist_tempfile_noclobber(streamed.temp, output, parent)?;
        return Ok(json!({
            "favoriteId": args.id,
            "state": "available",
            "quality": resolved_quality,
            "variant": variant,
            "output": output,
            "byteLength": streamed.byte_length,
            "contentType": (!streamed.media_type.is_empty()).then_some(streamed.media_type),
            "channels": channels,
        }));
    }
    let content_path = query(
        r.path(&format!("favorites/{}/channels/content", args.id))?,
        &[("variant", Some(variant.to_owned()))],
    );
    Ok(json!({
        "favoriteId": args.id,
        "state": "available",
        "quality": resolved_quality,
        "variant": variant,
        "contentUrl": format!("/{content_path}"),
        "hasCover": channels.has_cover,
        "playable": channels.playable,
        "channels": channels,
    }))
}

pub(super) async fn fetch_favorite(r: &Remote, id: u32) -> Result<Favorite> {
    let raw = r.get(&r.path(&format!("favorites/{id}"))?).await?;
    let favorite: Favorite = serde_json::from_value(raw).context("invalid favorite response")?;
    if favorite.summary.status == FavoriteStatus::Pending {
        return Err(outcome::failure(
            9,
            "favorite_details_incomplete",
            &format!("favorite {id} details are still pending; try again after sync finishes"),
        ));
    }
    Ok(favorite)
}

pub(super) async fn fetch_item_assets(
    r: &Remote,
    favorite_id: u32,
    data_id: &str,
) -> Result<Vec<MediaAsset>> {
    let path = r.path(&format!(
        "favorites/{favorite_id}/items/{}/media",
        encode(data_id)
    ))?;
    let raw = r.get(&path).await?;
    let list: NativeMediaAssets =
        serde_json::from_value(raw).context("invalid favorite media catalog")?;
    Ok(list.items)
}

async fn resolve_single_item_id(
    r: &Remote,
    favorite: &Favorite,
    requested_item: Option<&str>,
) -> Result<String> {
    let fav_id = favorite.summary.id;
    if let Some(item_id) = requested_item {
        let Some(entry) = favorite
            .data_items
            .iter()
            .find(|item| item.data_id.as_deref() == Some(item_id))
        else {
            return Err(outcome::failure(
                2,
                "invalid_configuration_or_input",
                &format!("invalid input: item '{item_id}' not found in favorite {fav_id}"),
            ));
        };
        if entry.data_type == FavoriteDataType::Text {
            return Err(outcome::failure(
                9,
                "unsupported_media",
                &format!(
                    "favorite {fav_id} item '{item_id}' is text and has no downloadable media"
                ),
            ));
        }
        return Ok(item_id.to_owned());
    }

    let candidates: Vec<&FavoriteDataItem> = favorite
        .data_items
        .iter()
        .filter(|item| item.data_id.is_some() && is_attachment_candidate(item))
        .collect();
    if candidates.len() > 1 {
        return Err(outcome::failure(
            2,
            "invalid_configuration_or_input",
            &favorite_item_hint(fav_id, &candidates),
        ));
    }
    if let Some(only) = candidates.first() {
        return Ok(only.data_id.clone().unwrap_or_default());
    }

    // Fallback for uncommon non-text data types: probe `/media` to see if any item offers copies.
    let mut discovered = Vec::new();
    for item in &favorite.data_items {
        let Some(data_id) = item.data_id.as_deref() else {
            continue;
        };
        if item.data_type == FavoriteDataType::Text {
            continue;
        }
        let assets = fetch_item_assets(r, fav_id, data_id).await?;
        if !assets.is_empty() {
            discovered.push(item);
        }
    }
    if discovered.len() > 1 {
        return Err(outcome::failure(
            2,
            "invalid_configuration_or_input",
            &favorite_item_hint(fav_id, &discovered),
        ));
    }
    if let Some(only) = discovered.first() {
        return Ok(only.data_id.clone().unwrap_or_default());
    }
    Err(outcome::failure(
        9,
        "unsupported_media",
        &format!("favorite {fav_id} has no downloadable attachments"),
    ))
}

fn is_note_recording(item: &FavoriteDataItem) -> bool {
    item.data_type == FavoriteDataType::Voice
        && item.format.as_deref() == Some("speex")
        && item
            .html_id
            .as_deref()
            .is_some_and(|id| id.starts_with("WeNote_"))
}

fn is_attachment_candidate(item: &FavoriteDataItem) -> bool {
    match item.data_type {
        FavoriteDataType::Image
        | FavoriteDataType::Video
        | FavoriteDataType::Sight
        | FavoriteDataType::File => true,
        FavoriteDataType::Voice => is_note_recording(item),
        FavoriteDataType::Other => item.size.is_some() || item.format.is_some(),
        _ => false,
    }
}

fn favorite_item_hint(favorite_id: u32, items: &[&FavoriteDataItem]) -> String {
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let id = item.data_id.as_deref().unwrap_or("?");
        let kind = item_kind_label(classify_item_kind(item));
        let mut line = format!("  {id:<12} {kind}");
        if let Some(title) = item
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            line.push(' ');
            line.push_str(title);
        }
        lines.push(line);
    }
    format!(
        "favorite {favorite_id} has multiple attachments; pass --item <DATA_ID>:\n{}\nSee wx favorites get {favorite_id} --json for all items.",
        lines.join("\n")
    )
}

pub(super) fn classify_item_kind(item: &FavoriteDataItem) -> FavoriteDownloadItemKind {
    if item.data_type == FavoriteDataType::File
        && item.html_id.as_deref() == Some(FAVORITE_NOTE_BODY_HTML_ID)
    {
        return FavoriteDownloadItemKind::NoteBody;
    }
    match item.data_type {
        FavoriteDataType::Image => FavoriteDownloadItemKind::Image,
        FavoriteDataType::Video => FavoriteDownloadItemKind::Video,
        FavoriteDataType::Sight => FavoriteDownloadItemKind::Sight,
        FavoriteDataType::File => FavoriteDownloadItemKind::File,
        FavoriteDataType::Voice if is_note_recording(item) => FavoriteDownloadItemKind::File,
        _ => FavoriteDownloadItemKind::Other,
    }
}

fn item_kind_label(kind: FavoriteDownloadItemKind) -> &'static str {
    match kind {
        FavoriteDownloadItemKind::Image => "image",
        FavoriteDownloadItemKind::Video => "video",
        FavoriteDownloadItemKind::Sight => "sight",
        FavoriteDownloadItemKind::File => "file",
        FavoriteDownloadItemKind::NoteBody => "note_body",
        FavoriteDownloadItemKind::Other => "other",
    }
}

fn favorite_type_label(kind: FavoriteType) -> &'static str {
    match kind {
        FavoriteType::Text => "text",
        FavoriteType::Image => "image",
        FavoriteType::Voice => "voice",
        FavoriteType::Video => "video",
        FavoriteType::Link => "link",
        FavoriteType::Location => "location",
        FavoriteType::Music => "music",
        FavoriteType::File => "file",
        FavoriteType::ChatHistory => "chat_history",
        FavoriteType::Sight => "sight",
        FavoriteType::Note => "note",
        FavoriteType::MiniProgram => "mini_program",
        FavoriteType::Channels => "channels",
        FavoriteType::Other => "favorite",
    }
}

pub(super) fn favorite_folder_name(favorite: &Favorite, used: &mut BTreeSet<String>) -> String {
    let fallback = favorite_type_label(favorite.summary.favorite_type);
    let raw_label = favorite
        .summary
        .title
        .as_deref()
        .map(downloads_cli::clean_folder_label)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    let candidate = sanitize_filename(&format!("{}-{raw_label}", favorite.summary.id), "");
    deduplicate_name(candidate, used)
}

pub(super) fn favorite_item_filename(
    item: &FavoriteDataItem,
    data_id: &str,
    asset: Option<&MediaAsset>,
    is_thumbnail: bool,
    used: &mut BTreeSet<String>,
) -> String {
    let mime = asset.and_then(|a| a.content_type.as_deref());
    let default_ext = default_item_extension(item, mime, is_thumbnail);
    let title = item
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw = if is_thumbnail
        && matches!(
            item.data_type,
            FavoriteDataType::Video | FavoriteDataType::Sight
        ) {
        let stem = title
            .and_then(|t| Path::new(t).file_stem().and_then(|s| s.to_str()))
            .filter(|s| !s.is_empty())
            .unwrap_or(data_id);
        format!("{stem}.{default_ext}")
    } else if let Some(title) = title {
        title.to_owned()
    } else if default_ext.is_empty() {
        data_id.to_owned()
    } else {
        format!("{data_id}.{default_ext}")
    };
    let sanitized = sanitize_filename(&raw, &default_ext);
    deduplicate_name(sanitized, used)
}

pub(super) fn channels_item_filename(
    favorite: &Favorite,
    channels: Option<&FavoriteChannels>,
    thumb: bool,
    mime: Option<&str>,
    used: &mut BTreeSet<String>,
) -> String {
    let dl_kind = if thumb {
        DownloadItemKind::Image
    } else {
        DownloadItemKind::Video
    };
    let ext = extension_for_mime(mime, dl_kind);
    let stem = favorite
        .summary
        .title
        .as_deref()
        .or_else(|| channels.and_then(|c| c.description.as_deref()))
        .map(downloads_cli::clean_folder_label)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("channels-{}", favorite.summary.id));
    let sanitized = sanitize_filename(&format!("{stem}.{ext}"), ext);
    deduplicate_name(sanitized, used)
}

fn default_item_extension(
    item: &FavoriteDataItem,
    mime: Option<&str>,
    is_thumbnail: bool,
) -> String {
    if is_thumbnail {
        return extension_for_mime(mime, DownloadItemKind::Image).to_owned();
    }
    if item.data_type == FavoriteDataType::File
        && item.html_id.as_deref() == Some(FAVORITE_NOTE_BODY_HTML_ID)
    {
        if item
            .format
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case("md"))
            || mime == Some("text/markdown")
        {
            return "md".into();
        }
        return "htm".into();
    }
    if let Some(fmt) =
        item.format.as_deref().map(str::trim).filter(|f| {
            !f.is_empty() && f.len() <= 12 && f.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    {
        return fmt.to_ascii_lowercase();
    }
    let dl_kind = match item.data_type {
        FavoriteDataType::Image => DownloadItemKind::Image,
        FavoriteDataType::Video | FavoriteDataType::Sight => DownloadItemKind::Video,
        FavoriteDataType::Voice => DownloadItemKind::Voice,
        _ => DownloadItemKind::File,
    };
    extension_for_mime(mime, dl_kind).to_owned()
}
