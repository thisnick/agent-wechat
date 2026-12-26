use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use rusqlite::Connection;
use sha2::Sha256;
use std::{collections::BTreeMap, fs, io::Cursor, path::Path};
use wechat_profile::*;
fn fixture() -> tempfile::TempDir {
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
    d
}
fn options() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic-media-intent".into(),
    }
}
fn row(kind: i64) -> MessageProjection {
    let mut f = BTreeMap::new();
    for (k, n) in [
        ("local_type", kind),
        ("sort_seq", 100000),
        ("create_time", 100),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 8),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        f.insert(k.into(), SqlValue::Integer(n.to_string()));
    }
    for (k, v) in [
        ("message_content", "synthetic"),
        ("source", ""),
        ("compress_content", ""),
    ] {
        f.insert(k.into(), SqlValue::Text(v.into()));
    }
    MessageProjection {
        peer: "peer".into(),
        sender: "peer".into(),
        from: "peer".into(),
        to: "self".into(),
        server_message_id: "18446744073709551615".into(),
        fields: f,
        packed_other_fields: vec![88, 0],
    }
}
fn reader(location: ProfileLocation, keys: KeyFile) -> ProfileReader {
    ProfileReader::open(
        location,
        keys,
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            allow_plaintext: true,
            ..Default::default()
        },
    )
    .unwrap()
}
fn hardlink(bytes: &[u8]) -> HardlinkProjection {
    let mut f = RawFields::new();
    for (k, n) in [
        ("md5_hash", 42),
        ("type", 1),
        ("file_size", bytes.len() as i64),
        ("modify_time", 100),
    ] {
        f.insert(k.into(), SqlValue::Integer(n.to_string()));
    }
    f.insert(
        "md5".into(),
        SqlValue::Text(format!("{:x}", Md5::digest(bytes))),
    );
    f.insert("file_name".into(), SqlValue::Text("synthetic.txt".into()));
    f.insert("extra_buffer".into(), SqlValue::Blob(STANDARD.encode([])));
    HardlinkProjection {
        kind: HardlinkKind::File,
        first_directory: "2026-10".into(),
        second_directory: None,
        fields: f,
    }
}
#[test]
fn encoded_voice_uses_destination_namespace_and_conflicts_do_not_replace_bytes() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let applied = apply_message_projection(&location, &keys, &row(34), &o).unwrap();
    let bytes = b"\x02#!SILK_V3\x02\x00ab";
    let a =
        cache_voice_projection(&location, &keys, &applied.source_id, "peer", bytes, &o).unwrap();
    assert!(a.changed);
    assert!(
        !cache_voice_projection(&location, &keys, &applied.source_id, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    assert!(
        cache_voice_projection(&location, &keys, &applied.source_id, "other", bytes, &o).is_err()
    );
    assert!(
        cache_voice_projection(&location, &keys, &applied.source_id, "peer", b"other", &o).is_err()
    );
    let r = reader(location.clone(), keys.clone());
    assert_eq!(
        r.cached_voice(
            &a.database,
            "peer",
            &applied.source_id.local_id,
            Some("18446744073709551615")
        )
        .unwrap()
        .bytes,
        bytes
    );
    drop(r);
    fs::copy(
        d.path().join("account/db_storage/message/media_0.db"),
        d.path().join("account/db_storage/message/media_1.db"),
    )
    .unwrap();
    assert!(matches!(
        cache_voice_projection(&location, &keys, &applied.source_id, "peer", bytes, &o),
        Err(ProfileError::WritesUnsupported)
    ));
}
#[test]
fn file_cache_hardlink_resource_and_avatar_roundtrip_without_opaque_defaults() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let applied = apply_message_projection(&location, &keys, &row(49), &o).unwrap();
    let bytes = b"Synthetic cache payload only\n";
    let path = "msg/file/2026-10/synthetic.txt";
    let hash = hex::encode(Sha256::digest(bytes));
    assert!(publish_cache_file(&location, path, bytes, &hash, &o).unwrap());
    assert!(!publish_cache_file(&location, path, bytes, &hash, &o).unwrap());
    assert!(publish_cache_file(
        &location,
        path,
        b"different",
        &hex::encode(Sha256::digest(b"different")),
        &o
    )
    .is_err());
    assert!(publish_cache_file(&location, "msg/../escape", bytes, &hash, &o).is_err());
    let h = hardlink(bytes);
    let a = apply_hardlink_projection(&location, &keys, &h, &o).unwrap();
    assert!(a.changed);
    assert!(
        !apply_hardlink_projection(&location, &keys, &h, &o)
            .unwrap()
            .changed
    );
    let mut detail = RawFields::new();
    for (k, n) in [
        ("type", 1),
        ("size", bytes.len() as i64),
        ("create_time", 100),
        ("access_time", 0),
        ("status", 1),
    ] {
        detail.insert(k.into(), SqlValue::Integer(n.to_string()));
    }
    detail.insert("data_index".into(), SqlValue::Text("0".into()));
    detail.insert("packed_info".into(), SqlValue::Blob(STANDARD.encode([])));
    let input = MediaResourceProjection {
        source: applied.source_id,
        chat: "peer".into(),
        packed_info: vec![],
        details: vec![detail],
    };
    let first = apply_media_resource_variants(&location, &keys, &input, &o).unwrap();
    assert!(first.changed);
    let next = apply_media_resource_variants(&location, &keys, &input, &o).unwrap();
    assert!(!next.changed);
    assert_eq!(first.message_id, next.message_id);
    assert_eq!(first.detail_ids, next.detail_ids);
    let mut out = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    let png = out.into_inner();
    let avatar = AvatarProjection {
        username: "peer",
        source_url_md5: "00112233445566778899aabbccddeeff",
        bytes: &png,
        update_time: 100,
    };
    assert!(apply_avatar_projection(&location, &keys, &avatar, &o).unwrap());
    assert!(!apply_avatar_projection(&location, &keys, &avatar, &o).unwrap());
    let r = reader(location, keys);
    assert_eq!(
        r.cached_hardlink_file(HardlinkKind::File, &format!("{:x}", Md5::digest(bytes)))
            .unwrap()
            .bytes,
        bytes
    );
    assert_eq!(r.avatar("peer").unwrap().bytes, png);
}
#[test]
fn publication_refuses_symlinks_and_schema_extensions() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let bytes = b"payload";
    let hash = hex::encode(Sha256::digest(bytes));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(d.path(), d.path().join("account/msg")).unwrap();
        assert!(matches!(
            publish_cache_file(&location, "msg/file/x", bytes, &hash, &o),
            Err(ProfileError::UnsupportedFile)
        ));
    }
    let p = d.path().join("account/db_storage/hardlink/hardlink.db");
    Connection::open(p)
        .unwrap()
        .execute_batch("ALTER TABLE file_hardlink_info_v4 ADD COLUMN unknown_field INTEGER")
        .unwrap();
    assert!(matches!(
        apply_hardlink_projection(&location, &keys, &hardlink(bytes), &o),
        Err(ProfileError::UnsupportedSchema(_))
    ));
    assert!(!Path::new(d.path()).join("file/x").exists());
}

#[test]
fn image_quality_requires_message_resource_type_and_encoded_size_binding() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    let o = options();
    fn png(w: u32, h: u32, extra: u8) -> Vec<u8> {
        let mut out = Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(w, h)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        let mut bytes = out.into_inner();
        bytes.resize(1100 + extra as usize, extra);
        bytes
    }
    let original = png(32, 32, 1);
    let standard = png(16, 16, 2);
    let thumbnail = png(8, 8, 3);
    let original_hash = format!("{:x}", Md5::digest(&original));
    let base = "0123456789abcdef0123456789abcdef";
    let directory = format!("{:x}", Md5::digest(b"peer"));
    let mut msg = row(3);
    msg.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!("<msg><img md5=\"{original_hash}\"/></msg>")),
    );
    let applied = apply_message_projection(&location, &keys, &msg, &o).unwrap();
    let mut details = vec![];
    for (suffix, plain, ty) in [
        ("_h", &original, 65537),
        ("", &standard, 131073),
        ("_t", &thumbnail, 262145),
    ] {
        let encoded = encode_dat_v2(plain, keys.image_dat.as_ref().unwrap(), None).unwrap();
        let relative = format!("msg/attach/{directory}/2026-10/Img/{base}{suffix}.dat");
        publish_cache_file(
            &location,
            &relative,
            &encoded,
            &hex::encode(Sha256::digest(&encoded)),
            &o,
        )
        .unwrap();
        let mut detail = RawFields::new();
        for (k, n) in [
            ("type", ty),
            ("size", encoded.len() as i64),
            ("create_time", 100),
            ("access_time", 0),
            ("status", 1),
        ] {
            detail.insert(k.into(), SqlValue::Integer(n.to_string()));
        }
        detail.insert("data_index".into(), SqlValue::Text("0".into()));
        detail.insert("packed_info".into(), SqlValue::Blob(STANDARD.encode([])));
        details.push(detail);
        if suffix != "_t" {
            let mut h = hardlink(plain);
            h.kind = HardlinkKind::Image;
            h.first_directory = directory.clone();
            h.second_directory = Some("2026-10".into());
            h.fields
                .insert("type".into(), SqlValue::Integer("2".into()));
            h.fields.insert(
                "file_name".into(),
                SqlValue::Text(format!("{base}{suffix}.dat")),
            );
            apply_hardlink_projection(&location, &keys, &h, &o).unwrap();
        }
    }
    let mut packed = vec![18, 34, 10, 32];
    packed.extend(base.as_bytes());
    apply_media_resource_variants(
        &location,
        &keys,
        &MediaResourceProjection {
            source: applied.source_id.clone(),
            chat: "peer".into(),
            packed_info: packed,
            details,
        },
        &o,
    )
    .unwrap();
    let r = reader(location.clone(), keys.clone());
    for (quality, verified, expected) in [
        (
            ImageQuality::Original,
            VerifiedImageQuality::Original,
            &original,
        ),
        (
            ImageQuality::Standard,
            VerifiedImageQuality::Standard,
            &standard,
        ),
        (
            ImageQuality::Thumbnail,
            VerifiedImageQuality::Thumbnail,
            &thumbnail,
        ),
    ] {
        let found = r.cached_image(&applied.source_id, quality).unwrap();
        assert_eq!(found.quality, verified);
        assert_eq!(&found.media.bytes, expected);
    }
    drop(r);
    Connection::open(
        location
            .root()
            .join("db_storage/message/message_resource.db"),
    )
    .unwrap()
    .execute(
        "UPDATE MessageResourceDetail SET size=size+1 WHERE type=131073",
        [],
    )
    .unwrap();
    let r = reader(location, keys);
    assert!(matches!(
        r.cached_image(&applied.source_id, ImageQuality::Standard),
        Err(ProfileError::NotCached)
    ));
    assert!(r
        .cached_image(&applied.source_id, ImageQuality::Original)
        .is_ok());
}
#[test]
fn native_md5_hash_matches_public_synthetic_vectors() {
    assert_eq!(
        hardlink_md5_hash("00000000000000000000000000000000").unwrap(),
        924413047
    );
    assert_eq!(
        hardlink_md5_hash("0123456789abcdef0123456789abcdef").unwrap(),
        2977716756
    );
    assert!(hardlink_md5_hash("short").is_err());
}
#[test]
fn jpeg_trailers_survive_official_image_writeback_and_readback() {
    let pixels = image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([(x * 37 + y * 19) as u8, (x * 13) as u8, (y * 31) as u8])
    });
    let mut output = Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(pixels)
        .write_to(&mut output, image::ImageFormat::Jpeg)
        .unwrap();
    let mut bytes = output.into_inner();
    let checksum = Md5::digest(&bytes);
    bytes.extend_from_slice(&0x12345678u64.to_le_bytes());
    bytes.extend_from_slice(&checksum);
    assert_exact_image_cache(&bytes);
}

#[test]
fn wxgf_writeback_and_readback_preserve_original_container_in_every_quality() {
    assert_exact_image_cache(include_bytes!(
        "../../wechat-media/tests/fixtures/static.wxgf"
    ));
}

#[test]
fn animated_webp_with_appended_source_data_survives_official_image_cache() {
    let mut bytes = include_bytes!("../../wechat-media/tests/fixtures/two-frame.webp").to_vec();
    bytes.extend_from_slice(&[0x42; 1200]);
    assert_exact_image_cache(&bytes);
}

fn assert_exact_image_cache(bytes: &[u8]) {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    let o = options();
    let mut message = row(3);
    message.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{:x}\"/></msg>",
            Md5::digest(bytes)
        )),
    );
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    for quality in [
        ImageQuality::Original,
        ImageQuality::Standard,
        ImageQuality::Thumbnail,
    ] {
        let applied =
            cache_image_projection(&location, &keys, &source, "peer", quality, bytes, &o).unwrap();
        let encoded = fs::read(d.path().join("account").join(&applied.relative_path)).unwrap();
        let (decoded, layout) = decode_dat_v2(&encoded, keys.image_dat.as_ref().unwrap()).unwrap();
        assert_eq!(decoded, bytes);
        assert_eq!(
            encode_dat_v2(&decoded, keys.image_dat.as_ref().unwrap(), Some(layout)).unwrap(),
            encoded
        );
        assert_eq!(
            reader(location.clone(), keys.clone())
                .cached_image(&source, quality)
                .unwrap()
                .media
                .bytes,
            bytes
        );
        assert!(
            !cache_image_projection(&location, &keys, &source, "peer", quality, bytes, &o)
                .unwrap()
                .changed
        );
    }
}

#[test]
#[expect(clippy::too_many_lines)]
fn generic_image_variants_and_hardlink_bytes_roundtrip_without_fixture_metadata() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    let o = options();
    fn png(w: u32, extra: u8) -> Vec<u8> {
        let mut out = Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(w, w)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        let mut b = out.into_inner();
        b.resize(1200 + extra as usize, extra);
        b
    }
    let original = png(32, 1);
    let standard = png(16, 2);
    let thumbnail = png(8, 3);
    let mut message = row(3);
    message.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{:x}\"/></msg>",
            Md5::digest(&original)
        )),
    );
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    for (quality, bytes) in [
        (ImageQuality::Thumbnail, &thumbnail),
        (ImageQuality::Original, &original),
        (ImageQuality::Standard, &standard),
    ] {
        assert!(
            cache_image_projection(&location, &keys, &source, "peer", quality, bytes, &o)
                .unwrap()
                .changed
        );
        assert!(
            !cache_image_projection(&location, &keys, &source, "peer", quality, bytes, &o)
                .unwrap()
                .changed
        );
        assert_eq!(
            reader(location.clone(), keys.clone())
                .cached_image(&source, quality)
                .unwrap()
                .media
                .bytes,
            *bytes
        );
    }
    assert!(cache_image_projection(
        &location,
        &keys,
        &source,
        "peer",
        ImageQuality::Original,
        &standard,
        &o
    )
    .is_err());

    // Server-transcoded original (e.g., HEIC delivered as a larger JPEG whose MD5 differs
    // from XML md5) caches under delivered MD5 + MessageResourceDetail type 65537 and reads
    // back via the exact resource join while still rejecting an unbound/tampered _h.dat.
    let transcoded_original = png(40, 9);
    let advertised_heic_md5 = "11111111111111111111111111111111";
    assert_ne!(
        format!("{:x}", Md5::digest(&transcoded_original)),
        advertised_heic_md5
    );
    let mut heic_msg = row(3);
    heic_msg.server_message_id = "78".into();
    heic_msg
        .fields
        .insert("sort_seq".into(), SqlValue::Integer("100500".into()));
    heic_msg
        .fields
        .insert("create_time".into(), SqlValue::Integer("100".into()));
    heic_msg.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{advertised_heic_md5}\" hdlength=\"600\"/></msg>"
        )),
    );
    let heic_source = apply_message_projection(&location, &keys, &heic_msg, &o)
        .unwrap()
        .source_id;
    let applied = cache_image_projection(
        &location,
        &keys,
        &heic_source,
        "peer",
        ImageQuality::Original,
        &transcoded_original,
        &o,
    )
    .unwrap();
    assert!(applied.changed);
    assert!(
        !cache_image_projection(
            &location,
            &keys,
            &heic_source,
            "peer",
            ImageQuality::Original,
            &transcoded_original,
            &o,
        )
        .unwrap()
        .changed
    );
    cache_image_projection(
        &location,
        &keys,
        &heic_source,
        "peer",
        ImageQuality::Standard,
        &standard,
        &o,
    )
    .unwrap();
    let r = reader(location.clone(), keys.clone());
    let orig_cached = r
        .cached_image(&heic_source, ImageQuality::Original)
        .unwrap();
    assert_eq!(orig_cached.quality, VerifiedImageQuality::Original);
    assert_eq!(orig_cached.media.bytes, transcoded_original);
    let best_cached = r.cached_image(&heic_source, ImageQuality::Best).unwrap();
    assert_eq!(best_cached.quality, VerifiedImageQuality::Original);
    assert_eq!(best_cached.media.bytes, transcoded_original);
    let std_cached = r
        .cached_image(&heic_source, ImageQuality::Standard)
        .unwrap();
    assert_eq!(std_cached.quality, VerifiedImageQuality::Standard);
    assert_eq!(std_cached.media.bytes, standard);
    drop(r);
    // Corrupting the type 65537 resource size invalidates Original verification (filename suffix alone is insufficient).
    Connection::open(
        location
            .root()
            .join("db_storage/message/message_resource.db"),
    )
    .unwrap()
    .execute(
        "UPDATE MessageResourceDetail SET size=size+1 WHERE type=65537 AND size=?1",
        [applied.encoded_bytes as i64],
    )
    .unwrap();
    let r = reader(location.clone(), keys.clone());
    assert!(matches!(
        r.cached_image(&heic_source, ImageQuality::Original),
        Err(ProfileError::NotCached)
    ));
    // Best falls back to Standard when Original's resource binding is broken.
    let best_after_corrupt = r.cached_image(&heic_source, ImageQuality::Best).unwrap();
    assert_eq!(best_after_corrupt.quality, VerifiedImageQuality::Standard);
    assert_eq!(best_after_corrupt.media.bytes, standard);
    assert_eq!(
        r.cached_image(&heic_source, ImageQuality::Standard)
            .unwrap()
            .media
            .bytes,
        standard
    );
    drop(r);

    // Restoring size but setting status=0 (pending) must also not verify as Original.
    Connection::open(
        location
            .root()
            .join("db_storage/message/message_resource.db"),
    )
    .unwrap()
    .execute(
        "UPDATE MessageResourceDetail SET size=?1, status=0 WHERE type=65537 AND size=?2",
        [
            applied.encoded_bytes as i64,
            applied.encoded_bytes as i64 + 1,
        ],
    )
    .unwrap();
    let r = reader(location.clone(), keys.clone());
    assert!(matches!(
        r.cached_image(&heic_source, ImageQuality::Original),
        Err(ProfileError::NotCached)
    ));
    drop(r);

    // Messages with omitted or empty md5="" also write and read back via the exact 65537 resource join.
    for (idx, (sid, xml)) in [
        ("7801", "<msg><img hdlength=\"600\"/></msg>"),
        ("7802", "<msg><img md5=\"\" hdlength=\"600\"/></msg>"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut msg = row(3);
        msg.server_message_id = sid.into();
        msg.fields.insert(
            "sort_seq".into(),
            SqlValue::Integer((100600 + idx as i64).to_string()),
        );
        msg.fields
            .insert("create_time".into(), SqlValue::Integer("100".into()));
        msg.fields
            .insert("message_content".into(), SqlValue::Text(xml.into()));
        let src = apply_message_projection(&location, &keys, &msg, &o)
            .unwrap()
            .source_id;
        cache_image_projection(
            &location,
            &keys,
            &src,
            "peer",
            ImageQuality::Original,
            &transcoded_original,
            &o,
        )
        .unwrap();
        let r = reader(location.clone(), keys.clone());
        let got = r.cached_image(&src, ImageQuality::Original).unwrap();
        assert_eq!(got.quality, VerifiedImageQuality::Original);
        assert_eq!(got.media.bytes, transcoded_original);
        let best = r.cached_image(&src, ImageQuality::Best).unwrap();
        assert_eq!(best.quality, VerifiedImageQuality::Original);
        assert_eq!(best.media.bytes, transcoded_original);
    }
}

#[test]
fn image_dat_identity_derivation_uses_hex_ascii_and_bit_shift_xor() {
    let bytes = vec![42; 1200];
    for (uin, aes, xor) in [
        (0, *b"39596593354ebe66", 0),
        (7, *b"1580fc73f5b64d25", 7),
        (256, *b"12486d7fb49572d0", 128),
        (512, *b"6c1962b6cbed93fb", 128),
        (1024, *b"af7a54baad62d3ac", 128),
        (2048, *b"5f5c6fc5b160caa1", 0),
        (u32::MAX, *b"705b42d935a58cea", 255),
    ] {
        let derived = ImageDatKey::derive(uin, "synthetic_self").unwrap();
        assert_eq!(
            encode_dat_v2(&bytes, &derived, None).unwrap(),
            encode_dat_v2(&bytes, &ImageDatKey::new(aes, xor), None).unwrap()
        );
    }
    assert!(ImageDatKey::derive(7, "").is_err());
}
#[test]
fn managed_layout_marker_upgrade_is_explicit_known_empty_and_idempotent() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    assert!(ensure_managed_layout_version(&location, &keys, &o).unwrap());
    assert!(!ensure_managed_layout_version(&location, &keys, &o).unwrap());
    Connection::open(d.path().join("account/db_storage/hardlink/hardlink.db"))
        .unwrap()
        .execute(
            "UPDATE db_info SET ValueInt64=3 WHERE Key='table_version'",
            [],
        )
        .unwrap();
    assert!(matches!(
        ensure_managed_layout_version(&location, &keys, &o),
        Err(ProfileError::InvalidMetadata)
    ));
}

fn attachment_row(title: &str, extension: &str, bytes: &[u8]) -> MessageProjection {
    let mut message = row((6i64 << 32) | 49);
    message.fields.insert("message_content".into(), SqlValue::Text(format!(
        "<msg><appmsg><title>{title}</title><type>6</type><appattach><totallen>{}</totallen><fileext>{extension}</fileext></appattach><md5>{:x}</md5></appmsg></msg>", bytes.len(), Md5::digest(bytes))));
    message
}
fn resource_db(d: &tempfile::TempDir) -> Connection {
    Connection::open(
        d.path()
            .join("account/db_storage/message/message_resource.db"),
    )
    .unwrap()
}
#[test]
fn file_resources_bind_original_and_local_names_and_replay_without_duplication() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let bytes = b"synthetic ordinary file payload\n";
    let source = apply_message_projection(
        &location,
        &keys,
        &attachment_row("a&amp;b.PDF", "PDF", bytes),
        &o,
    )
    .unwrap()
    .source_id;
    let first = cache_file_projection(&location, &keys, &source, "peer", bytes, &o).unwrap();
    assert!(first.changed);
    assert!(first.relative_path.starts_with("msg/file/1970-01/"));
    assert!(first.relative_path.ends_with("_a&b.PDF"));
    let db = resource_db(&d);
    let info: (i64,i64,String,i64,i64) = db.query_row("SELECT i.message_local_type,i.message_svr_id,n.user_name,i.message_local_id,i.message_origin_source FROM MessageResourceInfo i JOIN ChatName2Id n ON n.rowid=i.chat_id",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(
        info,
        (
            (6i64 << 32) | 49,
            -1,
            "peer".into(),
            source.local_id.parse().unwrap(),
            2
        )
    );
    let detail: (i64, i64, i64, String, Vec<u8>) = db
        .query_row(
            "SELECT type,size,status,data_index,packed_info FROM MessageResourceDetail",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (detail.0, detail.1, detail.2, detail.3.as_str()),
        (0x330003, bytes.len() as i64, 1, "0")
    );
    let name = first.relative_path.rsplit('/').next().unwrap();
    let mut expected = vec![10, (2 + 7 + 2 + name.len()) as u8, 10, 7];
    expected.extend(b"a&b.PDF");
    expected.extend([18, name.len() as u8]);
    expected.extend(name.as_bytes());
    assert_eq!(detail.4, expected);
    assert!(
        !cache_file_projection(&location, &keys, &source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM MessageResourceDetail", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.execute("UPDATE MessageResourceDetail SET access_time=999", [])
        .unwrap();
    let hardlink_db =
        Connection::open(d.path().join("account/db_storage/hardlink/hardlink.db")).unwrap();
    hardlink_db
        .execute("UPDATE file_hardlink_info_v4 SET modify_time=777", [])
        .unwrap();
    assert!(
        !cache_file_projection(&location, &keys, &source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    assert_eq!(
        db.query_row("SELECT access_time FROM MessageResourceDetail", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        999
    );
    assert_eq!(
        hardlink_db
            .query_row("SELECT modify_time FROM file_hardlink_info_v4", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        777
    );
    assert!(cache_file_projection(&location, &keys, &source, "peer", b"other", &o).is_err());
    assert_eq!(
        reader(location, keys)
            .cached_hardlink_file(HardlinkKind::File, &format!("{:x}", Md5::digest(bytes)))
            .unwrap()
            .bytes,
        bytes
    );
}
#[test]
fn a_file_payload_projects_like_bytes_and_is_verified_without_loading_it() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    // Several read steps long and not a multiple of one.
    let bytes: Vec<u8> = (0..700_001).map(|i| (i * 31 % 251) as u8).collect();
    let source = apply_message_projection(
        &location,
        &keys,
        &attachment_row("large.bin", "bin", &bytes),
        &o,
    )
    .unwrap()
    .source_id;
    let staged = d.path().join("staged-source");
    fs::write(&staged, &bytes).unwrap();
    let payload = MediaPayload::File {
        path: &staged,
        length: bytes.len() as u64,
    };
    let first =
        cache_file_projection_payload(&location, &keys, &source, "peer", payload, &o).unwrap();
    assert!(first.changed);
    assert_eq!(first.plaintext_bytes, bytes.len());
    // The same bytes from memory are already there.
    assert!(
        !cache_file_projection(&location, &keys, &source, "peer", &bytes, &o)
            .unwrap()
            .changed
    );
    let md5 = format!("{:x}", Md5::digest(&bytes));
    let verified = reader(location.clone(), keys.clone())
        .verified_hardlink_file(HardlinkKind::File, &md5)
        .unwrap();
    assert_eq!(verified.byte_length, bytes.len() as u64);
    assert_eq!(verified.md5, md5);
    assert_eq!(verified.sha256, hex::encode(Sha256::digest(&bytes)));
    assert_eq!(fs::read(&verified.path).unwrap(), bytes);
    // A staged file that no longer matches the message is refused before any write.
    fs::write(&staged, b"changed").unwrap();
    assert!(cache_file_projection_payload(&location, &keys, &source, "peer", payload, &o).is_err());
    // A changed profile file is not reported as verified.
    let mut changed = bytes.clone();
    changed[0] ^= 1;
    fs::write(&verified.path, &changed).unwrap();
    assert!(reader(location, keys)
        .verified_hardlink_file(HardlinkKind::File, &md5)
        .is_err());
}
#[test]
fn pending_file_resource_adds_only_local_name_and_preserves_access_time() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let bytes = b"synthetic";
    let source =
        apply_message_projection(&location, &keys, &attachment_row("a.txt", "txt", bytes), &o)
            .unwrap()
            .source_id;
    let mut detail = RawFields::new();
    for (key, n) in [
        ("type", 0x390003),
        ("size", bytes.len() as i64),
        ("create_time", 100),
        ("access_time", 123),
        ("status", 0),
    ] {
        detail.insert(key.into(), SqlValue::Integer(n.to_string()));
    }
    detail.insert("data_index".into(), SqlValue::Text("0".into()));
    detail.insert(
        "packed_info".into(),
        SqlValue::Blob(STANDARD.encode([10, 7, 10, 5, b'a', b'.', b't', b'x', b't'])),
    );
    let applied = apply_media_resource_variants(
        &location,
        &keys,
        &MediaResourceProjection {
            source: source.clone(),
            chat: "peer".into(),
            packed_info: vec![],
            details: vec![detail],
        },
        &o,
    )
    .unwrap();
    assert!(
        cache_file_projection(&location, &keys, &source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    let db = resource_db(&d);
    assert_eq!(
        db.query_row(
            "SELECT resource_id,status,size,access_time FROM MessageResourceDetail",
            [],
            |r| Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?
            ))
        )
        .unwrap(),
        (applied.detail_ids[0], 1, bytes.len() as i64, 123)
    );
    assert!(
        !cache_file_projection(&location, &keys, &source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
}
fn movie_container_fixture(brand: Option<&[u8; 4]>, media: &[u8]) -> Vec<u8> {
    // Container-shape fixtures; core encoder tests cover playable source streams.
    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(payload);
        bytes
    }
    let mut bytes = Vec::new();
    if let Some(brand) = brand {
        bytes.extend(atom(b"ftyp", &[brand.as_slice(), &[0; 4]].concat()));
    }
    bytes.extend(atom(b"moov", &[0; 8]));
    bytes.extend(atom(b"mdat", media));
    bytes
}
#[test]
fn video_resource_variants_share_basename_and_preserve_other_variants() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let normal = movie_container_fixture(Some(b"isom"), b"normal");
    let original = movie_container_fixture(None, b"legacy original");
    let mut jpeg = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let mut message = row(43);
    message.fields.insert("message_content".into(),SqlValue::Text(format!("<msg><videomsg length=\"{}\" md5=\"{:x}\" rawlength=\"{}\" rawmd5=\"{:x}\" cdnthumblength=\"{}\"/></msg>",normal.len(),Md5::digest(&normal),original.len(),Md5::digest(&original),jpeg.len())));
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    let a = cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Normal,
        &normal,
        &o,
    )
    .unwrap();
    let b = cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Original,
        &original,
        &o,
    )
    .unwrap();
    let c = cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Thumbnail,
        &jpeg,
        &o,
    )
    .unwrap();
    assert_eq!(
        a.relative_path.strip_suffix(".mp4"),
        b.relative_path.strip_suffix("_raw.mp4")
    );
    assert_eq!(
        a.relative_path.strip_suffix(".mp4"),
        c.relative_path.strip_suffix(".jpg")
    );
    assert!(
        !cache_video_projection(
            &location,
            &keys,
            &source,
            "peer",
            VideoQuality::Normal,
            &normal,
            &o
        )
        .unwrap()
        .changed
    );
    assert!(cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Original,
        &normal,
        &o
    )
    .is_err());
    assert!(cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Thumbnail,
        &normal,
        &o
    )
    .is_err());
    // Verified server-selected bytes cannot replace a cache bound to the
    // message's original normal-video identity.
    let selected = movie_container_fixture(Some(b"isom"), b"selected normal response");
    assert!(cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Normal,
        &selected,
        &o
    )
    .is_err());
    assert_eq!(
        fs::read(d.path().join("account").join(&a.relative_path)).unwrap(),
        normal
    );
    let db = resource_db(&d);
    let types = db
        .prepare("SELECT type,size,status FROM MessageResourceDetail ORDER BY type")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        types,
        vec![
            (65538, original.len() as i64, 1),
            (131074, normal.len() as i64, 1),
            (196610, jpeg.len() as i64, 1)
        ]
    );
    let hardlinks =
        Connection::open(d.path().join("account/db_storage/hardlink/hardlink.db")).unwrap();
    assert_eq!(hardlinks.query_row("SELECT count(*) FROM video_hardlink_info_v4 WHERE type=3 AND dir2=0 AND length(extra_buffer)=0",[],|r|r.get::<_,i64>(0)).unwrap(),3);
    let reader = reader(location, keys);
    for bytes in [normal.as_slice(), original.as_slice(), jpeg.as_slice()] {
        assert_eq!(
            reader
                .cached_hardlink_file(HardlinkKind::Video, &format!("{:x}", Md5::digest(bytes)))
                .unwrap()
                .bytes,
            bytes
        );
    }
    assert_eq!(
        reader
            .cached_hardlink_file(
                HardlinkKind::Video,
                &format!("{:x}", Md5::digest(&original))
            )
            .unwrap()
            .media_type,
        "video/quicktime"
    );
}
#[test]
fn malformed_attachment_metadata_does_not_create_cache_or_resource_rows() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let mut message = attachment_row("../bad.txt", "txt", b"synthetic");
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    assert!(cache_file_projection(&location, &keys, &source, "peer", b"synthetic", &o).is_err());
    assert!(!d.path().join("account/msg").exists());
    message.server_message_id = "100".into();
    message
        .fields
        .insert("sort_seq".into(), SqlValue::Integer("101000".into()));
    message.fields.insert(
        "message_content".into(),
        SqlValue::Text(
            "<!DOCTYPE msg [<!ENTITY x 'bad'>]><msg><appmsg><title>&x;</title></appmsg></msg>"
                .into(),
        ),
    );
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    assert!(cache_file_projection(&location, &keys, &source, "peer", b"synthetic", &o).is_err());
    assert_eq!(
        resource_db(&d)
            .query_row("SELECT count(*) FROM MessageResourceInfo", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn file_resource_categories_match_supported_registry_and_generic_fallback() {
    for (extension, expected) in [
        ("ZIP", 0x10003),
        ("wav", 0xb0003),
        ("dmg", 0x150003),
        ("pkg", 0x160003),
        ("exe", 0x170003),
        ("bat", 0x180003),
        ("CSV", 0x1f0003),
        ("numbers", 0x200003),
        ("ods", 0x210003),
        ("ppsx", 0x290003),
        ("key", 0x2a0003),
        ("odp", 0x2b0003),
        ("PDF", 0x330003),
        ("docm", 0x340003),
        ("pages", 0x350003),
        ("wps", 0x360003),
        ("odt", 0x370003),
        ("rtf", 0x380003),
        ("txt", 0x390003),
        ("cpp", 0x3a0003),
        ("mp4", 3),
        ("", 3),
        ("unknown", 3),
    ] {
        assert_eq!(file_resource_type(extension), expected);
    }
}

#[test]
fn exact_completed_resource_aliases_are_replays_and_divergent_aliases_stay_blocked() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let bytes = b"synthetic completed file";
    let source = apply_message_projection(
        &location,
        &keys,
        &attachment_row("report.pdf", "pdf", bytes),
        &o,
    )
    .unwrap()
    .source_id;
    cache_file_projection(&location, &keys, &source, "peer", bytes, &o).unwrap();
    let db = resource_db(&d);
    db.execute_batch("INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) SELECT chat_id,sender_id,message_local_type,message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info FROM MessageResourceInfo LIMIT 1").unwrap();
    let alias = db.last_insert_rowid();
    db.execute("INSERT INTO MessageResourceDetail(message_id,type,size,create_time,access_time,status,data_index,packed_info) SELECT ?1,type,size,create_time,access_time,status,data_index,packed_info FROM MessageResourceDetail LIMIT 1",[alias]).unwrap();
    let ids = db
        .prepare("SELECT resource_id FROM MessageResourceDetail ORDER BY resource_id")
        .unwrap()
        .query_map([], |r| r.get::<_, i64>(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        !cache_file_projection(&location, &keys, &source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    db.execute(
        "UPDATE MessageResourceDetail SET status=0 WHERE message_id=?1",
        [alias],
    )
    .unwrap();
    assert!(cache_file_projection(&location, &keys, &source, "peer", bytes, &o).is_err());
    db.execute(
        "UPDATE MessageResourceDetail SET status=1,access_time=1 WHERE message_id=?1",
        [alias],
    )
    .unwrap();
    assert!(cache_file_projection(&location, &keys, &source, "peer", bytes, &o).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM MessageResourceInfo", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.prepare("SELECT resource_id FROM MessageResourceDetail ORDER BY resource_id")
            .unwrap()
            .query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap(),
        ids
    );
}

#[test]
fn wecom_video_thumbnail_writeback_uses_tpthumblength_when_cdnthumblength_is_zero() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let mut jpeg = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(4, 3)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let mut message = row(43);
    message.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><videomsg length=\"128\" md5=\"{:x}\" cdnthumblength=\"0\" tpthumblength=\"{}\" tpthumburl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=vt\" tpauthkey=\"3044020100\"/></msg>",
            Md5::digest(b"synthetic-video"),
            jpeg.len()
        )),
    );
    let source = apply_message_projection(&location, &keys, &message, &o)
        .unwrap()
        .source_id;
    let applied = cache_video_projection(
        &location,
        &keys,
        &source,
        "peer",
        VideoQuality::Thumbnail,
        &jpeg,
        &o,
    )
    .unwrap();
    assert!(applied.changed);
    assert_eq!(
        fs::read(d.path().join("account").join(&applied.relative_path)).unwrap(),
        jpeg
    );
    let mut wrong_jpeg = Cursor::new(vec![]);
    let wrong_img = image::RgbImage::from_fn(32, 32, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x ^ y) * 13) as u8])
    });
    image::DynamicImage::ImageRgb8(wrong_img)
        .write_to(&mut wrong_jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let wrong_jpeg = wrong_jpeg.into_inner();
    assert_ne!(wrong_jpeg.len(), jpeg.len());
    assert!(matches!(
        cache_video_projection(
            &location,
            &keys,
            &source,
            "peer",
            VideoQuality::Thumbnail,
            &wrong_jpeg,
            &o,
        ),
        Err(ProfileError::InvalidMetadata)
    ));
}

#[test]
fn message_security_mirrors_to_file_and_video_resource_rows_in_either_order() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let mut risk = MessageSecurity::default();
    risk.risk_file_flag = Some(4);
    risk.risk_warning_url = Some("https://example.invalid/w".into());

    // Order 1: security check arrives BEFORE file is cached -> cache populates field 1.
    let bytes = b"synthetic flagged file\n";
    let file_source = apply_message_projection(
        &location,
        &keys,
        &attachment_row("flagged.pdf", "pdf", bytes),
        &o,
    )
    .unwrap()
    .source_id;
    assert!(apply_message_security(&location, &keys, "peer", &file_source, &risk, &o).unwrap());
    assert!(
        cache_file_projection(&location, &keys, &file_source, "peer", bytes, &o)
            .unwrap()
            .changed
    );
    let db = resource_db(&d);
    let file_packed: Vec<u8> = db
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=?1",
            [file_source.local_id.parse::<i64>().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!file_packed.is_empty());
    assert_eq!(file_packed[0], 0x0a);
    // Replay of file cache preserves field 1 without error.
    assert!(
        !cache_file_projection(&location, &keys, &file_source, "peer", bytes, &o)
            .unwrap()
            .changed
    );

    // Order 2: video thumbnail cached BEFORE security check -> security check adds field 1
    // alongside field 2 basename, and a subsequent second quality + replay keep field 1.
    let normal = movie_container_fixture(Some(b"isom"), b"video-sec-normal");
    let mut jpeg = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(4, 3)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let mut video_msg = row(43);
    video_msg.server_message_id = "4242".into();
    video_msg
        .fields
        .insert("sort_seq".into(), SqlValue::Integer("101000".into()));
    video_msg.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><videomsg length=\"{}\" md5=\"{:x}\" cdnthumblength=\"{}\"/></msg>",
            normal.len(),
            Md5::digest(&normal),
            jpeg.len()
        )),
    );
    let video_source = apply_message_projection(&location, &keys, &video_msg, &o)
        .unwrap()
        .source_id;
    assert!(cache_video_projection(
        &location,
        &keys,
        &video_source,
        "peer",
        VideoQuality::Thumbnail,
        &jpeg,
        &o,
    )
    .unwrap()
    .changed);
    let before_video_packed: Vec<u8> = db
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=?1",
            [video_source.local_id.parse::<i64>().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before_video_packed[0], 0x12);
    assert!(apply_message_security(&location, &keys, "peer", &video_source, &risk, &o).unwrap());
    let after_video_packed: Vec<u8> = db
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=?1",
            [video_source.local_id.parse::<i64>().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after_video_packed[0], 0x0a);
    assert!(after_video_packed.ends_with(&before_video_packed));
    assert!(cache_video_projection(
        &location,
        &keys,
        &video_source,
        "peer",
        VideoQuality::Normal,
        &normal,
        &o,
    )
    .unwrap()
    .changed);
    assert!(!cache_video_projection(
        &location,
        &keys,
        &video_source,
        "peer",
        VideoQuality::Thumbnail,
        &jpeg,
        &o,
    )
    .unwrap()
    .changed);
    let final_video_packed: Vec<u8> = db
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=?1",
            [video_source.local_id.parse::<i64>().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(final_video_packed, after_video_packed);
}
