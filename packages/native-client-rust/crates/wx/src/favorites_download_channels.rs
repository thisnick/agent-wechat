//! Channels favorite planning and deadline-bounded streaming for `wx favorites download`.
use super::super::super::*;
use super::super::media::{
    channels_item_filename, fetch_favorite_channels_media_to_tempfile, FavoriteDownloadItemKind,
    FavoriteDownloadItemState,
};
use super::{
    mark_item_error, EarlyStop, PlannedFavoriteGroup, PlannedFavoriteItem, PlannedItemSource,
};
use std::{collections::BTreeSet, path::Path, time::Instant};
use wechat_core::{DownloadQuality, Favorite, MediaVariant};

pub(super) fn plan_channels_item(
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

pub(super) async fn stream_channels_items(
    r: &Remote,
    groups: &mut [PlannedFavoriteGroup],
    stage_dir: &mut Option<tempfile::TempDir>,
    dest: &Path,
    wait_deadline: Option<Instant>,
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
    let Some(deadline) = wait_deadline else {
        return Ok(Some(EarlyStop::WaitExpired));
    };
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
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(Some(EarlyStop::WaitExpired));
            }
            let fetched = tokio::select! {
                biased;
                result = &mut ctrl_c => {
                    result?;
                    return Ok(Some(EarlyStop::Interrupted));
                }
                _ = tokio::time::sleep(remaining) => {
                    return Ok(Some(EarlyStop::WaitExpired));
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
