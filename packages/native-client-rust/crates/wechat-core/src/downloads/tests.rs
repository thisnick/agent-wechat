use super::{
    plan::{
        build_candidate_chain, classify_message_kind, sanitize_filename, select_viable_candidates,
        APP_SUBTYPE_CHANNELS, APP_SUBTYPE_FILE, APP_SUBTYPE_STICKER, MSG_TYPE_APP, MSG_TYPE_IMAGE,
        MSG_TYPE_STICKER, MSG_TYPE_TEXT, MSG_TYPE_VIDEO, MSG_TYPE_VOICE,
    },
    types::*,
    zip_stream::{
        compute_stream_crc32, dos_datetime, extract_zip_file_to_new_dir, ZipArchiveStream,
        ZipEntryData, ZipEntrySpec,
    },
};
use crate::{MediaAsset, MediaKind, MediaVariant};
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
    let (viable, state, reason) = select_viable_candidates(req, chain, false);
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
    let (viable2, state2, _) = select_viable_candidates(req2, chain2, false);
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
        MediaKind::Image,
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
    let (viable, state, reason) = select_viable_candidates(req, chain, false);
    assert!(viable.is_empty());
    assert_eq!(state, DownloadItemState::Skipped);
    assert_eq!(reason.as_deref(), Some("media_expired"));
}

#[test]
fn cached_only_falls_back_to_cached_standard_without_fetching_original() {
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
        &[orig_pending, std_cached],
    );
    let (viable, state, _) = select_viable_candidates(req, chain, true);
    assert_eq!(state, DownloadItemState::FallbackReady);
    assert_eq!(viable[0].variant, DownloadVariant::Standard);
    assert_eq!(
        viable[0].fallback_reason,
        Some(DownloadFallbackReason::OriginalNotCached)
    );
}

#[test]
fn sanitize_filename_blocks_traversal_and_reserved_names() {
    assert_eq!(sanitize_filename("../../etc/passwd", "bin"), "passwd.bin");
    assert_eq!(
        sanitize_filename(r"C:\secret\report.pdf", "bin"),
        "report.pdf"
    );
    assert_eq!(sanitize_filename("CON.txt", "bin"), "_CON.txt");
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
