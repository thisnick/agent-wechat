//! Edge-case, integrity, cancellation, memory-bound and retryability tests for
//! Favorites media downloads.
use super::super::concurrency_tests::wait_for_job;
use super::tests::{
    fixture, large_synthetic_md5, seed_favorite, synthetic_jpeg, synthetic_mp4, synthetic_png,
    transfer_request, ScriptedReply, KEY,
};
use super::xml::{find_data_item, validate_note_body_reader_chunked, MAX_FAVORITE_IMAGE_BYTES};
use super::*;
use std::io::Cursor;
use wechat_protocol::favorites::{
    favorite_file_key, FAVORITE_DOWNLOAD_FILETYPE_DATA, FAVORITE_DOWNLOAD_FILETYPE_SIGHT,
    FAVORITE_DOWNLOAD_FILETYPE_V4, FAVORITE_DOWNLOAD_FILETYPE_VIDEO, FAVORITE_V4_THRESHOLD,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_adoption_requires_valid_matching_md5_and_size_and_rejects_malformed_md5() {
    let (_tmp, core, cdn) = fixture();
    let payload = b"authentic favorite payload bytes".to_vec();
    let good_md5 = hex_string(&wechat_protocol::crypto::md5(&payload));
    let other_payload = b"different bytes of exact length!".to_vec();
    assert_eq!(payload.len(), other_payload.len());

    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_wrong_md5\"><datatitle>a.bin</datatitle>\
           <cdn_dataurl>cid-wm</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{len}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_wrong_size\"><datatitle>b.bin</datatitle>\
           <cdn_dataurl>cid-ws</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{wrong_len}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_no_md5\"><datatitle>c.bin</datatitle>\
           <cdn_dataurl>cid-nm</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>{len}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_bad_md5\"><datatitle>d.bin</datatitle>\
           <cdn_dataurl>cid-bm</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>not-a-valid-32-hex-md5</fullmd5><fullsize>{len}</fullsize></dataitem>\
         </datalist></favitem>",
        len = payload.len(),
        wrong_len = payload.len() + 7,
    );
    seed_favorite(&core, 50, 18, &xml);

    // Pre-populate official V2 files for wrong_md5 (different bytes), wrong_size (right bytes,
    // XML fullsize disagrees), and no_md5 (file exists at md5="" key, but XML has no MD5).
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-cache-adopt").unwrap();
    for (data_id, md5_input, bytes) in [
        ("d_wrong_md5", good_md5.as_str(), other_payload.as_slice()),
        ("d_wrong_size", good_md5.as_str(), payload.as_slice()),
        ("d_no_md5", "", payload.as_slice()),
    ] {
        let fk = favorite_file_key(data_id, md5_input, false);
        wechat_profile::apply_favorite_media(
            &location,
            &keys,
            FavoriteMediaSlot::Data,
            &fk,
            wechat_profile::MediaPayload::Bytes(bytes),
            &options,
        )
        .unwrap();
    }

    // 1. Official file with wrong MD5 is not adopted.
    let wm = core.favorite_item_assets("one", 50, "d_wrong_md5").unwrap();
    assert_eq!(wm[0].state, "pending");

    // 2. Official file with wrong advertised size is not adopted.
    let ws = core
        .favorite_item_assets("one", 50, "d_wrong_size")
        .unwrap();
    assert_eq!(ws[0].state, "pending");

    // 3. Official file with no MD5 in XML is never adopted; transfer downloads from CDN
    //    and validates exact size match.
    let nm = core.favorite_item_assets("one", 50, "d_no_md5").unwrap();
    assert_eq!(nm[0].state, "pending");
    cdn.push("cid-nm", ScriptedReply::Bytes(payload.clone()));
    let j_nm = core
        .start_favorite_media_transfer(
            "one",
            50,
            "d_no_md5",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_nm.id).await, "available");
    assert_eq!(cdn.call_count(), 1);

    // 4. Present but malformed MD5 makes the copy `unsupported` with `media_metadata_invalid`.
    let bm = core.favorite_item_assets("one", 50, "d_bad_md5").unwrap();
    assert_eq!(bm.len(), 1);
    assert_eq!(bm[0].state, "unsupported");
    assert_eq!(bm[0].reason.as_deref(), Some("media_metadata_invalid"));
    assert!(!bm[0].retryable);
    let err = core
        .start_favorite_media_transfer(
            "one",
            50,
            "d_bad_md5",
            transfer_request(MediaVariant::Original),
        )
        .unwrap_err();
    assert!(codes::MEDIA_METADATA_INVALID.is(&err), "{err:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_cancelled_queued_job_and_expired_then_adopted_asset_do_not_block_transfers() {
    let (_tmp, core, cdn) = fixture();
    let file_a = b"re-download after logout cancel".to_vec();
    let md5_a = hex_string(&wechat_protocol::crypto::md5(&file_a));
    let file_b = b"adopted after earlier expiry!!".to_vec();
    let md5_b = hex_string(&wechat_protocol::crypto::md5(&file_b));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_logout\"><datatitle>a.bin</datatitle>\
           <cdn_dataurl>cid-logout</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5_a}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_exp_adopt\"><datatitle>b.bin</datatitle>\
           <cdn_dataurl>cid-exp-adopt</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5_b}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        file_a.len(),
        file_b.len(),
    );
    seed_favorite(&core, 51, 18, &xml);

    // 1. Create a queued job without running its worker, then cancel it via `begin_logout`.
    let listed_a = core.favorite_item_assets("one", 51, "d_logout").unwrap();
    let (queued, created) = core
        .store
        .create_media_job(
            "one",
            "job_logout_queued",
            &format!("download:{}", listed_a[0].id),
            &digest(listed_a[0].id.as_bytes()),
            "download",
            &json!({"assetId": listed_a[0].id, "favoriteId": 51, "completedBytes": 0}),
            b"",
        )
        .unwrap();
    assert!(created && queued.state == "queued");
    core.store
        .begin_logout(
            &wechat_store::Operation {
                id: "op_logout_fav".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "running".into(),
                result: json!({}),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            b"epoch-2",
        )
        .unwrap();
    assert_eq!(
        core.store
            .media_job("one", "job_logout_queued")
            .unwrap()
            .state,
        "cancelled"
    );
    // Sign back in and request a fresh transfer: must start a new job and succeed.
    core.store.clear_runtime("one", "logged-out").unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    cdn.push("cid-logout", ScriptedReply::Bytes(file_a.clone()));
    let job_after = core
        .start_favorite_media_transfer(
            "one",
            51,
            "d_logout",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(job_after.id, "job_logout_queued");
    assert_eq!(wait_for_job(&core, &job_after.id).await, "available");
    assert_eq!(
        core.media_content("one", &listed_a[0].id).unwrap().bytes,
        file_a
    );

    // 2. Earlier transfer expires; later verified official cache file appears on disk ->
    //    adoption succeeds and a transfer returns `available` instead of the stale expired job.
    cdn.push("cid-exp-adopt", ScriptedReply::CdnCode(-5103059));
    let j_exp = core
        .start_favorite_media_transfer(
            "one",
            51,
            "d_exp_adopt",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_exp.id).await, "expired");
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "adopt-after-exp").unwrap();
    let fk_b = favorite_file_key("d_exp_adopt", &md5_b, false);
    wechat_profile::apply_favorite_media(
        &location,
        &keys,
        FavoriteMediaSlot::Data,
        &fk_b,
        wechat_profile::MediaPayload::Bytes(&file_b),
        &options,
    )
    .unwrap();
    let j_avail = core
        .start_favorite_media_transfer(
            "one",
            51,
            "d_exp_adopt",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j_avail.id, j_exp.id);
    assert_eq!(j_avail.state, "available");
    assert_eq!(
        core.media_content("one", j_avail.asset_id.as_deref().unwrap())
            .unwrap()
            .bytes,
        file_b
    );
}

#[test]
fn streaming_note_body_ascii_probes_can_end_inside_a_utf8_character() {
    for html in ["<p>中文</p>", "<p>ABCD知</p>", "<p>📝</p>"] {
        for chunk in 1..=html.len() {
            let (mime, _) =
                validate_note_body_reader_chunked(&mut Cursor::new(html.as_bytes()), false, chunk)
                    .unwrap();
            assert_eq!(mime, "text/html");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_note_body_validation_checks_utf8_bom_prolog_favitem_binary_and_markdown() {
    // 1. Direct streaming validator checks with small chunks (64 bytes and 13 bytes):
    //    - Multibyte UTF-8 character ("你" = E4 BD A0) straddling the 64-byte mark.
    let mut cross_64 = "a".repeat(63).into_bytes();
    cross_64.extend_from_slice("你好<p>ok</p>".as_bytes());
    let (mime, _) =
        validate_note_body_reader_chunked(&mut Cursor::new(&cross_64), false, 64).unwrap();
    assert_eq!(mime, "text/html");
    let (md_mime, _) =
        validate_note_body_reader_chunked(&mut Cursor::new(b"# heading\nbody"), true, 7).unwrap();
    assert_eq!(md_mime, "text/markdown");

    //    - UTF-8 BOM and `<?xml ...?>` prolog before valid HTML are accepted.
    let bom_html = "\u{FEFF}  <?xml version=\"1.0\" encoding=\"utf-8\"?>\n  <div>ok</div>";
    assert_eq!(
        validate_note_body_reader_chunked(&mut Cursor::new(bom_html.as_bytes()), false, 13)
            .unwrap()
            .0,
        "text/html"
    );

    //    - BOM / prolog + `<favitem`, raw `<favitem>`, binary bytes, and truncated UTF-8 fail.
    let bad_inputs: &[Vec<u8>] = &[
        b"<favitem type=\"18\"><desc>raw</desc></favitem>".to_vec(),
        "\u{FEFF}  <?xml version=\"1.0\"?>\n  <FAVITEM type=\"18\"/>"
            .as_bytes()
            .to_vec(),
        b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\t<favitem>".to_vec(),
        [&b"<p>ok</p>"[..], &[0xff, 0xfe, 0x00, 0x80]].concat(),
        [&b"<p>ok</p>"[..], &[0xe4, 0xbd]].concat(),
        b"".to_vec(),
    ];
    for bad in bad_inputs {
        let err = validate_note_body_reader_chunked(&mut Cursor::new(bad), false, 13).unwrap_err();
        assert!(
            codes::MEDIA_INTEGRITY_FAILED.is(&err),
            "input={bad:?}: {err:#}"
        );
    }

    // 2. End-to-end core: raw `<favitem>` note body is rejected; Markdown note serves
    //    `text/markdown`; changing `<datafmt>` changes `identity_hash`.
    let (_tmp, core, cdn) = fixture();
    let raw_xml = b"<?xml version=\"1.0\"?><favitem type=\"18\"/>".to_vec();
    let raw_md5 = hex_string(&wechat_protocol::crypto::md5(&raw_xml));
    let md_body = b"# Markdown note\n\nHello".to_vec();
    let md_md5 = hex_string(&wechat_protocol::crypto::md5(&md_body));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_raw\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>htm</datafmt><cdn_dataurl>cid-raw</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{raw_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_md\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>md</datafmt><cdn_dataurl>cid-md</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        raw_xml.len(),
        md_body.len(),
    );
    seed_favorite(&core, 52, 18, &xml);

    cdn.push("cid-raw", ScriptedReply::Bytes(raw_xml));
    let j_raw = core
        .start_favorite_media_transfer("one", 52, "d_raw", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_raw.id).await, "failed");
    let a_raw = core
        .media_asset("one", j_raw.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(a_raw.reason.as_deref(), Some("media_integrity_failed"));

    cdn.push("cid-md", ScriptedReply::Bytes(md_body.clone()));
    let j_md = core
        .start_favorite_media_transfer("one", 52, "d_md", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_md.id).await, "available");
    let md_content = core
        .media_content("one", j_md.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(md_content.content_type, "text/markdown");
    assert_eq!(md_content.bytes, md_body);

    // Changing `<datafmt>` changes `identity_hash`.
    let item_htm = find_data_item(
        &xml.replace("<datafmt>md</datafmt>", "<datafmt>htm</datafmt>"),
        "d_md",
    )
    .unwrap();
    let item_md = find_data_item(&xml, "d_md").unwrap();
    assert_ne!(
        item_htm.identity_hash(52).unwrap(),
        item_md.identity_hash(52).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_bounds_refuse_oversized_pictures_and_stream_unknown_size_note_bodies() {
    let (_tmp, core, cdn) = fixture();
    let oversize_img = MAX_FAVORITE_IMAGE_BYTES as u64 + 1;
    let unknown_note = b"<p>Streamed note body with unknown size</p>".to_vec();
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"2\" dataid=\"d_big_img\" htmlid=\"WeNote_1\">\
           <datafmt>jpg</datafmt><cdn_dataurl>cid-big-img</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>{oversize_img}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_unk_note\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>htm</datafmt><cdn_dataurl>cid-unk-note</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
         </dataitem>\
         </datalist></favitem>"
    );
    seed_favorite(&core, 53, 18, &xml);

    // Picture over MAX_FAVORITE_IMAGE_BYTES is marked unsupported before any download.
    let big = core.favorite_item_assets("one", 53, "d_big_img").unwrap();
    assert_eq!(big.len(), 1);
    assert_eq!(big[0].state, "unsupported");
    assert_eq!(big[0].reason.as_deref(), Some("image_size_limit"));
    assert!(!big[0].retryable);
    let err = core
        .start_favorite_media_transfer(
            "one",
            53,
            "d_big_img",
            transfer_request(MediaVariant::Original),
        )
        .unwrap_err();
    assert!(codes::IMAGE_SIZE_LIMIT.is(&err), "{err:#}");
    assert_eq!(cdn.call_count(), 0);

    // Note body with unknown size streams via `download_favorite_to` (never in-memory).
    cdn.push("cid-unk-note", ScriptedReply::Bytes(unknown_note.clone()));
    let j_note = core
        .start_favorite_media_transfer(
            "one",
            53,
            "d_unk_note",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_note.id).await, "available");
    assert_eq!(cdn.streamed_call_count(), 1);
    assert_eq!(cdn.memory_call_count(), 0);
    assert_eq!(
        core.media_content("one", j_note.asset_id.as_deref().unwrap())
            .unwrap()
            .bytes,
        unknown_note
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_403_404_are_renewable_while_image_decode_failure_stays_final() {
    let (_tmp, core, cdn) = fixture();
    let good_png = synthetic_png();
    let good_md5 = hex_string(&wechat_protocol::crypto::md5(&good_png));
    // Corrupt PNG (keeps chunk framing + IEND trailer, corrupts CRC/data) ->
    // `image_decode_failed` (`failed`, `retryable: false`).
    let mut bad_img = synthetic_png();
    let mid = bad_img.len() / 2;
    bad_img[mid] ^= 0xff;
    let bad_img_md5 = hex_string(&wechat_protocol::crypto::md5(&bad_img));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"2\" dataid=\"d_403\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-403</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_404\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-404</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_bad_img\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-bad-img</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{bad_img_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        good_png.len(),
        good_png.len(),
        bad_img.len(),
    );
    seed_favorite(&core, 54, 18, &xml);

    // 1. CDN 403 -> `failed` (`media_service_rejected`, NOT `expired`), `retryable: true`;
    //    an explicit transfer starts a new job and succeeds.
    cdn.push("cid-403", ScriptedReply::HttpStatus(403));
    let j403 = core
        .start_favorite_media_transfer("one", 54, "d_403", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j403.id).await, "failed");
    let a403 = core
        .media_asset("one", j403.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (a403.state.as_str(), a403.reason.as_deref(), a403.retryable),
        ("failed", Some("media_service_rejected"), true)
    );
    assert!(core.favorite_item_assets("one", 54, "d_403").unwrap()[0].retryable);
    assert!(core.store.media_job("one", &j403.id).unwrap().retryable);
    cdn.push("cid-403", ScriptedReply::Bytes(good_png.clone()));
    let j403_retry = core
        .start_favorite_media_transfer("one", 54, "d_403", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_ne!(j403_retry.id, j403.id);
    assert_eq!(wait_for_job(&core, &j403_retry.id).await, "available");

    // 2. CDN 404 -> `failed` (`media_service_rejected`), `retryable: true`;
    //    explicit `/media-jobs/{id}/retry` renews the same job and succeeds.
    cdn.push("cid-404", ScriptedReply::HttpStatus(404));
    let j404 = core
        .start_favorite_media_transfer("one", 54, "d_404", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j404.id).await, "failed");
    assert!(core.store.media_job("one", &j404.id).unwrap().retryable);
    cdn.push("cid-404", ScriptedReply::Bytes(good_png));
    let retried = core.retry_media_job("one", &j404.id).unwrap();
    assert_eq!(retried.id, j404.id);
    assert_eq!(wait_for_job(&core, &j404.id).await, "available");

    // 3. Undecodable image bytes -> `failed` (`image_decode_failed`), `retryable: false`;
    //    neither a repeat transfer nor `/retry` starts a new attempt.
    let before = cdn.call_count();
    cdn.push("cid-bad-img", ScriptedReply::Bytes(bad_img));
    let j_bad = core
        .start_favorite_media_transfer(
            "one",
            54,
            "d_bad_img",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_bad.id).await, "failed");
    let asset = core
        .media_asset("one", j_bad.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (
            asset.state.as_str(),
            asset.reason.as_deref(),
            asset.retryable
        ),
        ("failed", Some("image_decode_failed"), false)
    );
    assert!(!core.favorite_item_assets("one", 54, "d_bad_img").unwrap()[0].retryable);
    let j_bad2 = core
        .start_favorite_media_transfer(
            "one",
            54,
            "d_bad_img",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!((j_bad2.id, j_bad2.retryable), (j_bad.id.clone(), false));
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&core.retry_media_job("one", &j_bad.id).unwrap_err()));
    assert_eq!(cdn.call_count() - before, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn processing_and_authorization_changed_failures_are_renewable() {
    let (_tmp, core, cdn) = fixture();
    let payload = b"recoverable favorite attachment payload".to_vec();
    let md5 = hex_string(&wechat_protocol::crypto::md5(&payload));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_enospc\"><datatitle>disk.bin</datatitle>\
           <cdn_dataurl>cid-enospc</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_auth\"><datatitle>auth.bin</datatitle>\
           <cdn_dataurl>cid-auth</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        payload.len(),
        payload.len(),
    );
    seed_favorite(&core, 59, 18, &xml);

    // 1. ENOSPC-style `media_processing_failed` reports `retryable: true` and renews.
    cdn.push("cid-enospc", ScriptedReply::ProcessingError);
    let j1 = core
        .start_favorite_media_transfer(
            "one",
            59,
            "d_enospc",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j1.id).await, "failed");
    let a1 = core
        .media_asset("one", j1.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (a1.reason.as_deref(), a1.retryable),
        (Some("media_processing_failed"), true)
    );
    assert!(core.store.media_job("one", &j1.id).unwrap().retryable);
    cdn.push("cid-enospc", ScriptedReply::Bytes(payload.clone()));
    let j2 = core
        .start_favorite_media_transfer(
            "one",
            59,
            "d_enospc",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j2.id, j1.id);
    assert_eq!(wait_for_job(&core, &j2.id).await, "available");

    // 2. `media_authorization_changed` (logout epoch rotated during transfer) is renewable.
    cdn.push("cid-auth", ScriptedReply::Bytes(payload.clone()));
    let started = cdn.hold();
    let ja1 = core
        .start_favorite_media_transfer(
            "one",
            59,
            "d_auth",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(started.recv().unwrap(), "cid-auth");
    core.store
        .put_runtime("one", "logout-epoch", b"epoch-rotated")
        .unwrap();
    cdn.release();
    assert_eq!(wait_for_job(&core, &ja1.id).await, "failed");
    let aa = core
        .media_asset("one", ja1.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (aa.reason.as_deref(), aa.retryable),
        (Some("media_authorization_changed"), true)
    );
    assert!(core.store.media_job("one", &ja1.id).unwrap().retryable);
    cdn.push("cid-auth", ScriptedReply::Bytes(payload.clone()));
    let ja2 = core
        .start_favorite_media_transfer(
            "one",
            59,
            "d_auth",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(ja2.id, ja1.id);
    assert_eq!(wait_for_job(&core, &ja2.id).await, "available");
    assert_eq!(core.media_content("one", &aa.id).unwrap().bytes, payload);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_running_or_queued_download_leaves_no_bytes_and_allows_new_transfer() {
    let (_tmp, core, cdn) = fixture();
    let img = synthetic_png();
    let img_md5 = hex_string(&wechat_protocol::crypto::md5(&img));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"2\" dataid=\"d_cancel\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-cancel</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{img_md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        img.len(),
    );
    seed_favorite(&core, 55, 18, &xml);

    // 1. Cancel a queued download before it starts: no bytes in store or official cache.
    let listed = core.favorite_item_assets("one", 55, "d_cancel").unwrap();
    let asset_id = listed[0].id.clone();
    let (queued, created) = core
        .store
        .create_media_job(
            "one",
            "job_cancel_queued",
            &format!("download:{asset_id}"),
            &digest(asset_id.as_bytes()),
            "download",
            &json!({"assetId": asset_id, "favoriteId": 55, "completedBytes": 0}),
            b"",
        )
        .unwrap();
    assert!(created && queued.state == "queued");
    let cancelled_queued = core.cancel_media_job("one", &queued.id).unwrap();
    assert_eq!(cancelled_queued.state, "cancelled");
    assert!(!core.store.media_asset_cached("one", &asset_id).unwrap());
    let (location, _) = core.profile_location_keys("one").unwrap();
    let fk = favorite_file_key("d_cancel", &img_md5, false);
    let cache_path = location
        .root()
        .join(format!("business/favorite/data/{}/{fk}", &fk[..2]));
    assert!(!cache_path.exists());

    // 2. Cancel a running download mid-flight: no bytes in store or official cache.
    cdn.push("cid-cancel", ScriptedReply::Bytes(img.clone()));
    let started_rx = cdn.hold();
    let j1 = core
        .start_favorite_media_transfer(
            "one",
            55,
            "d_cancel",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j1.id, queued.id);
    assert_eq!(started_rx.recv().unwrap(), "cid-cancel");
    core.cancel_media_job("one", &j1.id).unwrap();
    cdn.release();
    assert_eq!(wait_for_job(&core, &j1.id).await, "cancelled");

    assert!(!core.store.media_asset_cached("one", &asset_id).unwrap());
    assert!(!cache_path.exists());

    // 3. A fresh transfer after cancellation starts a new job and succeeds.
    cdn.push("cid-cancel", ScriptedReply::Bytes(img.clone()));
    let j2 = core
        .start_favorite_media_transfer(
            "one",
            55,
            "d_cancel",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j2.id, j1.id);
    assert_eq!(wait_for_job(&core, &j2.id).await, "available");
    assert_eq!(core.media_content("one", &asset_id).unwrap().bytes, img);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_25_mib_boundary_routes_file_10001_vs_10007_and_video_10002() {
    let (_tmp, core, cdn) = fixture();
    let exact = FAVORITE_V4_THRESHOLD as u64;
    let over = exact + 1;
    let md5_exact = large_synthetic_md5(exact, false);
    let md5_over = large_synthetic_md5(over, false);
    let md5_vid = large_synthetic_md5(over, true);
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_exact\"><datatitle>exact.bin</datatitle>\
           <cdn_dataurl>cid-exact</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5_exact}</fullmd5><fullsize>{exact}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_over\"><datatitle>over.bin</datatitle>\
           <cdn_dataurl>cid-over</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5_over}</fullmd5><fullsize>{over}</fullsize></dataitem>\
         <dataitem datatype=\"4\" dataid=\"d_vid\"><datafmt>mp4</datafmt>\
           <cdn_dataurl>cid-vid-over</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5_vid}</fullmd5><fullsize>{over}</fullsize></dataitem>\
         </datalist></favitem>"
    );
    seed_favorite(&core, 56, 18, &xml);

    cdn.push(
        "cid-exact",
        ScriptedReply::LargeSynthetic {
            len: exact,
            mp4: false,
        },
    );
    cdn.push(
        "cid-over",
        ScriptedReply::LargeSynthetic {
            len: over,
            mp4: false,
        },
    );
    cdn.push(
        "cid-vid-over",
        ScriptedReply::LargeSynthetic {
            len: over,
            mp4: true,
        },
    );

    let j_exact = core
        .start_favorite_media_transfer(
            "one",
            56,
            "d_exact",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    let j_over = core
        .start_favorite_media_transfer(
            "one",
            56,
            "d_over",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    let j_vid = core
        .start_favorite_media_transfer("one", 56, "d_vid", transfer_request(MediaVariant::Original))
        .unwrap();
    for j in [&j_exact, &j_over, &j_vid] {
        assert_eq!(wait_for_job(&core, &j.id).await, "available");
    }
    let seen = cdn.take_seen();
    let find = |id: &str| seen.iter().find(|d| d.file_id == id).unwrap();
    assert_eq!(
        (find("cid-exact").filetype(), find("cid-exact").route_path()),
        (FAVORITE_DOWNLOAD_FILETYPE_DATA, "/downloadstorage")
    );
    assert_eq!(
        (find("cid-over").filetype(), find("cid-over").route_path()),
        (FAVORITE_DOWNLOAD_FILETYPE_V4, "/downloadstoragev4")
    );
    assert_eq!(
        (
            find("cid-vid-over").filetype(),
            find("cid-vid-over").route_path()
        ),
        (FAVORITE_DOWNLOAD_FILETYPE_VIDEO, "/downloadstorage")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sight_lists_and_downloads_with_filetype_6_and_10001_thumbnail() {
    let (_tmp, core, cdn) = fixture();
    let mp4 = synthetic_mp4(4096);
    let mp4_md5 = hex_string(&wechat_protocol::crypto::md5(&mp4));
    let thumb = synthetic_jpeg();
    let thumb_md5 = hex_string(&wechat_protocol::crypto::md5(&thumb));
    let xml = format!(
        "<favitem type=\"16\"><version>1</version><datalist>\
         <dataitem datatype=\"15\" dataid=\"d_sight\"><datafmt>mp4</datafmt>\
           <cdn_dataurl>cid-sight</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{mp4_md5}</fullmd5><fullsize>{}</fullsize>\
           <cdn_thumburl>cid-sight-th</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullmd5>{thumb_md5}</thumbfullmd5><thumbfullsize>{}</thumbfullsize>\
         </dataitem></datalist></favitem>",
        mp4.len(),
        thumb.len(),
    );
    seed_favorite(&core, 57, 16, &xml);

    // Lists both `thumbnail` and `original` as `video`.
    let listed = core.favorite_item_assets("one", 57, "d_sight").unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(
        (listed[0].kind, listed[0].variant, listed[0].state.as_str()),
        (MediaKind::Video, MediaVariant::Thumbnail, "pending")
    );
    assert_eq!(
        (
            listed[1].kind,
            listed[1].variant,
            listed[1].state.as_str(),
            listed[1].filename.as_deref()
        ),
        (
            MediaKind::Video,
            MediaVariant::Original,
            "pending",
            Some("d_sight.mp4")
        )
    );

    cdn.push("cid-sight-th", ScriptedReply::Bytes(thumb.clone()));
    cdn.push("cid-sight", ScriptedReply::Bytes(mp4.clone()));
    let j_th = core
        .start_favorite_media_transfer(
            "one",
            57,
            "d_sight",
            transfer_request(MediaVariant::Thumbnail),
        )
        .unwrap();
    let j_orig = core
        .start_favorite_media_transfer(
            "one",
            57,
            "d_sight",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_th.id).await, "available");
    assert_eq!(wait_for_job(&core, &j_orig.id).await, "available");

    let seen = cdn.take_seen();
    let find = |id: &str| seen.iter().find(|d| d.file_id == id).unwrap();
    assert_eq!(
        (find("cid-sight").filetype(), find("cid-sight").route_path()),
        (FAVORITE_DOWNLOAD_FILETYPE_SIGHT, "/downloadstorage")
    );
    assert_eq!(
        (
            find("cid-sight-th").filetype(),
            find("cid-sight-th").route_path()
        ),
        (FAVORITE_DOWNLOAD_FILETYPE_DATA, "/downloadstorage")
    );
    let th_content = core
        .media_content("one", j_th.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (th_content.content_type.as_str(), th_content.bytes),
        ("image/jpeg", thumb)
    );
    let orig_content = core
        .media_content("one", j_orig.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        (orig_content.content_type.as_str(), orig_content.bytes),
        ("video/mp4", mp4)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_or_zero_datatype_with_cdn_fields_lists_unsupported_instead_of_empty() {
    let (_tmp, core, cdn) = fixture();
    let xml = format!(
        "<favitem type=\"4\"><version>1</version><datalist>\
         <dataitem datatype=\"0\" dataid=\"d_zero\"><datafmt>mp4</datafmt>\
           <cdn_dataurl>cid-zero</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>1048576</fullsize>\
           <cdn_thumburl>cid-zero-th</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullsize>4096</thumbfullsize></dataitem>\
         <dataitem dataid=\"d_missing\"><datafmt>mp4</datafmt>\
           <cdn_dataurl>cid-missing</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>512000</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"d_text\"><datadesc>plain text</datadesc></dataitem>\
         </datalist></favitem>"
    );
    seed_favorite(&core, 58, 4, &xml);

    // 1. `datatype="0"` video favorite lists both copies as `unsupported` (`unsupported_media`).
    let zero = core.favorite_item_assets("one", 58, "d_zero").unwrap();
    assert_eq!(zero.len(), 2);
    assert_eq!(
        (
            zero[0].variant,
            zero[0].state.as_str(),
            zero[0].reason.as_deref(),
            zero[0].retryable,
            zero[0].advertised_byte_length,
        ),
        (
            MediaVariant::Thumbnail,
            "unsupported",
            Some("unsupported_media"),
            false,
            Some(4096),
        )
    );
    assert_eq!(
        (
            zero[1].variant,
            zero[1].state.as_str(),
            zero[1].reason.as_deref(),
            zero[1].retryable,
            zero[1].advertised_byte_length,
            zero[1].filename.as_deref(),
        ),
        (
            MediaVariant::Original,
            "unsupported",
            Some("unsupported_media"),
            false,
            Some(1_048_576),
            Some("d_zero.mp4"),
        )
    );
    let err = core
        .start_favorite_media_transfer(
            "one",
            58,
            "d_zero",
            transfer_request(MediaVariant::Original),
        )
        .unwrap_err();
    assert!(codes::UNSUPPORTED_MEDIA.is(&err), "{err:#}");

    // 2. Omitted `datatype` attribute is found and listed as `unsupported` (`unsupported_media`).
    let missing = core.favorite_item_assets("one", 58, "d_missing").unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].state, "unsupported");
    assert_eq!(missing[0].reason.as_deref(), Some("unsupported_media"));
    assert!(!missing[0].retryable);
    let err = core
        .start_favorite_media_transfer("one", 58, "d_missing", transfer_request(MediaVariant::Best))
        .unwrap_err();
    assert!(codes::UNSUPPORTED_MEDIA.is(&err), "{err:#}");
    assert_eq!(cdn.call_count(), 0);

    // 3. Non-attachment entry without CDN fields still lists empty.
    assert!(core
        .favorite_item_assets("one", 58, "d_text")
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfer_job_chain_joins_active_advances_after_cancel_and_walks_long_chains() {
    let (_tmp, core, cdn) = fixture();
    let payload = b"chained favorite transfer bytes!".to_vec();
    let md5 = hex_string(&wechat_protocol::crypto::md5(&payload));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_chain\"><datatitle>chain.bin</datatitle>\
           <cdn_dataurl>cid-chain</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_long\"><datatitle>long.bin</datatitle>\
           <cdn_dataurl>cid-long</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        payload.len(),
        payload.len(),
    );
    seed_favorite(&core, 60, 18, &xml);

    // 1. Failed -> running: repeat POST joins job2 instead of returning stale job1.
    cdn.push("cid-chain", ScriptedReply::NetworkError);
    let j1 = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_chain",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j1.id).await, "failed");

    cdn.push("cid-chain", ScriptedReply::Bytes(payload.clone()));
    let started = cdn.hold();
    let j2 = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_chain",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j2.id, j1.id);
    assert_eq!(started.recv().unwrap(), "cid-chain");
    let joined = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_chain",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(
        joined.id, j2.id,
        "repeat while job2 runs must join job2, not stale job1"
    );

    // 2. Failed -> cancelled: cancelling job2 allows a repeat POST to start job3 and succeed.
    core.cancel_media_job("one", &j2.id).unwrap();
    cdn.release();
    assert_eq!(wait_for_job(&core, &j2.id).await, "cancelled");
    cdn.push("cid-chain", ScriptedReply::Bytes(payload.clone()));
    let j3 = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_chain",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_ne!(j3.id, j1.id);
    assert_ne!(j3.id, j2.id);
    assert_eq!(wait_for_job(&core, &j3.id).await, "available");

    // 3. Long chain across multiple failures + cancel + running join + available repeat.
    let mut seen_ids = std::collections::BTreeSet::new();
    for reply in [
        ScriptedReply::NetworkError,
        ScriptedReply::ProcessingError,
        ScriptedReply::HttpStatus(403),
    ] {
        cdn.push("cid-long", reply);
        let job = core
            .start_favorite_media_transfer(
                "one",
                60,
                "d_long",
                transfer_request(MediaVariant::Original),
            )
            .unwrap();
        assert!(seen_ids.insert(job.id.clone()));
        assert_eq!(wait_for_job(&core, &job.id).await, "failed");
    }
    cdn.push("cid-long", ScriptedReply::Bytes(payload.clone()));
    let started = cdn.hold();
    let j_cancel = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_long",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert!(seen_ids.insert(j_cancel.id.clone()));
    assert_eq!(started.recv().unwrap(), "cid-long");
    core.cancel_media_job("one", &j_cancel.id).unwrap();
    cdn.release();
    assert_eq!(wait_for_job(&core, &j_cancel.id).await, "cancelled");

    cdn.push("cid-long", ScriptedReply::Bytes(payload.clone()));
    let started = cdn.hold();
    let j_final = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_long",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert!(seen_ids.insert(j_final.id.clone()));
    assert_eq!(started.recv().unwrap(), "cid-long");
    let j_join = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_long",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(j_join.id, j_final.id);
    cdn.release();
    assert_eq!(wait_for_job(&core, &j_final.id).await, "available");
    let before = cdn.call_count();
    let j_done = core
        .start_favorite_media_transfer(
            "one",
            60,
            "d_long",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(
        (j_done.id, j_done.state.as_str()),
        (j_final.id, "available")
    );
    assert_eq!(cdn.call_count(), before);
}
