//! Preview, result, archive path, and summary builders for `wx favorites download`.
use super::super::super::*;
use super::super::media::{
    channels_item_filename, favorite_item_filename, FavoriteDownloadItemKind,
    FavoriteDownloadItemState,
};
use super::{PlannedFavoriteGroup, PlannedItemSource};
use serde::Serialize;
use std::{collections::BTreeSet, path::PathBuf};
use wechat_core::{DownloadPackaging, DownloadQuality, FavoriteType, MediaVariant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FavoriteDownloadState {
    Preparing,
    Ready,
    Partial,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoriteDownloadSummary {
    pub(super) total_items: u32,
    pub(super) included_items: u32,
    pub(super) skipped_items: u32,
    pub(super) failed_items: u32,
    pub(super) cached_bytes: u64,
    pub(super) fetch_bytes: u64,
    pub(super) unknown_size_count: u32,
    pub(super) fetch_count: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoriteDownloadItemView {
    pub(super) data_id: String,
    pub(super) kind: FavoriteDownloadItemKind,
    pub(super) filename: String,
    pub(super) archive_path: Option<String>,
    pub(super) requested_variant: MediaVariant,
    pub(super) resolved_variant: Option<MediaVariant>,
    pub(super) state: FavoriteDownloadItemState,
    pub(super) advertised_bytes: Option<u64>,
    pub(super) actual_bytes: Option<u64>,
    pub(super) asset_id: Option<String>,
    pub(super) job_id: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoriteDownloadGroupView {
    pub(super) favorite_id: u32,
    #[serde(rename = "type")]
    pub(super) favorite_type: FavoriteType,
    pub(super) title: Option<String>,
    pub(super) folder: String,
    pub(super) items: Vec<FavoriteDownloadItemView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoriteDownloadPreview {
    pub(super) suggested_filename: String,
    pub(super) packaging: DownloadPackaging,
    pub(super) quality: DownloadQuality,
    pub(super) summary: FavoriteDownloadSummary,
    pub(super) favorites: Vec<FavoriteDownloadGroupView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FavoriteDownloadResult {
    pub(super) state: FavoriteDownloadState,
    pub(super) packaging: DownloadPackaging,
    pub(super) quality: DownloadQuality,
    pub(super) suggested_filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) content_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) client_wait_expired: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) client_interrupted: Option<bool>,
    pub(super) summary: FavoriteDownloadSummary,
    pub(super) favorites: Vec<FavoriteDownloadGroupView>,
}

pub(super) fn assign_archive_paths(
    groups: &mut [PlannedFavoriteGroup],
    packaging: DownloadPackaging,
) {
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

pub(super) fn refresh_resolved_filenames(
    groups: &mut [PlannedFavoriteGroup],
    packaging: DownloadPackaging,
) {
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

pub(super) fn suggested_download_filename(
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

pub(super) fn count_ready_items(groups: &[PlannedFavoriteGroup]) -> usize {
    groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter(|i| i.state == FavoriteDownloadItemState::Ready)
        .count()
}

pub(super) fn failure_reason_for_empty(groups: &[PlannedFavoriteGroup]) -> String {
    downloads_cli::single_failure_reason(
        groups
            .iter()
            .flat_map(|g| g.items.iter())
            .filter_map(|i| i.reason.as_deref()),
    )
}

pub(super) fn summarize_groups(groups: &[PlannedFavoriteGroup]) -> FavoriteDownloadSummary {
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

pub(super) fn build_group_views(groups: &[PlannedFavoriteGroup]) -> Vec<FavoriteDownloadGroupView> {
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
