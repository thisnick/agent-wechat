use super::*;
use crate::favorites_note::safe_route::packet_test_route;
use crate::favorites_note::{
    MixedNoteBlock, MixedNoteMediaFormat, MixedNoteMediaKind, UploadedMixedNoteAttachment,
    UploadedTextNote,
};
use crate::media::{decrypt_cdn, pack_cdn};
use image::ImageEncoder;

const DATA_ID: &str = "a39f8373c6304d36be4b5e786c8d60ef";

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .write_image(
            &vec![127; (width * height * 3) as usize],
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    bytes
}

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[40; 6], 3, 2, image::ExtendedColorType::L8)
        .unwrap();
    bytes
}

fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut bytes = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
    bytes.extend(kind);
    bytes.extend(payload);
    bytes
}

// Minimal synthetic track metadata only; not a decodable video fixture.
fn mp4(handler: &[u8; 4], version: u8, width: u32, height: u32) -> Vec<u8> {
    let offset = if version == 1 { 88 } else { 76 };
    let mut tkhd = vec![0; offset + 8];
    tkhd[0] = version;
    tkhd[offset..offset + 4].copy_from_slice(&(width << 16).to_be_bytes());
    tkhd[offset + 4..].copy_from_slice(&(height << 16).to_be_bytes());
    let mut hdlr = [0; 24];
    hdlr[8..12].copy_from_slice(handler);
    let media = atom(b"mdia", &atom(b"hdlr", &hdlr));
    let track = atom(b"trak", &[atom(b"tkhd", &tkhd), media].concat());
    [
        atom(b"ftyp", b"isom\0\0\0\0"),
        atom(b"moov", &track),
        atom(b"mdat", b"data"),
    ]
    .concat()
}

fn media_ack(fields: &CdnFields, id: &[u8]) -> CdnFields {
    [
        ("retcode".into(), b"0".to_vec()),
        ("ver".into(), b"7".to_vec()),
        ("seq".into(), fields["seq"].clone()),
        ("fileid".into(), id.to_vec()),
    ]
    .into_iter()
    .collect()
}

// Synthetic bounded marker fixture; never sent or treated as a renderable PDF.
fn pdf(size: usize) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    bytes.resize(size - b"\n%%EOF\n".len(), b'x');
    bytes.extend_from_slice(b"\n%%EOF\n");
    bytes
}

#[test]
fn favorites_storage_pdf_rejects_route_bounds_malformed_and_visual_pair() {
    let route = packet_test_route(10001, 9);
    let wrong_filetype = packet_test_route(10002, 9);
    let zero_version = packet_test_route(10001, 0);
    let valid = pdf(256);
    assert!(prepare_favorite_storage_pdf(&wrong_filetype, DATA_ID, &valid).is_err());
    assert!(prepare_favorite_storage_pdf(&zero_version, DATA_ID, &valid).is_err());
    assert!(prepare_favorite_storage_pdf(&route, "different identity", &valid).is_err());
    assert!(prepare_favorite_storage_pdf(&route, DATA_ID, &pdf(255)).is_err());
    assert!(prepare_favorite_storage_pdf(&route, DATA_ID, &pdf(24 * 1024 * 1024 + 1)).is_err());
    let mut malformed = valid.clone();
    malformed[255] = b'!';
    assert!(prepare_favorite_storage_pdf(&route, DATA_ID, &malformed).is_err());
    assert!(prepare_favorite_storage_pdf(&route, DATA_ID, &valid).is_ok());
    assert!(prepare_favorite_storage_media(
        &route,
        DATA_ID,
        MixedNoteMediaFormat::Pdf,
        &valid,
        &jpeg(2, 1)
    )
    .is_err());
}

#[test]
fn favorites_storage_pdf_has_one_role_and_requires_the_terminal_range() {
    let route = packet_test_route(10001, 9);
    let different_route = packet_test_route(10001, 9);
    let plaintext = pdf(mixed_media::BLOCK);
    let mut state = prepare_favorite_storage_pdf(&route, DATA_ID, &plaintext).unwrap();
    let raw_digest = hex::encode(crypto::md5_array(&plaintext));
    let filekey = hex::encode(crypto::md5_array(
        format!("{DATA_ID}{raw_digest}_data").as_bytes(),
    ));
    assert_eq!(state.dimensions(), (0, 0));
    assert_eq!(state.filekey(), filekey);
    assert!(state.begin_packet(&different_route, 31).is_err());
    let ciphertext = state.reference_ciphertext();
    let first = state.begin_packet(&route, 31).unwrap();
    assert_eq!(first["filetype"], b"10001");
    assert_eq!(first["safeproto"], b"1");
    assert_eq!(first["nocheckaeskey"], b"1");
    assert_eq!(first["filedata"], ciphertext[..mixed_media::BLOCK]);
    assert_eq!(first["filemd5"], raw_digest.as_bytes());
    assert_eq!(first["hasthumb"], b"0");
    assert_eq!(first["thumbtotalsize"], b"0");
    assert!(!first.contains_key("thumbfiledata"));
    assert!(!first.contains_key("imgwidth"));
    assert!(!first.contains_key("imgheight"));
    assert!(state.begin_packet(&route, 32).is_err());
    assert!(state
        .accept_packet(&route, &pack_cdn(&media_ack(&first, b"")).unwrap())
        .unwrap()
        .is_none());
    assert!(state.begin_packet(&route, 31).is_err());
    let last = state.begin_packet(&route, 32).unwrap();
    assert_eq!(last["filekey"], first["filekey"]);
    assert_eq!(last["filedata"], ciphertext[mixed_media::BLOCK..]);
    assert_eq!(
        last["rangestart"],
        mixed_media::BLOCK.to_string().as_bytes()
    );
    assert_eq!(
        last["rangeend"],
        (ciphertext.len() - 1).to_string().as_bytes()
    );
    assert!(!last.contains_key("filedatamd5"));
    assert!(state
        .accept_packet(
            &route,
            &pack_cdn(&media_ack(&last, b"pdf.complete")).unwrap()
        )
        .unwrap()
        .is_some());
    assert!(state.begin_packet(&route, 33).is_err());

    let mut rejected = prepare_favorite_storage_pdf(&route, DATA_ID, &plaintext).unwrap();
    let first = rejected.begin_packet(&route, 51).unwrap();
    assert!(rejected
        .accept_packet(
            &route,
            &pack_cdn(&media_ack(&first, b"pdf.too-soon")).unwrap()
        )
        .is_err());
    assert!(rejected.begin_packet(&route, 52).is_err());
}

#[test]
fn favorites_storage_mixed_media_uses_native_roles_and_distinct_receipts() {
    let preview = jpeg(2, 1);
    for (format, original, dimensions, kind, code) in [
        (
            MixedNoteMediaFormat::Jpeg,
            jpeg(4, 6),
            (4, 6),
            MixedNoteMediaKind::Image,
            b"10001",
        ),
        (
            MixedNoteMediaFormat::Png,
            png(),
            (3, 2),
            MixedNoteMediaKind::Image,
            b"10001",
        ),
        (
            MixedNoteMediaFormat::Mp4,
            mp4(b"vide", 0, 320, 180),
            (320, 180),
            MixedNoteMediaKind::Video,
            b"10002",
        ),
        (
            MixedNoteMediaFormat::Mp4,
            mp4(b"vide", 1, 64, 128),
            (64, 128),
            MixedNoteMediaKind::Video,
            b"10002",
        ),
    ] {
        let route = packet_test_route(if code == b"10001" { 10001 } else { 10002 }, 9);
        let (mut original_packet, mut thumb_packet) =
            prepare_favorite_storage_media(&route, DATA_ID, format, &original, &preview).unwrap();
        assert_eq!(original_packet.dimensions(), dimensions);
        assert_eq!(thumb_packet.dimensions(), (2, 1));
        let original_fields = original_packet.begin_packet(&route, 99).unwrap();
        let thumb_fields = thumb_packet.begin_packet(&route, 100).unwrap();
        for (fields, source, suffix, sequence) in [
            (
                &original_fields,
                original.as_slice(),
                "_data",
                b"99".as_slice(),
            ),
            (
                &thumb_fields,
                preview.as_slice(),
                "_thumb",
                b"100".as_slice(),
            ),
        ] {
            let digest = hex::encode(crypto::md5_array(source));
            let key = hex::encode(crypto::md5_array(
                format!("{DATA_ID}{digest}{suffix}").as_bytes(),
            ));
            assert_eq!(fields["filekey"], key.as_bytes());
            assert_eq!(fields["filetype"], code);
            assert_eq!(fields["apptype"], b"10");
            assert_eq!(fields["seq"], sequence);
            assert_eq!(fields["rawtotalsize"], source.len().to_string().as_bytes());
            assert_eq!(fields["filemd5"], digest.as_bytes());
            assert_eq!(fields["rawfilemd5"], fields["filemd5"]);
            assert_eq!(
                fields["totalsize"],
                fields["filedata"].len().to_string().as_bytes()
            );
            assert_eq!(fields["rangestart"], b"0");
            assert_eq!(
                fields["rangeend"],
                (fields["filedata"].len() - 1).to_string().as_bytes()
            );
            assert_eq!(
                fields["filedatamd5"],
                hex::encode(crypto::md5_array(&fields["filedata"])).as_bytes()
            );
            assert_eq!(fields["blockmd5"], fields["filedatamd5"]);
            assert_eq!(fields["hasthumb"], b"0");
            assert_eq!(fields["thumbtotalsize"], b"0");
            assert_eq!(fields["rawthumbsize"], b"0");
            assert!(fields["rawthumbmd5"].is_empty());
            assert_eq!(fields["isstorevideo"], b"0");
            assert_eq!(fields["safeproto"], b"1");
            assert_eq!(fields["nocheckaeskey"], b"1");
            for unproven in [
                "thumbdata",
                "duration",
                "width",
                "height",
                "role",
                "rsavalue",
                "sessionbuf",
            ] {
                assert!(!fields.contains_key(unproven), "{unproven}");
            }
        }
        assert_ne!(original_fields["filekey"], thumb_fields["filekey"]);
        let mut original_response = media_ack(&original_fields, b"media.original");
        original_response.insert("filekey".into(), original_fields["filekey"].clone());
        original_response.insert("rawfilemd5".into(), original_fields["rawfilemd5"].clone());
        original_response.insert(
            "rawtotalsize".into(),
            original_fields["rawtotalsize"].clone(),
        );
        // A separate video locator is never substituted for the main file.
        original_response.insert("videofileid".into(), b"optional.clip".to_vec());
        let original = original_packet
            .accept_packet(&route, &pack_cdn(&original_response).unwrap())
            .unwrap()
            .unwrap();
        let thumb_response = media_ack(&thumb_fields, b"media.thumb");
        let thumbnail = thumb_packet
            .accept_packet(&route, &pack_cdn(&thumb_response).unwrap())
            .unwrap()
            .unwrap();
        let blocks = [match kind {
            MixedNoteMediaKind::Image => MixedNoteBlock::Image,
            MixedNoteMediaKind::Video => MixedNoteBlock::Video,
            MixedNoteMediaKind::File => unreachable!("paired visual fixture"),
        }];
        let note = MixedNoteDocument::new("media", &blocks).unwrap();
        assert!(UploadedMixedNoteAttachment::bind(
            &note.media()[0],
            DATA_ID.into(),
            original,
            thumbnail
        )
        .is_ok());
    }
}

#[test]
fn favorites_storage_media_reply_rejects_cross_role_and_altered_fields() {
    let original = png();
    let thumbnail = jpeg(2, 1);
    let route = packet_test_route(10001, 9);
    for (field, invalid) in [
        ("seq", Some(b"72".as_slice())),
        ("ver", Some(b"07".as_slice())),
        ("seq", None),
        ("fileid", None),
        ("fileid", Some(b"https://example.invalid/media".as_slice())),
        ("fileid", Some(b"//example.invalid/media".as_slice())),
        ("filekey", Some(b"replayed".as_slice())),
        ("filemd5", Some(b"altered".as_slice())),
        ("rawfilemd5", Some(b"altered".as_slice())),
        ("rawtotalsize", Some(b"0".as_slice())),
        ("droprateflag", Some(b"1".as_slice())),
        ("retcode", Some(b"-1".as_slice())),
        ("retrans", Some(b"1".as_slice())),
        ("thumbflag", Some(b"1".as_slice())),
        ("aeskey", Some(b"replaced".as_slice())),
    ] {
        let (mut original_packet, mut thumb_packet) = prepare_favorite_storage_media(
            &route,
            DATA_ID,
            MixedNoteMediaFormat::Png,
            &original,
            &thumbnail,
        )
        .unwrap();
        let fields = original_packet.begin_packet(&route, 71).unwrap();
        assert!(thumb_packet.begin_packet(&route, 71).is_err());
        thumb_packet.begin_packet(&route, 72).unwrap();
        let answer = media_ack(&fields, b"media.original");
        assert!(thumb_packet
            .accept_packet(&route, &pack_cdn(&answer).unwrap())
            .is_err());
        assert!(thumb_packet.begin_packet(&route, 73).is_err());
        let mut changed = answer;
        if let Some(invalid) = invalid {
            changed.insert(field.into(), invalid.to_vec());
        } else {
            changed.remove(field);
        }
        assert!(
            original_packet
                .accept_packet(&route, &pack_cdn(&changed).unwrap())
                .is_err(),
            "{field}"
        );
    }
}

#[test]
fn favorites_storage_mixed_media_bounds_and_probes_source_before_preparation() {
    let original = png();
    let thumbnail = jpeg(2, 1);
    let image_route = packet_test_route(10001, 9);
    let video_route = packet_test_route(10002, 9);
    let invalid_route = packet_test_route(10001, 0);
    let prepare = prepare_favorite_storage_media;
    for (route, format, id, bytes, thumb) in [
        (
            &image_route,
            MixedNoteMediaFormat::Png,
            DATA_ID,
            &original,
            &original,
        ),
        (
            &image_route,
            MixedNoteMediaFormat::Jpeg,
            DATA_ID,
            &original,
            &thumbnail,
        ),
        (
            &image_route,
            MixedNoteMediaFormat::Png,
            "T",
            &original,
            &thumbnail,
        ),
        (
            &video_route,
            MixedNoteMediaFormat::Png,
            DATA_ID,
            &original,
            &thumbnail,
        ),
        (
            &invalid_route,
            MixedNoteMediaFormat::Png,
            DATA_ID,
            &original,
            &thumbnail,
        ),
    ] {
        assert!(prepare(route, id, format, bytes, thumb).is_err());
    }
    assert!(prepare(
        &image_route,
        DATA_ID,
        MixedNoteMediaFormat::Jpeg,
        &vec![0; 16 * 1024 * 1024 + 1],
        &thumbnail,
    )
    .is_err());
    assert!(prepare(
        &video_route,
        DATA_ID,
        MixedNoteMediaFormat::Mp4,
        &vec![0; 24 * 1024 * 1024 + 1],
        &thumbnail,
    )
    .is_err());
    assert!(prepare(
        &image_route,
        DATA_ID,
        MixedNoteMediaFormat::Png,
        &original,
        &vec![0; 2 * 1024 * 1024 + 1],
    )
    .is_err());
    for invalid in [
        mp4(b"soun", 0, 4, 2),
        mp4(b"vide", 2, 4, 2),
        mp4(b"vide", 0, 0, 2),
        mp4(b"vide", 0, 65535, 2),
        mp4(b"vide", 0, 4, 2)[..24].to_vec(),
    ] {
        assert!(prepare(
            &video_route,
            DATA_ID,
            MixedNoteMediaFormat::Mp4,
            &invalid,
            &thumbnail,
        )
        .is_err());
    }
}

fn mp4_of_length(size: usize) -> Vec<u8> {
    let mut bytes = mp4(b"vide", 0, 640, 480);
    bytes.extend(((size - bytes.len()) as u32).to_be_bytes());
    bytes.extend(b"free");
    bytes.resize(size, 0x54);
    bytes
}

#[test]
fn favorites_storage_media_ranges_match_whole_ciphertext_at_padding_boundaries() {
    let block = mixed_media::BLOCK;
    let route = packet_test_route(10002, 9);
    let another_route = packet_test_route(10002, 9);
    let thumbnail = jpeg(2, 1);
    for plaintext_len in [block - 1, block, block + 1, 2 * block] {
        let original = mp4_of_length(plaintext_len);
        let (mut state, _) = prepare_favorite_storage_media(
            &route,
            DATA_ID,
            MixedNoteMediaFormat::Mp4,
            &original,
            &thumbnail,
        )
        .unwrap();
        let whole_ciphertext = state.reference_ciphertext();
        let filekey = state.filekey().to_owned();
        assert!(state.begin_packet(&another_route, 11).is_err());
        let blocks = whole_ciphertext.len().div_ceil(block);
        for (i, expected) in whole_ciphertext.chunks(block).enumerate() {
            let seq = 301 + i as u32;
            let fields = state.begin_packet(&route, seq).unwrap();
            assert_eq!(fields["filedata"], expected);
            assert_eq!(fields["filekey"], filekey.as_bytes());
            assert_eq!(fields["rawtotalsize"], plaintext_len.to_string().as_bytes());
            assert_eq!(
                fields["totalsize"],
                whole_ciphertext.len().to_string().as_bytes()
            );
            assert_eq!(fields["rangestart"], (i * block).to_string().as_bytes());
            assert_eq!(
                fields["rangeend"],
                (i * block + expected.len() - 1).to_string().as_bytes()
            );
            assert_eq!(
                fields["blockmd5"],
                hex::encode(crypto::md5_array(expected)).as_bytes()
            );
            assert_eq!(
                fields.contains_key("filedatamd5"),
                i * block != plaintext_len
            );
            assert!(
                state.begin_packet(&route, seq + 1).is_err(),
                "no next range before ack"
            );
            let terminal = i + 1 == blocks;
            let mut ack = media_ack(&fields, if terminal { b"media.done" } else { b"" });
            ack.extend([
                ("ver".into(), b"0".to_vec()),
                ("filebitmap".into(), vec![1]),
                ("rangestart".into(), fields["rangestart"].clone()),
                ("rangeend".into(), fields["rangeend"].clone()),
            ]);
            let ack = pack_cdn(&ack).unwrap();
            assert!(state.accept_packet(&another_route, &ack).is_err());
            assert_eq!(
                state.accept_packet(&route, &ack).unwrap().is_some(),
                terminal
            );
        }
        assert!(state.begin_packet(&route, 333).is_err());
    }
}

#[test]
fn favorites_storage_media_refuses_early_locator_bad_echo_missing_terminal_and_replay() {
    let block = mixed_media::BLOCK;
    let route = packet_test_route(10002, 9);
    let original = mp4_of_length(block + 1);
    let thumbnail = jpeg(2, 1);
    for case in ["early", "range", "retry", "thumb", "missing", "replay"] {
        let (mut state, _) = prepare_favorite_storage_media(
            &route,
            DATA_ID,
            MixedNoteMediaFormat::Mp4,
            &original,
            &thumbnail,
        )
        .unwrap();
        let first = state.begin_packet(&route, 101).unwrap();
        let mut ack = media_ack(&first, b"");
        match case {
            "early" => {
                ack.insert("fileid".into(), b"too.soon".to_vec());
            }
            "range" => {
                ack.insert("rangeend".into(), b"999".to_vec());
            }
            "retry" => {
                ack.insert("retrans".into(), b"1".to_vec());
            }
            "thumb" => {
                ack.insert("thumbflag".into(), b"1".to_vec());
            }
            "missing" | "replay" => {
                assert!(state
                    .accept_packet(&route, &pack_cdn(&ack).unwrap())
                    .unwrap()
                    .is_none());
                assert!(state.begin_packet(&route, 101).is_err());
                let last = state.begin_packet(&route, 102).unwrap();
                if case == "missing" {
                    ack = media_ack(&last, b"");
                    ack.insert("filebitmap".into(), vec![255]);
                }
            }
            _ => unreachable!(),
        }
        assert!(
            state
                .accept_packet(&route, &pack_cdn(&ack).unwrap())
                .is_err(),
            "{case}"
        );
        assert!(
            state.begin_packet(&route, 103).is_err(),
            "must not retry {case}"
        );
    }
}

#[test]
fn favorites_storage_media_covers_full_small_class_video_budget() {
    let size = 24 * 1024 * 1024;
    let block = mixed_media::BLOCK;
    let original = mp4_of_length(size);
    let thumbnail = jpeg(2, 1);
    let route = packet_test_route(10002, 9);
    let (mut state, _) = prepare_favorite_storage_media(
        &route,
        DATA_ID,
        MixedNoteMediaFormat::Mp4,
        &original,
        &thumbnail,
    )
    .unwrap();
    let mut total = 0;
    for index in 0..=size / block {
        let fields = state.begin_packet(&route, index as u32 + 1).unwrap();
        let terminal = index == size / block;
        assert_eq!(fields["filedata"].len(), if terminal { 16 } else { block });
        total += fields["filedata"].len();
        let ack = pack_cdn(&media_ack(
            &fields,
            if terminal { b"complete" } else { b"" },
        ))
        .unwrap();
        assert_eq!(
            state.accept_packet(&route, &ack).unwrap().is_some(),
            terminal
        );
    }
    assert_eq!(total, size + 16);
}

#[test]
fn favorites_storage_document_packet_encrypts_exact_range_and_binds_receipt() {
    let doc = TextNoteDocument::new("title", &["nonzero🌿".into()]).unwrap();
    let packet = FavoriteStorageDocumentPacket::prepare(&doc, 41).unwrap();
    let fields = packet.payload_fields();
    assert_eq!(fields["seq"], b"41");
    assert_eq!(fields["rangestart"], b"0");
    assert_eq!(
        fields["rangeend"],
        (packet.data.encrypted.len() - 1).to_string().as_bytes()
    );
    assert_eq!(
        fields["rawtotalsize"],
        doc.html().len().to_string().as_bytes()
    );
    assert_eq!(
        fields["filemd5"],
        hex::encode(crypto::md5_array(doc.html())).as_bytes()
    );
    assert_eq!(
        fields["blockmd5"],
        hex::encode(crypto::md5_array(&fields["filedata"])).as_bytes()
    );
    assert_eq!(fields["rsavalue"].len(), 128);
    assert_eq!(
        decrypt_cdn(&fields["filedata"], packet.protection.key_bytes()).unwrap(),
        doc.html()
    );
    assert_eq!(unpack_cdn(&pack_cdn(&fields).unwrap()).unwrap(), fields);
    let reply = [
        ("retcode".into(), b"0".to_vec()),
        ("ver".into(), b"7".to_vec()),
        ("seq".into(), b"41".to_vec()),
        ("fileid".into(), b"opaque.locator-abc".to_vec()),
        ("rawtotalsize".into(), fields["rawtotalsize"].clone()),
        ("filemd5".into(), fields["filemd5"].clone()),
    ]
    .into_iter()
    .collect();
    let uploaded = packet.accept_reply(7, &pack_cdn(&reply).unwrap()).unwrap();
    assert!(UploadedTextNote::bind(
        &doc,
        uploaded,
        "51700000000".into(),
        "1".repeat(32),
        "2".repeat(32),
        "3".repeat(32),
        1_700_000_000
    )
    .is_ok());
}

#[test]
fn favorites_safe_document_packet_is_encrypted_without_ordinary_key_headers() {
    let document = TextNoteDocument::new("Safe candidate", &[]).unwrap();
    let packet =
        FavoriteStorageDocumentPacket::prepare_bytes(document.html(), 41, Some(7)).unwrap();
    let fields = packet.payload_fields();
    assert_eq!(fields["safeproto"], b"1");
    assert_eq!(fields["nocheckaeskey"], b"1");
    for field in ["aeskey", "rsaver", "rsavalue", "sessionbuf"] {
        assert!(!fields.contains_key(field), "{field}");
    }
    assert_eq!(
        decrypt_cdn(&fields["filedata"], packet.protection.key_bytes()).unwrap(),
        document.html()
    );
    let mut reply: CdnFields = [
        ("ver".into(), b"7".to_vec()),
        ("retcode".into(), b"0".to_vec()),
        ("seq".into(), b"41".to_vec()),
        ("fileid".into(), b"file.locator".to_vec()),
    ]
    .into_iter()
    .collect();
    reply.insert("aeskey".into(), vec![1; 16]);
    assert!(packet.accept_reply(7, &pack_cdn(&reply).unwrap()).is_err());
    reply.remove("aeskey");
    let packet =
        FavoriteStorageDocumentPacket::prepare_bytes(document.html(), 41, Some(7)).unwrap();
    assert!(packet.accept_reply(8, &pack_cdn(&reply).unwrap()).is_err());
    let packet =
        FavoriteStorageDocumentPacket::prepare_bytes(document.html(), 41, Some(7)).unwrap();
    assert!(packet.accept_reply(7, &pack_cdn(&reply).unwrap()).is_ok());
    for unknown in [Some("0"), Some("08"), Some("-1"), None] {
        let packet =
            FavoriteStorageDocumentPacket::prepare_bytes(document.html(), 41, Some(7)).unwrap();
        if let Some(value) = unknown {
            reply.insert("ver".into(), value.as_bytes().to_vec());
        } else {
            reply.remove("ver");
        }
        assert_eq!(
            packet.accept_reply(7, &pack_cdn(&reply).unwrap()).is_ok(),
            unknown == Some("0")
        );
    }
}

#[test]
fn favorites_storage_document_reply_does_not_trust_locator_without_ack() {
    let doc = TextNoteDocument::new("title", &[]).unwrap();
    for (key, bad) in [
        ("seq", Some("42")),
        ("ver", None),
        ("ver", Some("8")),
        ("seq", None),
        ("retcode", Some("-1")),
        ("isretry", Some("1")),
        ("retrans", Some("1")),
        ("fileid", None),
        ("rawtotalsize", Some("10")),
        ("filemd5", Some("incorrect")),
    ] {
        let packet = FavoriteStorageDocumentPacket::prepare(&doc, 41).unwrap();
        let mut response: CdnFields = [
            ("retcode".into(), b"0".to_vec()),
            ("ver".into(), b"7".to_vec()),
            ("seq".into(), b"41".to_vec()),
            ("fileid".into(), b"opaque.locator".to_vec()),
        ]
        .into_iter()
        .collect();
        if let Some(bad) = bad {
            response.insert(key.into(), bad.as_bytes().to_vec());
        } else {
            response.remove(key);
        }
        assert!(
            packet
                .accept_reply(7, &pack_cdn(&response).unwrap())
                .is_err(),
            "{key}"
        );
    }
}
