use super::*;
use crate::{KeyFile, ProfileLocation, ProfileReader, ReadOptions, WriteOptions};
use std::io::Read;

fn sample_key() -> ImageDatKey {
    ImageDatKey::new(*b"0123456789abcdef", 0x5a)
}

fn test_profile() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("wxid_synth_0001");
    let (location, mut keys, _) = crate::initialize_profile(&root, &[42; 32]).unwrap();
    keys.image_dat = Some(sample_key());
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "intent-fav-media-test".into(),
    };
    (temp, location, keys, options)
}

#[test]
fn path_formula_matches_official_layout_and_rejects_invalid_ids() {
    let id = "abcdef0123456789abcdef0123456789";
    assert_eq!(
        favorite_media_path(FavoriteMediaSlot::Data, id).unwrap(),
        format!("business/favorite/data/ab/{id}")
    );
    assert_eq!(
        favorite_media_path(FavoriteMediaSlot::Thumb, id).unwrap(),
        format!("business/favorite/thumb/ab/{id}")
    );
    for bad in [
        "",
        "short",
        "ABCDEF0123456789ABCDEF0123456789",
        "../0123456789abcdef0123456789abc",
        "abcdef0123456789abcdef012345678g",
    ] {
        assert!(favorite_media_path(FavoriteMediaSlot::Data, bad).is_err());
    }
}

#[test]
fn small_medium_and_large_v2_files_round_trip_with_official_header_and_ranges() {
    let (_temp, location, keys, options) = test_profile();
    let key = keys.image_dat.as_ref().unwrap();
    let cases: &[(&str, FavoriteMediaSlot, Vec<u8>, u32, u32)] = &[
        // Small note body (< 1024 bytes): whole file is AES-encrypted, zero XOR tail.
        (
            "11111111111111111111111111111111",
            FavoriteMediaSlot::Data,
            b"<p>Synthetic note body</p>".to_vec(),
            26,
            0,
        ),
        // Medium thumbnail (between 1024 B and 1 MiB + 1024 B): 1024 B AES + remaining XOR, no middle.
        (
            "22222222222222222222222222222222",
            FavoriteMediaSlot::Thumb,
            (0..5000).map(|i| (i % 251) as u8).collect(),
            1024,
            5000 - 1024,
        ),
        // Large payload (> 1 MiB + 1024 B): 1024 B AES + raw unencrypted middle + 1 MiB XOR tail.
        (
            "33333333333333333333333333333333",
            FavoriteMediaSlot::Data,
            (0..(1024 + 1024 * 1024 + 4096))
                .map(|i| ((i * 31) % 253) as u8)
                .collect(),
            1024,
            1024 * 1024,
        ),
    ];

    for (file_id, slot, plain, want_aes, want_xor) in cases {
        let changed = apply_favorite_media(
            &location,
            &keys,
            *slot,
            file_id,
            MediaPayload::Bytes(plain),
            &options,
        )
        .unwrap();
        assert!(changed);
        // Repeating with identical bytes is a no-op.
        let repeat = apply_favorite_media(
            &location,
            &keys,
            *slot,
            file_id,
            MediaPayload::Bytes(plain),
            &options,
        )
        .unwrap();
        assert!(!repeat);

        // Inspect on-disk V2 header and raw unencrypted middle bytes.
        let rel = favorite_media_path(*slot, file_id).unwrap();
        let disk = fs::read(location.root.join(&rel)).unwrap();
        assert_eq!(&disk[..6], b"\x07\x08V2\x08\x07");
        assert_eq!(
            u32::from_le_bytes(disk[6..10].try_into().unwrap()),
            *want_aes
        );
        assert_eq!(
            u32::from_le_bytes(disk[10..14].try_into().unwrap()),
            *want_xor
        );
        assert_eq!(disk[14], 1);
        // Cross-check against existing in-memory `decode_dat_v2`!
        let (decoded, layout) = crate::decode_dat_v2(&disk, key).unwrap();
        assert_eq!(decoded, *plain);
        assert_eq!(layout.aes_plain_bytes, *want_aes);
        assert_eq!(layout.xor_bytes, *want_xor);

        // Verify streaming reader and range reads across head/middle/tail boundaries.
        let reader = ProfileReader::open(
            location.clone(),
            keys.clone(),
            ReadOptions {
                stopped_or_consistent_snapshot: true,
                allow_plaintext: true,
                ..Default::default()
            },
        )
        .unwrap();
        let verified = reader.verified_favorite_media(*slot, file_id).unwrap();
        assert_eq!(verified.relative_path, rel);
        assert_eq!(verified.byte_length, plain.len() as u64);
        assert_eq!(verified.md5, hex::encode(Md5::digest(plain)));
        assert_eq!(verified.sha256, hex::encode(Sha256::digest(plain)));

        let mut full = Vec::new();
        reader
            .open_favorite_media(*slot, file_id, None)
            .unwrap()
            .reader
            .read_to_end(&mut full)
            .unwrap();
        assert_eq!(full, *plain);

        // Range spanning head->middle or whole small file.
        let start = if plain.len() > 2000 { 1000 } else { 3 };
        let end = (plain.len() - 1).min(start + 4096);
        let mut slice = Vec::new();
        reader
            .open_favorite_media(*slot, file_id, Some((start as u64, end as u64)))
            .unwrap()
            .reader
            .read_to_end(&mut slice)
            .unwrap();
        assert_eq!(slice, plain[start..=end]);

        // Tail range for large file crossing middle->tail boundary.
        if plain.len() > 1024 + 1024 * 1024 {
            let boundary = plain.len() - 1024 * 1024;
            let start = boundary - 128;
            let end = boundary + 256;
            let mut cross = Vec::new();
            reader
                .open_favorite_media(*slot, file_id, Some((start as u64, end as u64)))
                .unwrap()
                .reader
                .read_to_end(&mut cross)
                .unwrap();
            assert_eq!(cross, plain[start..=end]);
        }
    }

    // Never clobber an existing file with different bytes.
    let err = apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        "11111111111111111111111111111111",
        MediaPayload::Bytes(b"<p>Different bytes</p>"),
        &options,
    )
    .unwrap_err();
    assert!(matches!(err, ProfileError::SourceChanged));
}
