use super::{
    candidates::{build_candidate_chain, select_viable_candidates, should_use_wxgf_preview},
    plan::{
        classify_message_kind, APP_SUBTYPE_CHANNELS, APP_SUBTYPE_FILE, APP_SUBTYPE_STICKER,
        MSG_TYPE_APP, MSG_TYPE_IMAGE, MSG_TYPE_STICKER, MSG_TYPE_TEXT, MSG_TYPE_VIDEO,
        MSG_TYPE_VOICE,
    },
    render::sanitize_filename,
    types::*,
    zip_stream::{
        compute_stream_crc32, dos_datetime, extract_zip_file_to_new_dir, ZipArchiveStream,
        ZipEntryData, ZipEntrySpec,
    },
};
use crate::{MediaAsset, MediaImagePreview, MediaKind, MediaVariant};
use std::io::{Cursor, Read};

fn fake_asset(
    id: &str,
    kind: MediaKind,
    variant: MediaVariant,
    state: &str,
    bytes: Option<u64>,
    advertised: Option<u64>,
) -> MediaAsset {
    MediaAsset {
        id: id.into(),
        account_id: "acct".into(),
        message_id: Some("msg_1".into()),
        item_id: None,
        kind,
        variant,
        actual_variant: (state == "available").then_some(variant),
        state: state.into(),
        content_type: (state == "available").then_some("image/jpeg".into()),
        byte_length: bytes,
        advertised_byte_length: advertised,
        auto_download_allowed: Some(true),
        sha256: (state == "available").then_some("0".repeat(64)),
        filename: Some("photo.jpg".into()),
        expires_at: None,
        reason: (state == "expired").then_some("media_expired".into()),
        retryable: matches!(state, "pending" | "failed"),
        job_id: None,
        content_url: None,
        animation_frames: None,
        preview: None,
        official_writeback: "complete".into(),
    }
}

#[test]
fn classify_message_kinds_distinguishes_media_and_text_cards() {
    assert_eq!(
        classify_message_kind(MSG_TYPE_TEXT, None),
        DownloadItemKind::Text
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_IMAGE, None),
        DownloadItemKind::Image
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_VIDEO, None),
        DownloadItemKind::Video
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_VOICE, None),
        DownloadItemKind::Voice
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_STICKER, None),
        DownloadItemKind::Sticker
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_APP, Some(APP_SUBTYPE_FILE)),
        DownloadItemKind::File
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_APP, Some(APP_SUBTYPE_STICKER)),
        DownloadItemKind::Sticker
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_APP, Some(APP_SUBTYPE_CHANNELS)),
        DownloadItemKind::Video
    );
    // Link card (49/5) and quoted reply (49/57) render into messages.txt.
    assert_eq!(
        classify_message_kind(MSG_TYPE_APP, Some(5)),
        DownloadItemKind::Text
    );
    assert_eq!(
        classify_message_kind(MSG_TYPE_APP, Some(57)),
        DownloadItemKind::Text
    );
}

#[test]
fn image_original_falls_back_when_original_absent_or_expired() {
    let std_cached = fake_asset(
        "a_std",
        MediaKind::Image,
        MediaVariant::Standard,
        "available",
        Some(420_000),
        Some(420_000),
    );
    let (req, chain) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        std::slice::from_ref(&std_cached),
    );
    let (viable, state, reason) = select_viable_candidates(req, chain, false, false);
    assert_eq!(req, DownloadVariant::Original);
    assert_eq!(state, DownloadItemState::FallbackReady);
    assert_eq!(reason, None);
    assert_eq!(viable[0].variant, DownloadVariant::Standard);
    assert_eq!(
        viable[0].fallback_reason,
        Some(DownloadFallbackReason::OriginalNotOffered)
    );

    let orig_expired = fake_asset(
        "a_orig",
        MediaKind::Image,
        MediaVariant::Original,
        "expired",
        None,
        Some(4_800_000),
    );
    let (req2, chain2) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        &[orig_expired, std_cached],
    );
    let (viable2, state2, _) = select_viable_candidates(req2, chain2, false, false);
    assert_eq!(state2, DownloadItemState::FallbackReady);
    assert_eq!(viable2[0].variant, DownloadVariant::Standard);
    assert_eq!(
        viable2[0].fallback_reason,
        Some(DownloadFallbackReason::OriginalExpired)
    );
}

#[test]
fn video_never_falls_back_to_jpeg_thumbnail() {
    let thumb = fake_asset(
        "v_thumb",
        MediaKind::Video,
        MediaVariant::Thumbnail,
        "available",
        Some(12_000),
        Some(12_000),
    );
    let video_expired = fake_asset(
        "v_norm",
        MediaKind::Video,
        MediaVariant::Normal,
        "expired",
        None,
        Some(8_000_000),
    );
    let (req, chain) = build_candidate_chain(
        DownloadItemKind::Video,
        DownloadQuality::Original,
        &[thumb, video_expired],
    );
    let (viable, state, reason) = select_viable_candidates(req, chain, false, false);
    assert!(viable.is_empty());
    assert_eq!(state, DownloadItemState::Skipped);
    assert_eq!(reason, Some(DownloadItemReason::MediaExpired));
}

#[test]
fn cached_only_and_disconnected_preserve_reasons_and_skip_uncached() {
    let orig_pending = fake_asset(
        "i_orig",
        MediaKind::Image,
        MediaVariant::Original,
        "pending",
        None,
        Some(5_000_000),
    );
    let std_cached = fake_asset(
        "i_std",
        MediaKind::Image,
        MediaVariant::Standard,
        "available",
        Some(300_000),
        Some(300_000),
    );
    let (req, chain) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        &[orig_pending.clone(), std_cached.clone()],
    );
    let (viable, state, _) = select_viable_candidates(req, chain, true, false);
    assert_eq!(state, DownloadItemState::FallbackReady);
    assert_eq!(viable[0].variant, DownloadVariant::Standard);
    assert_eq!(
        viable[0].fallback_reason,
        Some(DownloadFallbackReason::OriginalNotCached)
    );

    // Expired original + cached standard keeps OriginalExpired under cached_only.
    let orig_expired = fake_asset(
        "i_exp",
        MediaKind::Image,
        MediaVariant::Original,
        "expired",
        None,
        Some(5_000_000),
    );
    let (req_e, chain_e) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        &[orig_expired, std_cached],
    );
    let (viable_e, state_e, _) = select_viable_candidates(req_e, chain_e, true, false);
    assert_eq!(state_e, DownloadItemState::FallbackReady);
    assert_eq!(
        viable_e[0].fallback_reason,
        Some(DownloadFallbackReason::OriginalExpired)
    );

    // Pending original + pending standard + cached thumbnail keeps StandardUnavailable.
    let std_pending = fake_asset(
        "i_std_p",
        MediaKind::Image,
        MediaVariant::Standard,
        "pending",
        None,
        Some(300_000),
    );
    let thumb_cached = fake_asset(
        "i_thumb",
        MediaKind::Image,
        MediaVariant::Thumbnail,
        "available",
        Some(15_000),
        Some(15_000),
    );
    let (req_t, chain_t) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        &[orig_pending.clone(), std_pending, thumb_cached],
    );
    let (viable_t, state_t, _) = select_viable_candidates(req_t, chain_t, true, false);
    assert_eq!(state_t, DownloadItemState::FallbackReady);
    assert_eq!(viable_t[0].variant, DownloadVariant::Thumbnail);
    assert_eq!(
        viable_t[0].fallback_reason,
        Some(DownloadFallbackReason::StandardUnavailable)
    );

    // Disconnected account with only pending media skips with media_disconnected.
    let (req_d, chain_d) = build_candidate_chain(
        DownloadItemKind::Image,
        DownloadQuality::Original,
        std::slice::from_ref(&orig_pending),
    );
    let (viable_d, state_d, reason_d) = select_viable_candidates(req_d, chain_d, false, true);
    assert!(viable_d.is_empty());
    assert_eq!(state_d, DownloadItemState::Skipped);
    assert_eq!(reason_d, Some(DownloadItemReason::MediaDisconnected));

    // Unsupported media maps cleanly to typed DownloadItemReason::UnsupportedMedia.
    let unsupported_file = fake_asset(
        "f_unsup",
        MediaKind::File,
        MediaVariant::Original,
        "unsupported",
        None,
        None,
    );
    let (req_u, chain_u) = build_candidate_chain(
        DownloadItemKind::File,
        DownloadQuality::Original,
        &[unsupported_file],
    );
    let (viable_u, state_u, reason_u) = select_viable_candidates(req_u, chain_u, false, false);
    assert!(viable_u.is_empty());
    assert_eq!(state_u, DownloadItemState::Skipped);
    assert_eq!(reason_u, Some(DownloadItemReason::UnsupportedMedia));
}

#[test]
fn voice_encoded_fallback_and_wxgf_preview_guard() {
    let normal_failed = fake_asset(
        "v_norm",
        MediaKind::Voice,
        MediaVariant::Normal,
        "expired",
        None,
        None,
    );
    let encoded_cached = fake_asset(
        "v_enc",
        MediaKind::Voice,
        MediaVariant::Encoded,
        "available",
        Some(4_096),
        Some(4_096),
    );
    let (req, chain) = build_candidate_chain(
        DownloadItemKind::Voice,
        DownloadQuality::Original,
        &[normal_failed, encoded_cached],
    );
    let (viable, state, _) = select_viable_candidates(req, chain, false, false);
    assert_eq!(state, DownloadItemState::FallbackReady);
    assert_eq!(viable[0].variant, DownloadVariant::Encoded);
    assert_eq!(
        viable[0].fallback_reason,
        Some(DownloadFallbackReason::StandardUnavailable)
    );

    let preview = MediaImagePreview {
        source_sha256: "b".repeat(64),
        content_type: "image/png".into(),
        byte_length: 1234,
        sha256: "a".repeat(64),
        filename: "sheet.png".into(),
        content_url: "/v1/accounts/acct/media/st_1/preview".into(),
    };
    let mut sticker = fake_asset(
        "st_1",
        MediaKind::Sticker,
        MediaVariant::Original,
        "available",
        Some(9000),
        Some(9000),
    );
    sticker.content_type = Some("image/gif".into());
    sticker.preview = Some(preview.clone());
    assert!(!should_use_wxgf_preview(&sticker));

    let mut wxgf_image = fake_asset(
        "im_wxgf",
        MediaKind::Image,
        MediaVariant::Original,
        "available",
        Some(9000),
        Some(9000),
    );
    wxgf_image.content_type = Some("image/x-wxgf".into());
    wxgf_image.preview = Some(preview);
    assert!(should_use_wxgf_preview(&wxgf_image));
}

#[test]
fn sanitize_filename_blocks_traversal_and_reserved_names() {
    assert_eq!(sanitize_filename("../../etc/passwd", "bin"), "passwd.bin");
    assert_eq!(
        sanitize_filename(r"C:\secret\report.pdf", "bin"),
        "report.pdf"
    );
    assert_eq!(sanitize_filename("CON.txt", "bin"), "_CON.txt");
    assert_eq!(sanitize_filename("CON .txt", "txt"), "_CON.txt");
    assert_eq!(sanitize_filename("nul.tar.gz", "bin"), "_nul.tar.gz");
    assert_eq!(sanitize_filename("   ...  ", "jpg"), "file.jpg");
    assert_eq!(
        sanitize_filename("bad\0name:*.png", "jpg"),
        "bad_name__.png"
    );
}

#[test]
fn zip_stream_matches_exact_length_and_roundtrips_memory_and_streamed_entries() {
    let text = "Hello WeChat multi-select download!\n"
        .repeat(40)
        .into_bytes();
    let media: Vec<u8> = (0u32..180_000)
        .map(|i| ((i.wrapping_mul(31) ^ (i >> 3)) & 0xff) as u8)
        .collect();
    let media_crc = compute_stream_crc32(Cursor::new(media.clone()), media.len() as u64).unwrap();
    let media_clone = media.clone();
    let mtime = dos_datetime(1_764_800_000);

    let mut stream = ZipArchiveStream::new(vec![
        ZipEntrySpec {
            name: "messages.txt".into(),
            mtime,
            data: ZipEntryData::Memory(text.clone()),
        },
        ZipEntrySpec {
            name: "01_video.mp4".into(),
            mtime,
            data: ZipEntryData::Stream {
                byte_length: media.len() as u64,
                crc32: media_crc,
                opener: Box::new(move || Ok(Box::new(Cursor::new(media_clone)))),
            },
        },
    ])
    .unwrap();

    let expected_len = stream.total_bytes();
    let mut zip_bytes = Vec::new();
    stream.read_to_end(&mut zip_bytes).unwrap();
    assert_eq!(zip_bytes.len() as u64, expected_len);

    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("archive.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let out_dir = dir.path().join("unpacked");
    let extracted = extract_zip_file_to_new_dir(&zip_path, &out_dir).unwrap();
    assert_eq!(extracted.len(), 2);
    assert_eq!(std::fs::read(out_dir.join("messages.txt")).unwrap(), text);
    assert_eq!(std::fs::read(out_dir.join("01_video.mp4")).unwrap(), media);
}

#[test]
fn zip_stream_errors_if_streamed_bytes_fail_crc_mid_read() {
    let media = vec![0xABu8; 4096];
    let bad_crc = crc32fast::hash(&media) ^ 0xFFFF_FFFF;
    let mut stream = ZipArchiveStream::new(vec![ZipEntrySpec {
        name: "01_corrupt.bin".into(),
        mtime: dos_datetime(1_764_800_000),
        data: ZipEntryData::Stream {
            byte_length: media.len() as u64,
            crc32: bad_crc,
            opener: Box::new(move || Ok(Box::new(Cursor::new(media)))),
        },
    }])
    .unwrap();
    let mut out = Vec::new();
    let err = stream.read_to_end(&mut out).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}
