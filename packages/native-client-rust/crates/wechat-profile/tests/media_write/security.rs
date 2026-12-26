use super::*;

fn sample_risk(flag: i32, url: &str) -> MessageSecurity {
    let mut risk = MessageSecurity::default();
    risk.risk_file_flag = Some(flag);
    risk.risk_warning_url = Some(url.into());
    risk
}

fn resource_packed(d: &tempfile::TempDir, source: &SourceMessageId) -> Vec<u8> {
    resource_db(d)
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=?1",
            [source.local_id.parse::<i64>().unwrap()],
            |r| r.get(0),
        )
        .unwrap()
}

fn synthetic_png(width: u32, extra: u8) -> Vec<u8> {
    let mut out = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(width, width)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    let mut bytes = out.into_inner();
    bytes.resize(1200 + extra as usize, extra);
    bytes
}

#[test]
fn file_resource_rows_mirror_security_in_either_order() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let risk = sample_risk(4, "https://example.invalid/w");

    // Order 1: security check arrives BEFORE file is cached -> cache populates field 1.
    let first_bytes = b"synthetic flagged file\n";
    let first_source = apply_message_projection(
        &location,
        &keys,
        &attachment_row("flagged.pdf", "pdf", first_bytes),
        &o,
    )
    .unwrap()
    .source_id;
    assert!(apply_message_security(&location, &keys, "peer", &first_source, &risk, &o).unwrap());
    assert!(
        cache_file_projection(&location, &keys, &first_source, "peer", first_bytes, &o)
            .unwrap()
            .changed
    );
    let first_packed = resource_packed(&d, &first_source);
    assert_eq!(first_packed.first(), Some(&0x0a));
    assert!(
        !cache_file_projection(&location, &keys, &first_source, "peer", first_bytes, &o)
            .unwrap()
            .changed
    );

    // Order 2: file cached BEFORE security check -> security adds field 1 to empty packed_info
    // and replaying cache_file_projection preserves field 1 without error.
    let second_bytes = b"existing cached file\n";
    let mut second_msg = attachment_row("cached.pdf", "pdf", second_bytes);
    second_msg.server_message_id = "4241".into();
    second_msg
        .fields
        .insert("sort_seq".into(), SqlValue::Integer("100500".into()));
    let second_source = apply_message_projection(&location, &keys, &second_msg, &o)
        .unwrap()
        .source_id;
    assert!(
        cache_file_projection(&location, &keys, &second_source, "peer", second_bytes, &o)
            .unwrap()
            .changed
    );
    assert!(resource_packed(&d, &second_source).is_empty());
    assert!(apply_message_security(&location, &keys, "peer", &second_source, &risk, &o).unwrap());
    let second_packed = resource_packed(&d, &second_source);
    assert_eq!(second_packed, first_packed);
    assert!(
        !cache_file_projection(&location, &keys, &second_source, "peer", second_bytes, &o)
            .unwrap()
            .changed
    );
}

#[test]
fn video_resource_rows_mirror_security_across_qualities() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let risk = sample_risk(4, "https://example.invalid/v");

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
    let source = apply_message_projection(&location, &keys, &video_msg, &o)
        .unwrap()
        .source_id;
    assert!(
        cache_video_projection(
            &location,
            &keys,
            &source,
            "peer",
            VideoQuality::Thumbnail,
            &jpeg,
            &o,
        )
        .unwrap()
        .changed
    );
    let before = resource_packed(&d, &source);
    assert_eq!(before.first(), Some(&0x12));
    assert!(apply_message_security(&location, &keys, "peer", &source, &risk, &o).unwrap());
    let after = resource_packed(&d, &source);
    assert_eq!(after.first(), Some(&0x0a));
    assert!(after.ends_with(&before));
    assert!(
        cache_video_projection(
            &location,
            &keys,
            &source,
            "peer",
            VideoQuality::Normal,
            &normal,
            &o,
        )
        .unwrap()
        .changed
    );
    assert!(
        !cache_video_projection(
            &location,
            &keys,
            &source,
            "peer",
            VideoQuality::Thumbnail,
            &jpeg,
            &o,
        )
        .unwrap()
        .changed
    );
    assert_eq!(resource_packed(&d, &source), after);
}

#[test]
fn image_resource_rows_mirror_security_and_read_back_in_either_order() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    let o = options();
    let risk = sample_risk(3, "https://example.invalid/img");
    let thumb = synthetic_png(2, 10);
    let std_img = synthetic_png(4, 20);

    // Order 1: security check BEFORE image cache -> field 1 populated and ProfileReader reads it.
    let mut img1 = row(3);
    img1.server_message_id = "5101".into();
    img1.fields
        .insert("sort_seq".into(), SqlValue::Integer("102000".into()));
    img1.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{:x}\"/></msg>",
            Md5::digest(&std_img)
        )),
    );
    let img1_source = apply_message_projection(&location, &keys, &img1, &o)
        .unwrap()
        .source_id;
    assert!(apply_message_security(&location, &keys, "peer", &img1_source, &risk, &o).unwrap());
    assert!(
        cache_image_projection(
            &location,
            &keys,
            &img1_source,
            "peer",
            ImageQuality::Thumbnail,
            &thumb,
            &o,
        )
        .unwrap()
        .changed
    );
    assert_eq!(resource_packed(&d, &img1_source).first(), Some(&0x0a));
    assert_eq!(
        reader(location.clone(), keys.clone())
            .cached_image(&img1_source, ImageQuality::Thumbnail)
            .unwrap()
            .media
            .bytes,
        thumb
    );

    // Order 2: thumbnail cached BEFORE security check -> security adds field 1 ->
    // caching Standard preserves field 1 and ProfileReader reads both qualities cleanly.
    let mut img2 = row(3);
    img2.server_message_id = "5102".into();
    img2.fields
        .insert("sort_seq".into(), SqlValue::Integer("103000".into()));
    img2.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{:x}\"/></msg>",
            Md5::digest(&std_img)
        )),
    );
    let img2_source = apply_message_projection(&location, &keys, &img2, &o)
        .unwrap()
        .source_id;
    assert!(
        cache_image_projection(
            &location,
            &keys,
            &img2_source,
            "peer",
            ImageQuality::Thumbnail,
            &thumb,
            &o,
        )
        .unwrap()
        .changed
    );
    let img2_before = resource_packed(&d, &img2_source);
    assert_eq!(img2_before.first(), Some(&0x12));
    assert!(apply_message_security(&location, &keys, "peer", &img2_source, &risk, &o).unwrap());
    let img2_after = resource_packed(&d, &img2_source);
    assert_eq!(img2_after.first(), Some(&0x0a));
    assert!(img2_after.ends_with(&img2_before));
    assert!(
        cache_image_projection(
            &location,
            &keys,
            &img2_source,
            "peer",
            ImageQuality::Standard,
            &std_img,
            &o,
        )
        .unwrap()
        .changed
    );
    assert_eq!(resource_packed(&d, &img2_source), img2_after);
    let r = reader(location, keys);
    assert_eq!(
        r.cached_image(&img2_source, ImageQuality::Thumbnail)
            .unwrap()
            .media
            .bytes,
        thumb
    );
    assert_eq!(
        r.cached_image(&img2_source, ImageQuality::Standard)
            .unwrap()
            .media
            .bytes,
        std_img
    );
}

#[test]
fn image_cache_ignores_and_preserves_unknown_packed_info_fields() {
    let d = fixture();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    let mut keys = KeyFile::empty("account");
    keys.image_dat = Some(ImageDatKey::new([7; 16], 19));
    let o = options();
    let thumb = synthetic_png(2, 11);
    let std_img = synthetic_png(4, 22);

    let mut img = row(3);
    img.server_message_id = "5103".into();
    img.fields
        .insert("sort_seq".into(), SqlValue::Integer("104000".into()));
    img.fields.insert(
        "message_content".into(),
        SqlValue::Text(format!(
            "<msg><img md5=\"{:x}\"/></msg>",
            Md5::digest(&std_img)
        )),
    );
    let source = apply_message_projection(&location, &keys, &img, &o)
        .unwrap()
        .source_id;
    assert!(
        cache_image_projection(
            &location,
            &keys,
            &source,
            "peer",
            ImageQuality::Thumbnail,
            &thumb,
            &o,
        )
        .unwrap()
        .changed
    );

    // Replace packed_info with an unreadable field 1 (varint wire type 0), a field 2 carrying
    // the original 32-hex basename plus an extra nested field 2, and an unknown top-level field 9.
    let existing = resource_packed(&d, &source);
    let base_bytes = &existing[4..36];
    let mut nested = vec![0x0a, 32];
    nested.extend_from_slice(base_bytes);
    nested.extend_from_slice(&[0x10, 0x2a]);
    let mut custom_packed = vec![0x08, 0x01, 0x12, nested.len() as u8];
    custom_packed.extend_from_slice(&nested);
    custom_packed.extend_from_slice(&[0x48, 0x07]);
    resource_db(&d)
        .execute(
            "UPDATE MessageResourceInfo SET packed_info=?2 WHERE message_local_id=?1",
            rusqlite::params![source.local_id.parse::<i64>().unwrap(), custom_packed],
        )
        .unwrap();

    // Caching another quality must succeed (not return InvalidMetadata / blocked) and keep raw bytes.
    assert!(
        cache_image_projection(
            &location,
            &keys,
            &source,
            "peer",
            ImageQuality::Standard,
            &std_img,
            &o,
        )
        .unwrap()
        .changed
    );
    assert_eq!(resource_packed(&d, &source), custom_packed);
    let r = reader(location, keys);
    assert_eq!(
        r.cached_image(&source, ImageQuality::Thumbnail)
            .unwrap()
            .media
            .bytes,
        thumb
    );
    assert_eq!(
        r.cached_image(&source, ImageQuality::Standard)
            .unwrap()
            .media
            .bytes,
        std_img
    );
}
