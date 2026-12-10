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

fn open_reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            allow_plaintext: false,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn decodes_independent_nist_sp_800_38a_v2_vectors() {
    // Independent V2 wire bytes NOT produced by this crate's encoder:
    // - AES-128-ECB key and block 1 from NIST SP 800-38A Appendix F.1.1:
    //   key = 2b7e151628aed2a6abf7158809cf4f3c
    //   pt  = 6bc1bee22e409f96e93d7e117393172a
    //   ct  = 3ad77bb40d7a3660a89ecaf32466ef97
    // - PKCS#7 full padding block (16 x 0x10) under that key verified via
    //   `openssl enc -aes-128-ecb -K 2b7e151628aed2a6abf7158809cf4f3c -nosalt`:
    //   pad_ct = a254be88e037ddd9d79fb6411c3f9df8
    // - 15-byte V2 header and 0x5a XOR tail computed by hand:
    //   tail plaintext `de ad be ef` ^ 0x5a = `84 f7 e4 b5`.
    let nist_key_bytes: [u8; 16] = hex::decode("2b7e151628aed2a6abf7158809cf4f3c")
        .unwrap()
        .try_into()
        .unwrap();
    let nist_pt = hex::decode("6bc1bee22e409f96e93d7e117393172a").unwrap();
    let nist_ct = hex::decode("3ad77bb40d7a3660a89ecaf32466ef97").unwrap();
    let pad_ct = hex::decode("a254be88e037ddd9d79fb6411c3f9df8").unwrap();

    let (_temp, location, mut keys, options) = test_profile();
    keys.image_dat = Some(ImageDatKey::new(nist_key_bytes, 0x5a));

    // Vector A: 16-byte plaintext (head-only: aes_plain = 16, xor_bytes = 0).
    let mut vec_a = Vec::new();
    vec_a.extend_from_slice(&hex::decode("070856320807100000000000000001").unwrap());
    vec_a.extend_from_slice(&nist_ct);
    vec_a.extend_from_slice(&pad_ct);

    let id_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let path_a = location
        .root
        .join(favorite_media_path(FavoriteMediaSlot::Data, id_a).unwrap());
    fs::create_dir_all(path_a.parent().unwrap()).unwrap();
    fs::write(&path_a, &vec_a).unwrap();

    let reader = open_reader(&location, &keys);
    let verified_a = reader
        .verified_favorite_media(FavoriteMediaSlot::Data, id_a)
        .unwrap();
    assert_eq!(verified_a.byte_length, 16);
    assert_eq!(verified_a.md5, hex::encode(Md5::digest(&nist_pt)));
    let mut decoded_a = Vec::new();
    reader
        .open_favorite_media(FavoriteMediaSlot::Data, id_a, None)
        .unwrap()
        .reader
        .read_to_end(&mut decoded_a)
        .unwrap();
    assert_eq!(decoded_a, nist_pt);

    // Vector B: 1028-byte plaintext (64 NIST blocks + 4-byte XOR tail `de ad be ef`).
    let mut plain_b = Vec::with_capacity(1028);
    for _ in 0..64 {
        plain_b.extend_from_slice(&nist_pt);
    }
    plain_b.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);

    let mut vec_b = Vec::new();
    vec_b.extend_from_slice(&hex::decode("070856320807000400000400000001").unwrap());
    for _ in 0..64 {
        vec_b.extend_from_slice(&nist_ct);
    }
    vec_b.extend_from_slice(&pad_ct);
    vec_b.extend_from_slice(&[0x84, 0xf7, 0xe4, 0xb5]);

    let id_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let path_b = location
        .root
        .join(favorite_media_path(FavoriteMediaSlot::Data, id_b).unwrap());
    fs::create_dir_all(path_b.parent().unwrap()).unwrap();
    fs::write(&path_b, &vec_b).unwrap();

    let verified_b = reader
        .verified_favorite_media(FavoriteMediaSlot::Data, id_b)
        .unwrap();
    assert_eq!(verified_b.byte_length, 1028);
    assert_eq!(verified_b.md5, hex::encode(Md5::digest(&plain_b)));

    // Range spanning the AES head into the hand-XORed tail.
    let mut cross = Vec::new();
    reader
        .open_favorite_media(FavoriteMediaSlot::Data, id_b, Some((1020, 1027)))
        .unwrap()
        .reader
        .read_to_end(&mut cross)
        .unwrap();
    assert_eq!(cross, plain_b[1020..=1027]);

    // Our encoder must produce byte-for-byte identical output for Vector B.
    let id_b_enc = "cccccccccccccccccccccccccccccccc";
    apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id_b_enc,
        MediaPayload::Bytes(&plain_b),
        &options,
    )
    .unwrap();
    let encoded_b = fs::read(
        location
            .root
            .join(favorite_media_path(FavoriteMediaSlot::Data, id_b_enc).unwrap()),
    )
    .unwrap();
    assert_eq!(encoded_b, vec_b);
}

#[test]
fn v2_boundary_lengths_round_trip() {
    let (_temp, location, keys, options) = test_profile();
    let reader = open_reader(&location, &keys);
    let cases: &[(usize, u32, u32)] = &[
        (1, 1, 0),
        (15, 15, 0),
        (16, 16, 0),
        (1024, 1024, 0),
        (1024 + 1024 * 1024, 1024, 1024 * 1024),
        (1024 + 1024 * 1024 + 1, 1024, 1024 * 1024),
    ];
    for (idx, &(len, want_aes, want_xor)) in cases.iter().enumerate() {
        let plain: Vec<u8> = (0..len).map(|i| ((i * 7 + idx) % 251) as u8).collect();
        let file_id = format!("{:032x}", idx + 0x100);
        assert!(apply_favorite_media(
            &location,
            &keys,
            FavoriteMediaSlot::Data,
            &file_id,
            MediaPayload::Bytes(&plain),
            &options,
        )
        .unwrap());
        let rel = favorite_media_path(FavoriteMediaSlot::Data, &file_id).unwrap();
        let disk = fs::read(location.root.join(&rel)).unwrap();
        assert_eq!(
            u32::from_le_bytes(disk[6..10].try_into().unwrap()),
            want_aes
        );
        assert_eq!(
            u32::from_le_bytes(disk[10..14].try_into().unwrap()),
            want_xor
        );

        let verified = reader
            .verified_favorite_media(FavoriteMediaSlot::Data, &file_id)
            .unwrap();
        assert_eq!(verified.byte_length, len as u64);
        assert_eq!(verified.md5, hex::encode(Md5::digest(&plain)));

        let mut last_byte = Vec::new();
        reader
            .open_favorite_media(
                FavoriteMediaSlot::Data,
                &file_id,
                Some(((len - 1) as u64, (len - 1) as u64)),
            )
            .unwrap()
            .reader
            .read_to_end(&mut last_byte)
            .unwrap();
        assert_eq!(last_byte, &plain[len - 1..]);
    }
}

#[test]
fn media_payload_file_round_trips_and_rejects_size_change() {
    let (temp, location, keys, options) = test_profile();
    let plain: Vec<u8> = (0..5000).map(|i| (i % 199) as u8).collect();
    let src = temp.path().join("source.bin");
    fs::write(&src, &plain).unwrap();

    let id = "1234567890abcdef1234567890abcdef";
    assert!(apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::File {
            path: &src,
            length: plain.len() as u64,
        },
        &options,
    )
    .unwrap());
    // Repeat with the exact same file is a no-op returning Ok(false).
    assert!(!apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::File {
            path: &src,
            length: plain.len() as u64,
        },
        &options,
    )
    .unwrap());
    let reader = open_reader(&location, &keys);
    let mut got = Vec::new();
    reader
        .open_favorite_media(FavoriteMediaSlot::Data, id, None)
        .unwrap()
        .reader
        .read_to_end(&mut got)
        .unwrap();
    assert_eq!(got, plain);

    // Source whose on-disk size disagrees with MediaPayload::File.length is refused.
    let wrong_id = "fedcba0987654321fedcba0987654321";
    for bad_len in [plain.len() as u64 - 1, plain.len() as u64 + 1] {
        let err = apply_favorite_media(
            &location,
            &keys,
            FavoriteMediaSlot::Data,
            wrong_id,
            MediaPayload::File {
                path: &src,
                length: bad_len,
            },
            &options,
        )
        .unwrap_err();
        assert!(matches!(err, ProfileError::SourceChanged));
    }
}

#[test]
fn refuses_ownership_guard_violations_and_missing_image_key() {
    let (_temp, location, mut keys, options) = test_profile();
    let id = "0102030405060708090a0b0c0d0e0f10";

    let mut no_exclusive = options.clone();
    no_exclusive.exclusive_ownership_confirmed = false;
    assert!(apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::Bytes(b"abc"),
        &no_exclusive,
    )
    .is_err());

    let mut no_intent = options.clone();
    no_intent.durable_intent_id.clear();
    assert!(apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::Bytes(b"abc"),
        &no_intent,
    )
    .is_err());

    keys.image_dat = None;
    let err = apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::Bytes(b"abc"),
        &options,
    )
    .unwrap_err();
    assert!(matches!(err, ProfileError::ImageKeyUnavailable));
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_on_read_and_write() {
    use std::os::unix::fs::symlink;
    let (temp, location, keys, options) = test_profile();
    let reader = open_reader(&location, &keys);

    let outside = temp.path().join("outside.bin");
    fs::write(&outside, b"secret").unwrap();

    // 1. Leaf symlink refused on both read and write.
    let leaf_id = "d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1";
    let leaf_rel = favorite_media_path(FavoriteMediaSlot::Data, leaf_id).unwrap();
    let leaf_path = location.root.join(&leaf_rel);
    fs::create_dir_all(leaf_path.parent().unwrap()).unwrap();
    symlink(&outside, &leaf_path).unwrap();
    assert!(matches!(
        reader.open_favorite_media(FavoriteMediaSlot::Data, leaf_id, None),
        Err(ProfileError::UnsupportedFile)
    ));
    assert!(matches!(
        apply_favorite_media(
            &location,
            &keys,
            FavoriteMediaSlot::Data,
            leaf_id,
            MediaPayload::Bytes(b"abc"),
            &options,
        ),
        Err(ProfileError::UnsupportedFile)
    ));

    // 2. Directory component symlink refused on both read and write.
    let dir_id = "e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2";
    let bucket_dir = location.root.join("business/favorite/data/e2");
    let target_dir = temp.path().join("external-dir");
    fs::create_dir_all(&target_dir).unwrap();
    symlink(&target_dir, &bucket_dir).unwrap();
    assert!(matches!(
        reader.open_favorite_media(FavoriteMediaSlot::Data, dir_id, None),
        Err(ProfileError::UnsupportedFile)
    ));
    assert!(matches!(
        apply_favorite_media(
            &location,
            &keys,
            FavoriteMediaSlot::Data,
            dir_id,
            MediaPayload::Bytes(b"abc"),
            &options,
        ),
        Err(ProfileError::UnsupportedFile)
    ));
}

#[test]
fn rejects_corrupt_header_padding_invalid_range_and_truncated_file() {
    let (_temp, location, keys, options) = test_profile();
    let reader = open_reader(&location, &keys);

    // Corrupt headers and padding -> InvalidDat.
    let corrupt_cases: &[(&str, Vec<u8>)] = &[
        ("f0000000000000000000000000000001", b"short".to_vec()),
        (
            "f0000000000000000000000000000002",
            b"BADMAG\x10\0\0\0\0\0\0\0\x01".to_vec(),
        ),
        (
            "f0000000000000000000000000000003",
            b"\x07\x08V2\x08\x07\x10\0\0\0\0\0\0\0\x02".to_vec(),
        ),
        (
            "f0000000000000000000000000000004",
            b"\x07\x08V2\x08\x07\0\0\0\0\0\0\0\0\x01".to_vec(),
        ),
        (
            "f0000000000000000000000000000005",
            [
                b"\x07\x08V2\x08\x07\x08\0\0\0\0\0\0\0\x01".as_slice(),
                &[0xff; 16],
            ]
            .concat(),
        ),
    ];
    for (id, bytes) in corrupt_cases {
        let rel = favorite_media_path(FavoriteMediaSlot::Data, id).unwrap();
        let path = location.root.join(&rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        assert!(
            matches!(
                reader.open_favorite_media(FavoriteMediaSlot::Data, id, None),
                Err(ProfileError::InvalidDat)
            ),
            "expected InvalidDat for {id}"
        );
    }

    // Valid 4096-byte file: invalid ranges -> InvalidQuery; truncating after open -> UnexpectedEof.
    let id = "f1111111111111111111111111111111";
    let plain: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
    apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        id,
        MediaPayload::Bytes(&plain),
        &options,
    )
    .unwrap();
    for bad_range in [(10, 5), (0, 4096), (4096, 4096)] {
        assert!(matches!(
            reader.open_favorite_media(FavoriteMediaSlot::Data, id, Some(bad_range)),
            Err(ProfileError::InvalidQuery)
        ));
    }
    let mut opened = reader
        .open_favorite_media(FavoriteMediaSlot::Data, id, None)
        .unwrap();
    let rel = favorite_media_path(FavoriteMediaSlot::Data, id).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(location.root.join(&rel))
        .unwrap()
        .set_len(1500)
        .unwrap();
    let mut out = Vec::new();
    let err = opened.reader.read_to_end(&mut out).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
}
