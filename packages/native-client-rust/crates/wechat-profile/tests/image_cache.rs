use md5::{Digest, Md5};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs, io::Cursor};
use wechat_profile::*;

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile) {
    let d = tempfile::tempdir().unwrap();
    for (name, sql) in [
        (
            "contact/contact.db",
            include_str!("../src/layout/contact.db.sql"),
        ),
        (
            "session/session.db",
            include_str!("../src/layout/session.db.sql"),
        ),
        (
            "message/message_0.db",
            include_str!("../src/layout/message_0.db.sql"),
        ),
        (
            "message/media_0.db",
            include_str!("../src/layout/media_0.db.sql"),
        ),
        (
            "message/message_resource.db",
            include_str!("../src/layout/message_resource.db.sql"),
        ),
        (
            "hardlink/hardlink.db",
            include_str!("../src/layout/hardlink.db.sql"),
        ),
        (
            "head_image/head_image.db",
            include_str!("../src/layout/head_image.db.sql"),
        ),
    ] {
        let path = d.path().join("account/db_storage").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        Connection::open(path).unwrap().execute_batch(sql).unwrap();
    }
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    (d, location, keys)
}

fn write_opts() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic-image-cache-intent".into(),
    }
}

fn open_reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            allow_plaintext: true,
            ..Default::default()
        },
    )
    .unwrap()
}

fn synthetic_jpeg(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            ((x * 17 + y * 31) as u8).wrapping_add(seed),
            ((x * 29 + y * 13) as u8).wrapping_add(seed.wrapping_mul(3)),
            ((x * 7 + y * 23) as u8).wrapping_add(seed.wrapping_mul(5)),
        ])
    });
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    let mut bytes = out.into_inner();
    while bytes.len() < 1200 {
        bytes.push(0);
    }
    bytes
}

fn project_image_message(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    sort_seq: i64,
    create_time: i64,
    md5: &str,
) -> SourceMessageId {
    let mut fields = BTreeMap::new();
    for (k, n) in [
        ("local_type", 3i64),
        ("sort_seq", sort_seq),
        ("create_time", create_time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", sort_seq),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), SqlValue::Integer(n.to_string()));
    }
    fields.insert(
        "message_content".into(),
        SqlValue::Text(format!("<msg><img md5=\"{md5}\" hdlength=\"4096\"/></msg>")),
    );
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "self".into(),
            server_message_id: server_id.into(),
            fields,
            packed_other_fields: vec![88, 0],
        },
        &write_opts(),
    )
    .unwrap()
    .source_id
}

#[test]
fn cached_image_resolves_duplicate_original_after_standard_resource_is_written() {
    let (_dir, location, keys) = fixture();
    let opts = write_opts();
    let original = synthetic_jpeg(64, 48, 11);
    let standard = synthetic_jpeg(32, 24, 22);
    let thumbnail = synthetic_jpeg(16, 12, 33);
    let orig_md5 = format!("{:x}", Md5::digest(&original));

    let msg1 = project_image_message(
        &location,
        &keys,
        "peer",
        "9001",
        1001,
        1_700_000_100,
        &orig_md5,
    );
    let orig_written = cache_image_projection(
        &location,
        &keys,
        &msg1,
        "peer",
        ImageQuality::Original,
        &original,
        &opts,
    )
    .unwrap();

    let msg2 = project_image_message(
        &location,
        &keys,
        "peer",
        "9002",
        1002,
        1_700_000_200,
        &orig_md5,
    );
    // Before Message 2 has its own MessageResourceInfo, MD5 lookup finds Message 1's original.
    let before = open_reader(&location, &keys)
        .cached_image(&msg2, ImageQuality::Original)
        .unwrap();
    assert_eq!(before.quality, VerifiedImageQuality::Original);
    assert_eq!(before.media.bytes, original);

    // Caching Message 2's Standard and Thumbnail writes MessageResourceInfo without detail 65537.
    cache_image_projection(
        &location,
        &keys,
        &msg2,
        "peer",
        ImageQuality::Standard,
        &standard,
        &opts,
    )
    .unwrap();
    cache_image_projection(
        &location,
        &keys,
        &msg2,
        "peer",
        ImageQuality::Thumbnail,
        &thumbnail,
        &opts,
    )
    .unwrap();

    let r = open_reader(&location, &keys);
    let orig_after = r.cached_image(&msg2, ImageQuality::Original).unwrap();
    assert_eq!(orig_after.quality, VerifiedImageQuality::Original);
    assert_eq!(orig_after.media.bytes, original);

    let best_after = r.cached_image(&msg2, ImageQuality::Best).unwrap();
    assert_eq!(best_after.quality, VerifiedImageQuality::Original);
    assert_eq!(best_after.media.bytes, original);

    let std_after = r.cached_image(&msg2, ImageQuality::Standard).unwrap();
    assert_eq!(std_after.quality, VerifiedImageQuality::Standard);
    assert_eq!(std_after.media.bytes, standard);

    let thumb_after = r.cached_image(&msg2, ImageQuality::Thumbnail).unwrap();
    assert_eq!(thumb_after.quality, VerifiedImageQuality::Thumbnail);
    assert_eq!(thumb_after.media.bytes, thumbnail);
    drop(r);

    // Once the backing original file is genuinely deleted, Original must return NotCached while
    // Standard and Best still serve Standard.
    fs::remove_file(location.root().join(&orig_written.relative_path)).unwrap();
    let r = open_reader(&location, &keys);
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Original),
        Err(ProfileError::NotCached)
    ));
    let best_missing_orig = r.cached_image(&msg2, ImageQuality::Best).unwrap();
    assert_eq!(best_missing_orig.quality, VerifiedImageQuality::Standard);
    assert_eq!(best_missing_orig.media.bytes, standard);
}

#[test]
fn cached_image_resolves_original_across_multiple_hardlink_rows_and_rejects_mismatch() {
    let (_dir, location, keys) = fixture();
    let opts = write_opts();
    let original = synthetic_jpeg(64, 48, 44);
    let standard = synthetic_jpeg(32, 24, 55);
    let tampered = synthetic_jpeg(64, 48, 99);
    let orig_md5 = format!("{:x}", Md5::digest(&original));

    // Two distinct messages in two chats both cache the same original under separate basenames.
    let msg1 = project_image_message(
        &location,
        &keys,
        "peer_a",
        "9101",
        2001,
        1_700_000_100,
        &orig_md5,
    );
    let w1 = cache_image_projection(
        &location,
        &keys,
        &msg1,
        "peer_a",
        ImageQuality::Original,
        &original,
        &opts,
    )
    .unwrap();
    let msg2 = project_image_message(
        &location,
        &keys,
        "peer_b",
        "9102",
        2002,
        1_700_000_200,
        &orig_md5,
    );
    let w2 = cache_image_projection(
        &location,
        &keys,
        &msg2,
        "peer_b",
        ImageQuality::Original,
        &original,
        &opts,
    )
    .unwrap();

    // Message 3 has the same MD5 and no MessageResourceInfo yet.
    let msg3 = project_image_message(
        &location,
        &keys,
        "peer_b",
        "9103",
        2003,
        1_700_000_300,
        &orig_md5,
    );
    let r = open_reader(&location, &keys);
    let got = r.cached_image(&msg3, ImageQuality::Original).unwrap();
    assert_eq!(got.quality, VerifiedImageQuality::Original);
    assert_eq!(got.media.bytes, original);
    // Standard/Thumbnail still require MessageResourceInfo and never fall back to MD5.
    assert!(matches!(
        r.cached_image(&msg3, ImageQuality::Standard),
        Err(ProfileError::ImageQualityUnavailable)
    ));
    assert!(matches!(
        r.cached_image(&msg3, ImageQuality::Thumbnail),
        Err(ProfileError::ImageQualityUnavailable)
    ));
    drop(r);

    // Caching Standard on Message 3 must still resolve Original across the multiple hardlink rows.
    cache_image_projection(
        &location,
        &keys,
        &msg3,
        "peer_b",
        ImageQuality::Standard,
        &standard,
        &opts,
    )
    .unwrap();
    let r = open_reader(&location, &keys);
    assert_eq!(
        r.cached_image(&msg3, ImageQuality::Original)
            .unwrap()
            .media
            .bytes,
        original
    );
    assert!(matches!(
        r.cached_image(&msg3, ImageQuality::Thumbnail),
        Err(ProfileError::NotCached)
    ));
    drop(r);

    // Corrupting or deleting one copy (in either ordering) does not hide the other verified copy.
    let w1_path = location.root().join(&w1.relative_path);
    let w2_path = location.root().join(&w2.relative_path);
    let orig_w1_dat = fs::read(&w1_path).unwrap();
    let bad_dat = encode_dat_v2(&tampered, keys.image_dat.as_ref().unwrap(), None).unwrap();

    // Missing file on disk for copy 1 -> copy 2 still resolves Original.
    fs::remove_file(&w1_path).unwrap();
    assert_eq!(
        open_reader(&location, &keys)
            .cached_image(&msg3, ImageQuality::Original)
            .unwrap()
            .media
            .bytes,
        original
    );

    // Truncated/corrupt DAT in copy 1 -> copy 2 still resolves Original.
    fs::write(&w1_path, b"not-a-valid-dat").unwrap();
    assert_eq!(
        open_reader(&location, &keys)
            .cached_image(&msg3, ImageQuality::Original)
            .unwrap()
            .media
            .bytes,
        original
    );

    // Tampered valid DAT (wrong MD5) in copy 2 with copy 1 restored -> copy 1 still resolves.
    fs::write(&w1_path, &orig_w1_dat).unwrap();
    fs::write(&w2_path, &bad_dat).unwrap();
    assert_eq!(
        open_reader(&location, &keys)
            .cached_image(&msg3, ImageQuality::Original)
            .unwrap()
            .media
            .bytes,
        original
    );

    // Deleting copy 1 leaves only tampered copy 2: Original fails closed with InvalidMetadata,
    // while Best falls back to Message 3's own verified Standard copy.
    fs::remove_file(&w1_path).unwrap();
    let r = open_reader(&location, &keys);
    assert!(matches!(
        r.cached_image(&msg3, ImageQuality::Original),
        Err(ProfileError::InvalidMetadata)
    ));
    let best_after_tamper = r.cached_image(&msg3, ImageQuality::Best).unwrap();
    assert_eq!(best_after_tamper.quality, VerifiedImageQuality::Standard);
    assert_eq!(best_after_tamper.media.bytes, standard);
    drop(r);

    // Truncating copy 2 (InvalidDat) also fails Original closed while Best still returns Standard.
    fs::write(&w2_path, b"truncated").unwrap();
    let r = open_reader(&location, &keys);
    assert!(matches!(
        r.cached_image(&msg3, ImageQuality::Original),
        Err(ProfileError::InvalidDat)
    ));
    let best_after_corrupt = r.cached_image(&msg3, ImageQuality::Best).unwrap();
    assert_eq!(best_after_corrupt.quality, VerifiedImageQuality::Standard);
    assert_eq!(best_after_corrupt.media.bytes, standard);
}

#[test]
fn cached_image_recovers_duplicate_original_when_own_standard_or_thumbnail_is_corrupt() {
    let (_dir, location, keys) = fixture();
    let opts = write_opts();
    let original = synthetic_jpeg(64, 48, 61);
    let standard = synthetic_jpeg(32, 24, 72);
    let thumbnail = synthetic_jpeg(16, 12, 83);
    let tampered = synthetic_jpeg(64, 48, 94);
    let orig_md5 = format!("{:x}", Md5::digest(&original));

    let msg1 = project_image_message(
        &location,
        &keys,
        "peer",
        "9201",
        3001,
        1_700_000_100,
        &orig_md5,
    );
    let orig_written = cache_image_projection(
        &location,
        &keys,
        &msg1,
        "peer",
        ImageQuality::Original,
        &original,
        &opts,
    )
    .unwrap();

    let msg2 = project_image_message(
        &location,
        &keys,
        "peer",
        "9202",
        3002,
        1_700_000_200,
        &orig_md5,
    );
    let std_written = cache_image_projection(
        &location,
        &keys,
        &msg2,
        "peer",
        ImageQuality::Standard,
        &standard,
        &opts,
    )
    .unwrap();
    let thumb_written = cache_image_projection(
        &location,
        &keys,
        &msg2,
        "peer",
        ImageQuality::Thumbnail,
        &thumbnail,
        &opts,
    )
    .unwrap();

    let orig_path = location.root().join(&orig_written.relative_path);
    let std_path = location.root().join(&std_written.relative_path);
    let thumb_path = location.root().join(&thumb_written.relative_path);
    let saved_thumb = fs::read(&thumb_path).unwrap();

    // Corrupting Message 2's own Thumbnail must not hide the good duplicate Original
    // for Original or Best, while Thumbnail itself still fails closed.
    fs::write(&thumb_path, b"truncated-thumb").unwrap();
    let r = open_reader(&location, &keys);
    let orig = r.cached_image(&msg2, ImageQuality::Original).unwrap();
    assert_eq!(orig.quality, VerifiedImageQuality::Original);
    assert_eq!(orig.media.bytes, original);
    let best = r.cached_image(&msg2, ImageQuality::Best).unwrap();
    assert_eq!(best.quality, VerifiedImageQuality::Original);
    assert_eq!(best.media.bytes, original);
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Thumbnail),
        Err(ProfileError::InvalidDat)
    ));
    drop(r);

    // Restoring Thumbnail and corrupting Message 2's own Standard has the same recovery.
    fs::write(&thumb_path, &saved_thumb).unwrap();
    fs::write(&std_path, b"truncated-standard").unwrap();
    let r = open_reader(&location, &keys);
    let orig = r.cached_image(&msg2, ImageQuality::Original).unwrap();
    assert_eq!(orig.quality, VerifiedImageQuality::Original);
    assert_eq!(orig.media.bytes, original);
    let best = r.cached_image(&msg2, ImageQuality::Best).unwrap();
    assert_eq!(best.quality, VerifiedImageQuality::Original);
    assert_eq!(best.media.bytes, original);
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Standard),
        Err(ProfileError::InvalidDat)
    ));
    drop(r);

    // When no duplicate copy verifies (tampered -> InvalidMetadata, or deleted -> NotCached),
    // both Original and Best return the first error (InvalidDat from the message's own file).
    let bad_dat = encode_dat_v2(&tampered, keys.image_dat.as_ref().unwrap(), None).unwrap();
    fs::write(&orig_path, &bad_dat).unwrap();
    let r = open_reader(&location, &keys);
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Original),
        Err(ProfileError::InvalidDat)
    ));
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Best),
        Err(ProfileError::InvalidDat)
    ));
    drop(r);

    fs::remove_file(&orig_path).unwrap();
    let r = open_reader(&location, &keys);
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Original),
        Err(ProfileError::InvalidDat)
    ));
    assert!(matches!(
        r.cached_image(&msg2, ImageQuality::Best),
        Err(ProfileError::InvalidDat)
    ));
}
