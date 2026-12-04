//! Media variant fallback chain construction and availability filtering.
use super::types::*;
use crate::{MediaAsset, MediaKind, MediaVariant};

/// One candidate `MediaAsset` in a message's fallback chain.
#[derive(Clone, Debug)]
pub(crate) struct AssetCandidate {
    pub asset: MediaAsset,
    pub variant: DownloadVariant,
    pub use_preview: bool,
    pub fallback_reason: Option<DownloadFallbackReason>,
}

/// Only WXGF images use decoded previews; stickers never substitute a contact sheet.
pub(crate) fn should_use_wxgf_preview(asset: &MediaAsset) -> bool {
    asset.kind == MediaKind::Image
        && asset.content_type.as_deref() == Some("image/x-wxgf")
        && asset.preview.is_some()
}

pub(crate) fn download_variant_to_media(variant: DownloadVariant) -> Option<MediaVariant> {
    match variant {
        DownloadVariant::Text => None,
        DownloadVariant::Original => Some(MediaVariant::Original),
        DownloadVariant::Standard => Some(MediaVariant::Standard),
        DownloadVariant::Normal => Some(MediaVariant::Normal),
        DownloadVariant::Thumbnail => Some(MediaVariant::Thumbnail),
        DownloadVariant::Encoded => Some(MediaVariant::Encoded),
    }
}

pub(crate) fn asset_byte_estimate(asset: &MediaAsset, use_preview: bool) -> Option<u64> {
    if use_preview {
        if let Some(preview) = &asset.preview {
            return Some(preview.byte_length);
        }
    }
    asset.byte_length.or(asset.advertised_byte_length)
}

pub(crate) fn asset_is_cached(asset: &MediaAsset) -> bool {
    asset.state == "available" && asset.actual_variant == Some(asset.variant)
}

fn asset_is_retrievable(asset: &MediaAsset) -> bool {
    match asset.state.as_str() {
        "available" | "expired" | "unsupported" => false,
        "pending" => true,
        "failed" | "cancelled" => {
            asset.retryable
                || matches!(
                    asset.kind,
                    MediaKind::Image | MediaKind::Voice | MediaKind::Sticker
                )
        }
        _ => false,
    }
}

/// Checks whether a failed asset state should be treated as expired/unsupported vs transient.
pub(crate) fn is_terminal_unavailable_state(state: &str) -> bool {
    matches!(state, "expired" | "unsupported")
}

/// Builds the ordered variant fallback chain for one media message.
pub(crate) fn build_candidate_chain(
    kind: DownloadItemKind,
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    match kind {
        DownloadItemKind::Image => image_candidates(quality, assets),
        DownloadItemKind::Video => video_candidates(quality, assets),
        DownloadItemKind::File => file_candidates(assets),
        DownloadItemKind::Voice => voice_candidates(assets),
        DownloadItemKind::Sticker => sticker_candidates(assets),
        DownloadItemKind::Text => (DownloadVariant::Text, Vec::new()),
    }
}

fn find_asset(assets: &[MediaAsset], kind: MediaKind, variant: MediaVariant) -> Option<MediaAsset> {
    assets
        .iter()
        .find(|a| a.kind == kind && a.variant == variant)
        .cloned()
}

fn image_candidates(
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Image, MediaVariant::Original);
    let std_a = find_asset(assets, MediaKind::Image, MediaVariant::Standard);
    let thumb = find_asset(assets, MediaKind::Image, MediaVariant::Thumbnail);
    let mut out = Vec::new();
    match quality {
        DownloadQuality::Original => {
            let fb = fallback_for_missing_original(orig.as_ref());
            if let Some(a) = orig {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = std_a {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Standard,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(fb),
                    asset: a,
                });
            }
            if let Some(a) = thumb {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Thumbnail,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(DownloadFallbackReason::StandardUnavailable),
                    asset: a,
                });
            }
            (DownloadVariant::Original, out)
        }
        DownloadQuality::Standard => {
            if let Some(a) = std_a {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Standard,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = orig.filter(asset_is_cached) {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = thumb {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Thumbnail,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(DownloadFallbackReason::StandardUnavailable),
                    asset: a,
                });
            }
            (DownloadVariant::Standard, out)
        }
    }
}

fn video_candidates(
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Video, MediaVariant::Original);
    let normal = find_asset(assets, MediaKind::Video, MediaVariant::Normal);
    let mut out = Vec::new();
    match quality {
        DownloadQuality::Original => {
            let fb = fallback_for_missing_original(orig.as_ref());
            if let Some(a) = orig {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = normal {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Normal,
                    use_preview: false,
                    fallback_reason: Some(fb),
                    asset: a,
                });
            }
            (DownloadVariant::Original, out)
        }
        DownloadQuality::Standard => {
            if let Some(a) = normal {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Normal,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = orig.filter(asset_is_cached) {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            (DownloadVariant::Normal, out)
        }
    }
}

fn file_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let mut out = Vec::new();
    if let Some(a) = find_asset(assets, MediaKind::File, MediaVariant::Original) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Original,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    }
    (DownloadVariant::Original, out)
}

fn voice_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let mut out = Vec::new();
    let has_normal = if let Some(a) = find_asset(assets, MediaKind::Voice, MediaVariant::Normal) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Normal,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
        true
    } else {
        false
    };
    if let Some(a) = find_asset(assets, MediaKind::Voice, MediaVariant::Encoded) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Encoded,
            use_preview: false,
            fallback_reason: has_normal.then_some(DownloadFallbackReason::StandardUnavailable),
            asset: a,
        });
    }
    (DownloadVariant::Normal, out)
}

fn sticker_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Sticker, MediaVariant::Original);
    let thumb = find_asset(assets, MediaKind::Sticker, MediaVariant::Thumbnail);
    let fb = fallback_for_missing_original(orig.as_ref());
    let mut out = Vec::new();
    if let Some(a) = orig {
        out.push(AssetCandidate {
            variant: DownloadVariant::Original,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    }
    if let Some(a) = thumb {
        out.push(AssetCandidate {
            variant: DownloadVariant::Thumbnail,
            use_preview: false,
            fallback_reason: Some(fb),
            asset: a,
        });
    }
    (DownloadVariant::Original, out)
}

fn fallback_for_missing_original(orig: Option<&MediaAsset>) -> DownloadFallbackReason {
    match orig {
        None => DownloadFallbackReason::OriginalNotOffered,
        Some(a) if a.state == "expired" => DownloadFallbackReason::OriginalExpired,
        Some(_) => DownloadFallbackReason::OriginalFailed,
    }
}

/// Filters candidates for `cached_only` or disconnected mode and computes initial item state.
pub(crate) fn select_viable_candidates(
    requested: DownloadVariant,
    chain: Vec<AssetCandidate>,
    cached_only: bool,
    network_suspended: bool,
) -> (
    Vec<AssetCandidate>,
    DownloadItemState,
    Option<DownloadItemReason>,
) {
    let local_only = cached_only || network_suspended;
    if local_only {
        let had_retrievable_original = requested == DownloadVariant::Original
            && chain.first().is_some_and(|c| {
                c.variant == DownloadVariant::Original && asset_is_retrievable(&c.asset)
            });
        let had_retrievable_any = chain.iter().any(|c| asset_is_retrievable(&c.asset));
        let terminal_reason = first_terminal_reason(&chain);
        if let Some(mut chosen) = chain.into_iter().find(|c| asset_is_cached(&c.asset)) {
            if had_retrievable_original
                && chosen.variant != DownloadVariant::Original
                && chosen.fallback_reason != Some(DownloadFallbackReason::StandardUnavailable)
            {
                chosen.fallback_reason = Some(DownloadFallbackReason::OriginalNotCached);
            }
            let state = if chosen.fallback_reason.is_some() {
                DownloadItemState::FallbackReady
            } else {
                DownloadItemState::Ready
            };
            return (vec![chosen], state, None);
        }
        let skip_reason = if !had_retrievable_any {
            terminal_reason.unwrap_or(DownloadItemReason::MediaUnavailable)
        } else if network_suspended && !cached_only {
            DownloadItemReason::MediaDisconnected
        } else {
            DownloadItemReason::MediaNotCached
        };
        return (Vec::new(), DownloadItemState::Skipped, Some(skip_reason));
    }

    let first_reason = first_terminal_reason(&chain);
    let viable: Vec<AssetCandidate> = chain
        .into_iter()
        .filter(|c| asset_is_cached(&c.asset) || asset_is_retrievable(&c.asset))
        .collect();

    if let Some(first) = viable.first() {
        let state = if asset_is_cached(&first.asset) {
            if first.fallback_reason.is_some() {
                DownloadItemState::FallbackReady
            } else {
                DownloadItemState::Ready
            }
        } else {
            DownloadItemState::NeedsFetch
        };
        (viable, state, None)
    } else {
        (
            Vec::new(),
            DownloadItemState::Skipped,
            Some(first_reason.unwrap_or(DownloadItemReason::MediaUnavailable)),
        )
    }
}

fn first_terminal_reason(chain: &[AssetCandidate]) -> Option<DownloadItemReason> {
    chain.first().and_then(|c| {
        if c.asset.reason.is_some() || is_terminal_unavailable_state(&c.asset.state) {
            Some(DownloadItemReason::from_media_state_and_reason(
                &c.asset.state,
                c.asset.reason.as_deref(),
            ))
        } else {
            None
        }
    })
}

/// Computes the extra byte count and upgradable count for choosing `original` over `standard`.
pub(crate) fn compute_original_upgrade(
    kind: DownloadItemKind,
    assets: &[MediaAsset],
    cached_only: bool,
    network_suspended: bool,
) -> (u32, u64, u32) {
    if !matches!(kind, DownloadItemKind::Image | DownloadItemKind::Video) {
        return (0, 0, 0);
    }
    let (std_req, std_chain) = build_candidate_chain(kind, DownloadQuality::Standard, assets);
    let (std_viable, std_state, _) =
        select_viable_candidates(std_req, std_chain, cached_only, network_suspended);
    let (orig_req, orig_chain) = build_candidate_chain(kind, DownloadQuality::Original, assets);
    let (orig_viable, orig_state, _) =
        select_viable_candidates(orig_req, orig_chain, cached_only, network_suspended);
    if matches!(
        orig_state,
        DownloadItemState::Skipped | DownloadItemState::Failed
    ) {
        return (0, 0, 0);
    }
    let Some(orig_pick) = orig_viable.first() else {
        return (0, 0, 0);
    };
    if orig_pick.variant != DownloadVariant::Original {
        return (0, 0, 0);
    }
    let std_pick = if matches!(
        std_state,
        DownloadItemState::Skipped | DownloadItemState::Failed
    ) {
        None
    } else {
        std_viable.first()
    };
    if std_pick.is_some_and(|s| s.asset.id == orig_pick.asset.id) {
        return (0, 0, 0);
    }
    let orig_bytes = asset_byte_estimate(&orig_pick.asset, orig_pick.use_preview);
    let std_bytes = std_pick.and_then(|s| asset_byte_estimate(&s.asset, s.use_preview));
    match (orig_bytes, std_bytes) {
        (Some(o), Some(s)) => (1, o.saturating_sub(s), 0),
        (Some(o), None) => (1, o, 0),
        (None, _) => (1, 0, 1),
    }
}
