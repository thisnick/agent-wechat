use super::super::tests::{client, PostHttp, RecordingClock};
use super::*;
use crate::favorites::{
    favorite_file_key, favorite_note_body_file_key, FavoriteDownloadDescriptor,
    FavoriteDownloadKind, FAVORITE_DOWNLOAD_FILETYPE_DATA, FAVORITE_DOWNLOAD_FILETYPE_SIGHT,
    FAVORITE_DOWNLOAD_FILETYPE_V4, FAVORITE_DOWNLOAD_FILETYPE_VIDEO, FAVORITE_MEDIA_EXPIRED_CODES,
    FAVORITE_V4_THRESHOLD,
};
use crate::transport::{HttpResponse, TransportError};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Assemble a Mars CDN TLV payload by hand from sorted `(key, value)` pairs:
/// `[for each pair: u32 be key_len, key, u32 be val_len, val]`.
fn hand_encoded_tlv(pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, v) in pairs {
        body.extend_from_slice(&(k.len() as u32).to_be_bytes());
        body.extend_from_slice(k.as_bytes());
        body.extend_from_slice(&(v.len() as u32).to_be_bytes());
        body.extend_from_slice(v);
    }
    body
}

fn reply_for_range(fields: &CdnFields, ciphertext: &[u8]) -> CdnFields {
    let start = integer(fields, "rangestart").unwrap() as usize;
    let end = (integer(fields, "rangeend").unwrap() as usize).min(ciphertext.len() - 1);
    let mut reply = CdnFields::new();
    for (k, v) in [
        ("ver", 0i64),
        ("seq", integer(fields, "seq").unwrap()),
        ("retcode", 0),
        ("rangestart", start as i64),
        ("rangeend", end as i64),
        ("totalsize", ciphertext.len() as i64),
    ] {
        put(&mut reply, k, v);
    }
    reply.insert("filedata".into(), ciphertext[start..=end].to_vec());
    reply
}

#[test]
fn request_wire_bytes_and_fields_match_expected_layout_for_each_kind_and_size() {
    let cdn = client();
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let data_id = "synth_data_01";
    let md5_hex = "0123456789abcdef0123456789abcdef";
    let data_file_key = favorite_file_key(data_id, md5_hex, false);
    let thumb_file_key = favorite_file_key(data_id, md5_hex, true);
    let md_file_key = favorite_note_body_file_key(data_id, md5_hex, true);

    assert_eq!(
        data_file_key,
        hex::encode(md5(format!("{data_id}{md5_hex}_data").as_bytes()))
    );
    assert_eq!(
        thumb_file_key,
        hex::encode(md5(format!("{data_id}{md5_hex}_thumb").as_bytes()))
    );
    assert_eq!(
        md_file_key,
        hex::encode(md5(format!("{data_id}{md5_hex}_data_md").as_bytes()))
    );

    let cases = [
        (
            "picture <= 25 MiB",
            FavoriteDownloadKind::Image,
            false,
            Some(1024),
            data_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024 - 1,
        ),
        (
            "picture thumbnail",
            FavoriteDownloadKind::Image,
            true,
            Some(512),
            thumb_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024 - 1,
        ),
        (
            "video thumbnail",
            FavoriteDownloadKind::Video,
            true,
            Some(512),
            thumb_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024 - 1,
        ),
        (
            "video <= 25 MiB",
            FavoriteDownloadKind::Video,
            false,
            Some(4 * 1024 * 1024),
            data_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_VIDEO,
            256 * 1024 - 1,
        ),
        (
            "video > 25 MiB stays on 10002 /downloadstorage",
            FavoriteDownloadKind::Video,
            false,
            Some(FAVORITE_V4_THRESHOLD as u64 + 1),
            data_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_VIDEO,
            512 * 1024 - 1,
        ),
        (
            "file <= 25 MiB",
            FavoriteDownloadKind::File,
            false,
            Some(FAVORITE_V4_THRESHOLD as u64),
            data_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            512 * 1024 - 1,
        ),
        (
            "file > 25 MiB uses 10007 /downloadstoragev4",
            FavoriteDownloadKind::File,
            false,
            Some(FAVORITE_V4_THRESHOLD as u64 + 1),
            data_file_key.as_str(),
            "/downloadstoragev4",
            FAVORITE_DOWNLOAD_FILETYPE_V4,
            512 * 1024 - 1,
        ),
        (
            "note body <= 25 MiB",
            FavoriteDownloadKind::NoteBody,
            false,
            Some(2048),
            md_file_key.as_str(),
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024 - 1,
        ),
    ];

    for (label, kind, thumbnail, expected_bytes, file_key, want_path, want_filetype, want_end) in
        cases
    {
        let descriptor = FavoriteDownloadDescriptor {
            file_id: "3057020100044b30490201000204synth".into(),
            aes_key: key.clone(),
            file_key: file_key.into(),
            kind,
            thumbnail,
            expected_bytes,
            expected_md5: Some(md5_hex.into()),
        };
        assert_eq!(descriptor.route_path(), want_path, "{label}");
        assert_eq!(descriptor.filetype(), want_filetype, "{label}");
        let fields = favorite_download_fields(&cdn.config, &descriptor, 1, 0, want_end);
        assert!(!fields.contains_key("aeskey"), "{label} must omit aeskey");
        let filetype_text = want_filetype.to_string();
        let rangeend_text = want_end.to_string();
        let expected_wire = hand_encoded_tlv(&[
            ("acceptdupack", b"1"),
            ("apptype", b"10"),
            ("authkey", b"synthetic-auth"),
            ("clientostype", b"synthetic-client"),
            ("clientversion", b"456"),
            ("enablehit", b"1"),
            ("existancecheck", b"0"),
            ("fileid", descriptor.file_id.as_bytes()),
            ("filekey", file_key.as_bytes()),
            ("filetype", filetype_text.as_bytes()),
            ("ipseq", b"0"),
            ("isstorevideo", b"0"),
            ("largesvideo", b"0"),
            ("lastretcode", b"0"),
            ("nettype", b"1"),
            ("nocheckaeskey", b"1"),
            ("rangeend", rangeend_text.as_bytes()),
            ("rangestart", b"0"),
            ("safeproto", b"1"),
            ("seq", b"1"),
            ("sourceflag", b"0"),
            ("ver", b"1"),
            ("weixinnum", b"12345"),
            ("wxautostart", b"0"),
            ("wxchattype", b"0"),
            ("wxmsgflag", b""),
        ]);
        let actual_wire = pack_cdn(&fields).unwrap();
        assert_eq!(actual_wire, expected_wire, "wire TLV mismatch for {label}");
    }
}

#[tokio::test]
async fn decrypts_independent_nist_and_openssl_aes_128_ecb_vectors() {
    // Independent vectors produced with NIST SP 800-38A F.1.1 key + OpenSSL
    // `enc -aes-128-ecb -nosalt` (not produced by this crate's own encoder).
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let vectors: &[(&str, Vec<u8>, &str)] = &[
        (
            "NIST SP 800-38A F.1.1 block 1 + PKCS#7 full padding block",
            hex::decode("6bc1bee22e409f96e93d7e117393172a").unwrap(),
            "3ad77bb40d7a3660a89ecaf32466ef97a254be88e037ddd9d79fb6411c3f9df8",
        ),
        (
            "non-block-aligned 25-byte plaintext",
            b"Hello Favorites download!".to_vec(),
            "5c7f5e1bd1ccbedab72d6a3ad37e3f8738cc0254af901bff49eadb932636eacc",
        ),
    ];

    for (label, expected_plain, ciphertext_hex) in vectors {
        let ciphertext = hex::decode(ciphertext_hex).unwrap();
        let expected_md5 = hex::encode(md5(expected_plain));
        let descriptor = FavoriteDownloadDescriptor {
            file_id: "fav-file-id-vector".into(),
            aes_key: key.clone(),
            file_key: favorite_file_key("d1", &expected_md5, false),
            kind: FavoriteDownloadKind::NoteBody,
            thumbnail: false,
            expected_bytes: Some(expected_plain.len() as u64),
            expected_md5: Some(expected_md5.clone()),
        };
        let http = PostHttp::new(move |path, fields| {
            assert_eq!(path, "/downloadstorage");
            assert_eq!(integer(fields, "apptype").unwrap(), 10);
            assert_eq!(
                integer(fields, "filetype").unwrap(),
                i64::from(FAVORITE_DOWNLOAD_FILETYPE_DATA)
            );
            assert_eq!(integer(fields, "wxchattype").unwrap(), 0);
            assert!(!fields.contains_key("aeskey"));
            Ok(reply_for_range(fields, &ciphertext))
        });
        let clock = RecordingClock::new(1_700_000_000);
        let downloaded = client()
            .download_favorite_with_progress_async(&descriptor, &http, &clock, |_, _| Ok(()))
            .await
            .unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(downloaded.bytes, *expected_plain, "{label}");
        assert_eq!(downloaded.md5, expected_md5, "{label}");
    }
}

#[tokio::test]
async fn multi_range_download_sends_aligned_ranges_and_verifies_size_and_md5() {
    let key = hex::decode("00112233445566778899aabbccddeeff").unwrap();
    // 300 KiB spans two 256 KiB ranges on `/downloadstorage`.
    let plaintext: Vec<u8> = (0..(300 * 1024 + 7)).map(|i| (i % 251) as u8).collect();
    let ciphertext = ecb_encrypt(&plaintext, &key).unwrap();
    let expected_md5 = hex::encode(md5(&plaintext));
    let descriptor = FavoriteDownloadDescriptor {
        file_id: "fav-multi-range".into(),
        aes_key: key,
        file_key: favorite_file_key("d2", &expected_md5, false),
        kind: FavoriteDownloadKind::File,
        thumbnail: false,
        expected_bytes: Some(plaintext.len() as u64),
        expected_md5: Some(expected_md5.clone()),
    };
    let seen_ranges = std::sync::Arc::new(Mutex::new(Vec::<(u64, u64, i64)>::new()));
    let seen = seen_ranges.clone();
    let ct = ciphertext.clone();
    let http = PostHttp::new(move |path, fields| {
        assert_eq!(path, "/downloadstorage");
        let start = integer(fields, "rangestart").unwrap() as u64;
        let end = integer(fields, "rangeend").unwrap() as u64;
        let seq = integer(fields, "seq").unwrap();
        seen.lock().unwrap().push((start, end, seq));
        Ok(reply_for_range(fields, &ct))
    });
    let clock = RecordingClock::new(1_700_000_000);
    let downloaded = client()
        .download_favorite_with_progress_async(&descriptor, &http, &clock, |_, _| Ok(()))
        .await
        .unwrap();
    assert_eq!(downloaded.bytes, plaintext);
    assert_eq!(downloaded.md5, expected_md5);
    assert_eq!(
        *seen_ranges.lock().unwrap(),
        vec![(0, 262_143, 1), (262_144, (ciphertext.len() - 1) as u64, 2),]
    );
}

#[tokio::test]
async fn rejects_size_or_md5_mismatch() {
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let ciphertext =
        hex::decode("5c7f5e1bd1ccbedab72d6a3ad37e3f8738cc0254af901bff49eadb932636eacc").unwrap();
    let good_md5 = hex::encode(md5(b"Hello Favorites download!"));
    let bad_md5 = "f".repeat(32);

    // Wrong advertised size fails immediately against ciphertext totalsize.
    let wrong_size = FavoriteDownloadDescriptor {
        file_id: "fav-bad-size".into(),
        aes_key: key.clone(),
        file_key: favorite_file_key("d3", &good_md5, false),
        kind: FavoriteDownloadKind::File,
        thumbnail: false,
        expected_bytes: Some(99),
        expected_md5: Some(good_md5.clone()),
    };
    let ct = ciphertext.clone();
    let http = PostHttp::new(move |_, fields| Ok(reply_for_range(fields, &ct)));
    let err = client()
        .download_favorite_with_progress_async(
            &wrong_size,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
        )
        .await
        .err()
        .expect("expected download error");
    assert!(err.to_string().contains("size mismatch"), "{err}");

    // Wrong MD5 fails after decrypting.
    let wrong_md5 = FavoriteDownloadDescriptor {
        file_id: "fav-bad-md5".into(),
        aes_key: key,
        file_key: favorite_file_key("d3", &bad_md5, false),
        kind: FavoriteDownloadKind::File,
        thumbnail: false,
        expected_bytes: Some(25),
        expected_md5: Some(bad_md5),
    };
    let ct = ciphertext;
    let http = PostHttp::new(move |_, fields| Ok(reply_for_range(fields, &ct)));
    let err = client()
        .download_favorite_with_progress_async(
            &wrong_md5,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
        )
        .await
        .err()
        .expect("expected download error");
    assert!(err.to_string().contains("checksum mismatch"), "{err}");
}

#[tokio::test]
async fn expired_codes_stop_immediately_without_retries() {
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    for code in FAVORITE_MEDIA_EXPIRED_CODES {
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let http = PostHttp::new(move |_, fields| {
            count.fetch_add(1, Ordering::SeqCst);
            let mut reply = CdnFields::new();
            put(&mut reply, "ver", 0);
            put(&mut reply, "seq", integer(fields, "seq").unwrap());
            put(&mut reply, "retcode", code);
            Ok(reply)
        });
        let descriptor = FavoriteDownloadDescriptor {
            file_id: "fav-expired".into(),
            aes_key: key.clone(),
            file_key: favorite_file_key("d4", "", false),
            kind: FavoriteDownloadKind::Image,
            thumbnail: false,
            expected_bytes: Some(128),
            expected_md5: None,
        };
        let err = client()
            .download_favorite_with_progress_async(
                &descriptor,
                &http,
                &RecordingClock::new(1_700_000_000),
                |_, _| Ok(()),
            )
            .await
            .err()
            .expect("expected expired error");
        let rejected = ServiceRejected::find(&err).expect("ServiceRejected expected");
        assert_eq!(rejected.service, Service::CdnDownload);
        assert_eq!(rejected.code, code as i32);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "expired code {code} must not retry"
        );
    }
}

#[tokio::test]
async fn retryable_server_and_network_errors_retry_and_recover() {
    struct FlakyHttp {
        calls: AtomicUsize,
        ciphertext: Vec<u8>,
    }
    impl HttpTransport for FlakyHttp {
        fn send<'a>(
            &'a self,
            request: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<HttpResponse>> {
            let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
            let ciphertext = self.ciphertext.clone();
            Box::pin(async move {
                let fields = unpack_cdn(&request.body)?;
                match attempt {
                    0 => Err(anyhow::Error::new(TransportError::Disconnected)),
                    1 => {
                        let mut reply = CdnFields::new();
                        put(&mut reply, "ver", 0);
                        put(&mut reply, "seq", integer(&fields, "seq")?);
                        put(&mut reply, "retcode", -5102902i64);
                        put(&mut reply, "isoverload", 1);
                        Ok(HttpResponse {
                            status: 200,
                            headers: vec![],
                            body: pack_cdn(&reply)?,
                        })
                    }
                    _ => {
                        let reply = reply_for_range(&fields, &ciphertext);
                        Ok(HttpResponse {
                            status: 200,
                            headers: vec![],
                            body: pack_cdn(&reply)?,
                        })
                    }
                }
            })
        }
    }

    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let ciphertext =
        hex::decode("5c7f5e1bd1ccbedab72d6a3ad37e3f8738cc0254af901bff49eadb932636eacc").unwrap();
    let http = FlakyHttp {
        calls: AtomicUsize::new(0),
        ciphertext,
    };
    let descriptor = FavoriteDownloadDescriptor {
        file_id: "fav-retry".into(),
        aes_key: key,
        file_key: favorite_file_key("d5", "", false),
        kind: FavoriteDownloadKind::File,
        thumbnail: false,
        expected_bytes: Some(25),
        expected_md5: None,
    };
    let downloaded = client()
        .download_favorite_with_progress_async(
            &descriptor,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(downloaded.bytes, b"Hello Favorites download!");
    assert_eq!(http.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn rejects_unaligned_non_final_chunk_to_keep_ecb_offsets_aligned() {
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let plaintext = vec![0x42u8; 500];
    let ciphertext = ecb_encrypt(&plaintext, &key).unwrap();
    assert_eq!(ciphertext.len(), 512);
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let ct = ciphertext.clone();
    // Server returns a short non-final chunk of 100 bytes (not a multiple of 16).
    let http = PostHttp::new(move |_, fields| {
        count.fetch_add(1, Ordering::SeqCst);
        let mut reply = CdnFields::new();
        for (k, v) in [
            ("ver", 0i64),
            ("seq", integer(fields, "seq").unwrap()),
            ("retcode", 0),
            ("rangestart", 0),
            ("rangeend", 99),
            ("totalsize", ct.len() as i64),
        ] {
            put(&mut reply, k, v);
        }
        reply.insert("filedata".into(), ct[..100].to_vec());
        Ok(reply)
    });
    let descriptor = FavoriteDownloadDescriptor {
        file_id: "fav-unaligned".into(),
        aes_key: key,
        file_key: favorite_file_key("d6", "", false),
        kind: FavoriteDownloadKind::File,
        thumbnail: false,
        expected_bytes: Some(plaintext.len() as u64),
        expected_md5: None,
    };
    let err = client()
        .download_favorite_with_progress_async(
            &descriptor,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
        )
        .await
        .err()
        .expect("unaligned non-final chunk must fail");
    assert!(
        err.to_string().contains("Inconsistent CDN range response"),
        "{err}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn enforces_image_and_in_memory_plaintext_bounds() {
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();

    // 1. Advertised picture over MAX_NATIVE_UPLOAD_BYTES fails before any HTTP request.
    let pre_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let count = pre_calls.clone();
    let http = PostHttp::new(move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        anyhow::bail!("must not reach transport")
    });
    let oversized_image = FavoriteDownloadDescriptor {
        file_id: "fav-big-img".into(),
        aes_key: key.clone(),
        file_key: favorite_file_key("d7", "", false),
        kind: FavoriteDownloadKind::Image,
        thumbnail: false,
        expected_bytes: Some(MAX_NATIVE_UPLOAD_BYTES as u64 + 1),
        expected_md5: None,
    };
    let mut sink = Vec::new();
    let err = client()
        .download_favorite_to_with_progress_async(
            &oversized_image,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
            &mut sink,
        )
        .await
        .expect_err("oversized image must fail before downloading");
    assert!(err.to_string().contains("image_size_limit"), "{err}");
    assert_eq!(pre_calls.load(Ordering::SeqCst), 0);

    // 2. Unknown-size image whose server claims totalsize above MAX_NATIVE_UPLOAD_BYTES
    //    is rejected on the first chunk without buffering more chunks.
    let reply_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let count = reply_calls.clone();
    let oversize_ct = ((MAX_NATIVE_UPLOAD_BYTES / 16 + 2) * 16) as i64;
    let http = PostHttp::new(move |_, fields| {
        count.fetch_add(1, Ordering::SeqCst);
        let mut reply = CdnFields::new();
        for (k, v) in [
            ("ver", 0i64),
            ("seq", integer(fields, "seq").unwrap()),
            ("retcode", 0),
            ("rangestart", 0),
            ("rangeend", 15),
            ("totalsize", oversize_ct),
        ] {
            put(&mut reply, k, v);
        }
        reply.insert("filedata".into(), vec![0u8; 16]);
        Ok(reply)
    });
    let unknown_image = FavoriteDownloadDescriptor {
        file_id: "fav-unknown-img".into(),
        aes_key: key,
        file_key: favorite_file_key("d8", "", false),
        kind: FavoriteDownloadKind::Image,
        thumbnail: false,
        expected_bytes: None,
        expected_md5: None,
    };
    let err = client()
        .download_favorite_with_progress_async(
            &unknown_image,
            &http,
            &RecordingClock::new(1_700_000_000),
            |_, _| Ok(()),
        )
        .await
        .err()
        .expect("oversized server reply must be rejected");
    assert!(err.to_string().contains("image_size_limit"), "{err}");
    assert_eq!(reply_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn exact_25_mib_boundary_routes_and_chunk_sizes() {
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    let make = |kind, size| FavoriteDownloadDescriptor {
        file_id: "fav-boundary".into(),
        aes_key: key.clone(),
        file_key: favorite_file_key("d9", "", false),
        kind,
        thumbnail: false,
        expected_bytes: Some(size),
        expected_md5: None,
    };
    let below = make(FavoriteDownloadKind::File, FAVORITE_V4_THRESHOLD as u64 - 1);
    assert_eq!(
        (
            below.uses_v4(),
            below.route_path(),
            below.filetype(),
            below.chunk_bytes()
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024
        )
    );
    let exact = make(FavoriteDownloadKind::File, FAVORITE_V4_THRESHOLD as u64);
    assert_eq!(
        (
            exact.uses_v4(),
            exact.route_path(),
            exact.filetype(),
            exact.chunk_bytes()
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            512 * 1024
        )
    );
    let above = make(FavoriteDownloadKind::File, FAVORITE_V4_THRESHOLD as u64 + 1);
    assert_eq!(
        (
            above.uses_v4(),
            above.route_path(),
            above.filetype(),
            above.chunk_bytes()
        ),
        (
            true,
            "/downloadstoragev4",
            FAVORITE_DOWNLOAD_FILETYPE_V4,
            512 * 1024
        )
    );
    let big_video = make(
        FavoriteDownloadKind::Video,
        FAVORITE_V4_THRESHOLD as u64 + 1,
    );
    assert_eq!(
        (
            big_video.uses_v4(),
            big_video.route_path(),
            big_video.filetype(),
            big_video.chunk_bytes(),
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_VIDEO,
            512 * 1024
        )
    );
    let sight = make(FavoriteDownloadKind::Sight, 1024 * 1024);
    assert_eq!(
        (
            sight.uses_v4(),
            sight.route_path(),
            sight.filetype(),
            sight.chunk_bytes(),
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_SIGHT,
            256 * 1024
        )
    );
    let big_sight = make(
        FavoriteDownloadKind::Sight,
        FAVORITE_V4_THRESHOLD as u64 + 1,
    );
    assert_eq!(
        (
            big_sight.uses_v4(),
            big_sight.route_path(),
            big_sight.filetype(),
            big_sight.chunk_bytes(),
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_SIGHT,
            512 * 1024
        )
    );
    let mut sight_thumb = make(FavoriteDownloadKind::Sight, 4096);
    sight_thumb.thumbnail = true;
    assert_eq!(
        (
            sight_thumb.uses_v4(),
            sight_thumb.route_path(),
            sight_thumb.filetype(),
            sight_thumb.chunk_bytes(),
        ),
        (
            false,
            "/downloadstorage",
            FAVORITE_DOWNLOAD_FILETYPE_DATA,
            256 * 1024
        )
    );
}

#[tokio::test]
async fn http_403_and_404_fail_without_retrying() {
    struct StatusHttp {
        status: u16,
        calls: AtomicUsize,
    }
    impl HttpTransport for StatusHttp {
        fn send<'a>(
            &'a self,
            _: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<HttpResponse>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let status = self.status;
            Box::pin(async move {
                Ok(HttpResponse {
                    status,
                    headers: vec![],
                    body: vec![],
                })
            })
        }
    }
    let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
    for status in [403u16, 404u16] {
        let http = StatusHttp {
            status,
            calls: AtomicUsize::new(0),
        };
        let descriptor = FavoriteDownloadDescriptor {
            file_id: format!("fav-http-{status}"),
            aes_key: key.clone(),
            file_key: favorite_file_key("d10", "", false),
            kind: FavoriteDownloadKind::Image,
            thumbnail: false,
            expected_bytes: Some(128),
            expected_md5: None,
        };
        let err = client()
            .download_favorite_with_progress_async(
                &descriptor,
                &http,
                &RecordingClock::new(1_700_000_000),
                |_, _| Ok(()),
            )
            .await
            .err()
            .expect("HTTP 403/404 must fail");
        let http_err = err
            .downcast_ref::<crate::CdnHttpStatus>()
            .expect("CdnHttpStatus expected");
        assert_eq!(http_err.status, status);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    }
}
