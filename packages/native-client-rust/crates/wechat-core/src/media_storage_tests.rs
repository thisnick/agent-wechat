//! Where attachment bytes live, how earlier databases are read and moved, and
//! what is cleaned up. All values are synthetic.
use super::*;

fn media_files(dir: &tempfile::TempDir) -> Vec<String> {
    let path = dir.path().join("data/accounts/one/agent/media");
    let mut names: Vec<String> = std::fs::read_dir(path)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}
fn control(dir: &tempfile::TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.path().join("data/accounts/one/agent/control.sqlite")).unwrap()
}
/// An account with a managed official profile that accepts writes.
pub(super) fn profile_core() -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let mut state = tests::accepted_media_state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
    state.cookie = vec![1; 15];
    state.auto_auth_key = wechat_protocol::protobuf::message(&[
        wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(b"synthetic-a")),
        wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    core.test_managed_profile("one", &state).unwrap();
    (dir, core)
}
/// An attachment the official profile has no place for.
fn sidecar_asset(core: &Core, id: &str, bytes: &[u8]) -> MediaAsset {
    let asset: MediaAsset = serde_json::from_value(json!({
        "id":id, "accountId":"one", "kind":"sticker", "variant":"original",
        "state":"pending", "retryable":true, "officialWriteback":"unsupported"
    }))
    .unwrap();
    core.store
        .put_media_asset(
            "one",
            &MediaAssetRecord {
                id: id.into(),
                message_id: None,
                variant: "original".into(),
                kind: "sticker".into(),
                metadata: serde_json::to_value(&asset).unwrap(),
                plan: vec![],
                payload: None,
            },
        )
        .unwrap();
    core.cache_asset(
        "one",
        id,
        bytes,
        "image/png",
        Some(MediaVariant::Original),
        None,
    )
    .unwrap()
}
/// A voice note that exists in the official profile, with its two attachments.
pub(super) fn profile_voice(core: &Core) -> (Vec<u8>, Vec<MediaAsset>) {
    let pcm: Vec<i16> = (0..16_000)
        .map(|n| ((n % 80) * 200 - 8000) as i16)
        .collect();
    let encoded = wechat_protocol::silk::encode(&pcm).unwrap();
    let content = wechat_protocol::media_send::local_voice_xml(encoded.len(), 1000).unwrap();
    let receipt = "storage-test";
    let source = core
        .project_accepted_media(
            "one",
            "filehelper",
            34,
            &content,
            "",
            1_700_000_000,
            "9000000000000000001",
            receipt,
        )
        .unwrap();
    let options = core.write_options("one", receipt).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::cache_voice_projection(
        &location,
        &keys,
        &source,
        "filehelper",
        &encoded,
        &options,
    )
    .unwrap();
    let message = crate::message_id(&source).unwrap();
    let assets = core.media_assets("one", &message).unwrap();
    (encoded, assets)
}

/// Cache both attachments of the voice note and record the profile write, as
/// the send and download paths do, without releasing this store's copy.
fn cache_complete(
    core: &Core,
    encoded: &[u8],
    assets: &[MediaAsset],
) -> Vec<(MediaAsset, Vec<u8>)> {
    assets
        .iter()
        .map(|asset| {
            let (bytes, mime) = if asset.variant == MediaVariant::Encoded {
                (encoded.to_vec(), "audio/silk")
            } else {
                (
                    wechat_protocol::silk::wav(&wechat_protocol::silk::decode(encoded).unwrap())
                        .unwrap(),
                    "audio/wav",
                )
            };
            let mut cached = core
                .cache_asset("one", &asset.id, &bytes, mime, Some(asset.variant), None)
                .unwrap();
            cached.official_writeback = "complete".into();
            core.store
                .save_media_asset(
                    "one",
                    &asset.id,
                    &serde_json::to_value(&cached).unwrap(),
                    None,
                )
                .unwrap();
            (cached, bytes)
        })
        .collect()
}
/// Rewrite the account database as the version before payload files wrote it:
/// every payload inside its row, no payload files and the earlier schema.
fn downgrade_to_embedded_payloads(dir: &tempfile::TempDir) {
    let db = control(dir);
    let media = dir.path().join("data/accounts/one/agent/media");
    for (table, cleared) in [("media_assets", false), ("media_sources", true)] {
        let rows: Vec<(String, String)> = db
            .prepare(&format!(
                "SELECT id,payload_file FROM {table} WHERE payload_file IS NOT NULL"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for (id, file) in rows {
            let sealed = std::fs::read(media.join(&file)).unwrap();
            db.execute(
                &format!("UPDATE {table} SET payload=?2,payload_file=NULL WHERE id=?1"),
                rusqlite::params![id, sealed],
            )
            .unwrap();
            std::fs::remove_file(media.join(file)).unwrap();
        }
        let _ = cleared;
    }
    db.execute_batch(
        "UPDATE media_assets SET profile_key=NULL;ALTER TABLE media_assets DROP COLUMN payload_file;ALTER TABLE media_assets DROP COLUMN profile_key;ALTER TABLE media_sources DROP COLUMN payload_file;DROP TABLE contact_mutations;DROP TABLE retired_keys;DROP TABLE message_forwards;DROP TABLE moment_comments;DROP TABLE moment_posts;PRAGMA user_version=12;",
    )
    .unwrap();
}
fn reopen(dir: &tempfile::TempDir) -> Arc<Core> {
    Core::new(
        Arc::new(wechat_store::Store::open_existing(&dir.path().join("data")).unwrap()),
        None,
    )
    .unwrap()
}
fn error_code<T>(result: Result<T>) -> String {
    result.err().unwrap().to_string()
}

#[test]
fn attachment_written_to_the_profile_is_served_from_it_without_a_second_copy() {
    let (dir, core) = profile_core();
    let (encoded, assets) = profile_voice(&core);
    assert_eq!(assets.len(), 2);
    let cached = cache_complete(&core, &encoded, &assets);
    // Until the profile is confirmed to return the bytes, a copy is kept here.
    assert_eq!(media_files(&dir).len(), 2);
    for (asset, bytes) in &cached {
        assert!(core.release_to_profile("one", asset, bytes).unwrap());
        assert_eq!(
            core.store
                .media_asset_profile_key("one", &asset.id)
                .unwrap()
                .as_deref(),
            Some("message")
        );
        assert!(core
            .store
            .media_asset_with_payload("one", &asset.id)
            .unwrap()
            .payload
            .is_none());
        let content = core.media_content("one", &asset.id).unwrap();
        assert_eq!(&content.bytes, bytes);
        assert_eq!(content.sha256, digest(bytes));
    }
    assert!(media_files(&dir).is_empty());
    let ids: Vec<String> = cached.iter().map(|(asset, _)| asset.id.clone()).collect();
    drop(core);
    let core = reopen(&dir);
    for ((_, bytes), id) in cached.iter().zip(&ids) {
        assert_eq!(&core.media_content("one", id).unwrap().bytes, bytes);
    }
    // Bytes that no longer match what was verified are refused, not replaced.
    let mut changed = core.media_asset("one", &ids[0]).unwrap();
    changed.sha256 = Some("0".repeat(64));
    core.store
        .save_media_asset(
            "one",
            &ids[0],
            &serde_json::to_value(&changed).unwrap(),
            None,
        )
        .unwrap();
    assert_eq!(
        error_code(core.media_content("one", &ids[0])),
        "media_integrity_failed"
    );
}

#[test]
fn a_copy_is_kept_when_the_profile_cannot_return_the_bytes() {
    let (dir, core) = profile_core();
    let (encoded, assets) = profile_voice(&core);
    let cached = cache_complete(&core, &encoded, &assets);
    let (asset, bytes) = &cached[0];
    // Not written to the profile yet, different bytes, or a different copy.
    let mut pending = asset.clone();
    pending.official_writeback = "blocked".into();
    assert!(!core.release_to_profile("one", &pending, bytes).unwrap());
    assert!(!core
        .release_to_profile("one", asset, b"other bytes")
        .unwrap());
    let mut other = asset.clone();
    other.actual_variant = None;
    assert!(!core.release_to_profile("one", &other, bytes).unwrap());
    // The profile holds different bytes than this attachment recorded.
    let sticker = sidecar_asset(&core, "sticker", b"synthetic sticker");
    let mut claimed = sticker.clone();
    claimed.kind = MediaKind::Voice;
    claimed.variant = asset.variant;
    claimed.actual_variant = Some(asset.variant);
    claimed.message_id = asset.message_id.clone();
    claimed.official_writeback = "complete".into();
    assert!(!core
        .release_to_profile("one", &claimed, b"synthetic sticker")
        .unwrap());
    assert_eq!(media_files(&dir).len(), 3);
    assert_eq!(
        core.media_content("one", "sticker").unwrap().bytes,
        b"synthetic sticker"
    );
    // A recorded profile location whose bytes are gone is an error.
    core.store
        .save_media_asset_in_profile(
            "one",
            "sticker",
            &serde_json::to_value(&sticker).unwrap(),
            "message",
        )
        .unwrap();
    assert_eq!(
        error_code(core.media_content("one", "sticker")),
        "media_not_cached"
    );
}

#[test]
fn media_without_a_profile_location_keeps_one_encrypted_file_and_a_deleted_file_is_an_error() {
    let (dir, core) = tests::test_core();
    let raw = b"synthetic sticker bytes that must not appear on disk";
    sidecar_asset(&core, "sticker", raw);
    let first = media_files(&dir);
    assert_eq!(first.len(), 1);
    let media = dir.path().join("data/accounts/one/agent/media");
    let stored = std::fs::read(media.join(&first[0])).unwrap();
    assert!(!stored.windows(raw.len()).any(|window| window == raw));
    assert_eq!(core.media_content("one", "sticker").unwrap().bytes, raw);
    // Nothing is written into the database row.
    let embedded: i64 = control(&dir)
        .query_row(
            "SELECT count(*) FROM media_assets WHERE payload IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(embedded, 0);
    // Caching again replaces the file instead of adding one.
    core.cache_asset(
        "one",
        "sticker",
        raw,
        "image/png",
        Some(MediaVariant::Original),
        None,
    )
    .unwrap();
    let second = media_files(&dir);
    assert_eq!(second.len(), 1);
    assert_ne!(first, second);
    let source = core
        .upload_source("one", "notes.txt", "text/plain", raw)
        .unwrap();
    assert_eq!(media_files(&dir).len(), 2);
    assert_eq!(core.source_bytes("one", &source.id).unwrap().1, raw);
    // A deleted file is reported; the rows and the other account are untouched.
    for name in media_files(&dir) {
        std::fs::remove_file(media.join(name)).unwrap();
    }
    assert_eq!(
        error_code(core.media_content("one", "sticker")),
        "media_not_cached"
    );
    assert_eq!(
        error_code(core.source_bytes("one", &source.id)),
        "media_not_cached"
    );
    assert_eq!(
        core.media_asset("one", "sticker").unwrap().state,
        "available"
    );
    assert!(core.store.media_source_metadata("one", &source.id).is_ok());
    assert_eq!(core.maintain_media_storage("one").unwrap()["sweptFiles"], 0);
}

#[test]
fn earlier_database_payloads_load_unchanged_then_move_to_files_or_the_profile() {
    let (dir, core) = profile_core();
    let (encoded, assets) = profile_voice(&core);
    let cached = cache_complete(&core, &encoded, &assets);
    let sticker = b"synthetic sticker";
    sidecar_asset(&core, "sticker", sticker);
    let upload = b"synthetic upload";
    let source = core
        .upload_source("one", "notes.txt", "text/plain", upload)
        .unwrap();
    // Earlier versions stored each image preview as an upload.
    let preview = format!("{WXGF_PREVIEW_PREFIX}{}", "a".repeat(64));
    core.store
        .create_media_source(
            "one",
            &preview,
            "p.jpg",
            "image/jpeg",
            7,
            &"b".repeat(64),
            b"preview",
        )
        .unwrap();
    drop(core);
    downgrade_to_embedded_payloads(&dir);
    assert!(media_files(&dir).is_empty());

    // The earlier database opens, migrates and serves every payload as it is.
    let core = reopen(&dir);
    let version: i64 = control(&dir)
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, wechat_store::ACCOUNT_SCHEMA_VERSION);
    let check = |core: &Core| {
        for (asset, bytes) in &cached {
            assert_eq!(&core.media_content("one", &asset.id).unwrap().bytes, bytes);
        }
        assert_eq!(core.media_content("one", "sticker").unwrap().bytes, sticker);
        assert_eq!(core.source_bytes("one", &source.id).unwrap().1, upload);
    };
    check(&core);
    assert!(media_files(&dir).is_empty());
    assert_eq!(
        core.store
            .embedded_media_payloads("one", 100)
            .unwrap()
            .len(),
        5
    );

    let report = core.maintain_media_storage("one").unwrap();
    assert_eq!(report["releasedToProfile"], 2);
    assert_eq!(report["movedPayloads"], 2);
    assert_eq!(report["removedPreviews"], 1);
    assert_eq!(report["removedUploads"], 0);
    assert_eq!(report["sweptFiles"], 0);
    check(&core);
    // The sticker and the upload each have a file; the voice note has none.
    assert_eq!(media_files(&dir).len(), 2);
    assert!(core
        .store
        .embedded_media_payloads("one", 100)
        .unwrap()
        .is_empty());
    let db = control(&dir);
    let embedded: i64 = db
        .query_row(
            "SELECT (SELECT count(*) FROM media_assets WHERE payload IS NOT NULL)+(SELECT count(*) FROM media_sources WHERE length(payload)>0)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(embedded, 0);
    assert!(core.store.media_source_metadata("one", &preview).is_err());
    drop(db);

    // A second pass and a restart change nothing.
    let again = core.maintain_media_storage("one").unwrap();
    for key in [
        "releasedToProfile",
        "movedPayloads",
        "removedPreviews",
        "sweptFiles",
    ] {
        assert_eq!(again[key], 0, "{key}");
    }
    drop(core);
    let core = reopen(&dir);
    check(&core);
}

#[test]
fn finished_send_uploads_are_deleted_after_a_day_and_needed_or_unused_ones_stay() {
    let (dir, core) = tests::test_core();
    let upload = |name: &str| {
        core.upload_source("one", name, "text/plain", name.as_bytes())
            .unwrap()
            .id
    };
    let job = |id: &str,
               source: &str,
               thumbnail: Option<&str>,
               state: &str,
               result: serde_json::Value,
               aged: bool| {
        let mut plan = tests::file_plan();
        plan.request.source_id = source.into();
        plan.request.thumbnail_source_id = thumbnail.map(str::to_owned);
        tests::plan_job(&core, id, &plan);
        let mut row = core.store.media_job("one", id).unwrap();
        row.state = state.into();
        row.retryable = false;
        row.data = json!({"sourceId":source,"result":result});
        core.store.save_media_job("one", &row).unwrap();
        if aged {
            control(&dir)
                .execute(
                    "UPDATE media_jobs SET updated_at='2020-01-01T00:00:00+00:00' WHERE id=?1",
                    [id],
                )
                .unwrap();
        }
    };
    let complete = json!({"profileProjection":"complete","officialMediaWriteback":"complete"});
    let (sent, thumbnail, failed) = (upload("sent"), upload("thumbnail"), upload("failed"));
    job(
        "sent",
        &sent,
        Some(&thumbnail),
        "accepted",
        complete.clone(),
        true,
    );
    job("failed", &failed, None, "failed", json!({}), true);
    // Finished moments ago: a client may still reuse the source ID.
    let recent = upload("recent");
    job("recent", &recent, None, "accepted", complete.clone(), false);
    // Accepted, but the profile write has not completed.
    let unwritten = upload("unwritten");
    job(
        "unwritten",
        &unwritten,
        None,
        "accepted",
        json!({"profileProjection":"complete","officialMediaWriteback":"blocked"}),
        true,
    );
    // One finished job and one that still needs review share an upload.
    let shared = upload("shared");
    job("shared-done", &shared, None, "accepted", complete, true);
    job(
        "shared-review",
        &shared,
        None,
        "needs_review",
        json!({}),
        true,
    );
    let unused = upload("unused");

    let report = core.maintain_media_storage("one").unwrap();
    assert_eq!(report["removedUploads"], 3);
    for id in [&sent, &thumbnail, &failed] {
        assert!(core.store.media_source_metadata("one", id).is_err());
    }
    for id in [&recent, &unwritten, &shared, &unused] {
        assert_eq!(core.source_bytes("one", id).unwrap().0.id, *id);
    }
    assert_eq!(media_files(&dir).len(), 4);
    assert_eq!(
        core.maintain_media_storage("one").unwrap()["removedUploads"],
        0
    );
}

#[test]
fn files_that_nothing_refers_to_are_removed_and_others_are_left_alone() {
    let (dir, core) = tests::test_core();
    sidecar_asset(&core, "sticker", b"synthetic sticker");
    let media = dir.path().join("data/accounts/one/agent/media");
    // Left by a crash between writing a file and committing its row.
    std::fs::write(media.join(format!("{}.bin", "c".repeat(32))), b"orphan").unwrap();
    std::fs::write(media.join(".tmp-unfinished"), b"partial").unwrap();
    std::fs::write(media.join("README.txt"), b"not ours").unwrap();
    assert_eq!(core.maintain_media_storage("one").unwrap()["sweptFiles"], 2);
    let left = media_files(&dir);
    assert_eq!(left.len(), 2);
    assert!(left.contains(&"README.txt".to_string()));
    assert_eq!(
        core.media_content("one", "sticker").unwrap().bytes,
        b"synthetic sticker"
    );
}

#[test]
fn a_sent_file_is_read_back_from_the_profile_and_its_upload_is_then_released() {
    let (dir, core) = profile_core();
    let bytes = b"synthetic report contents".repeat(64);
    let source = core
        .upload_source("one", "report.txt", "text/plain", &bytes)
        .unwrap();
    let mut plan = tests::file_plan();
    plan.request.source_id = source.id.clone();
    initialize_file_upload_ids(&mut plan, bytes.len()).unwrap();
    plan.material = Some(UploadMaterial {
        key: vec![4; 16],
        file_key: "5".repeat(32),
        task_id: 17,
    });
    plan.reservation = Some(tests::reservation());
    let md5 = hex_string(&wechat_protocol::crypto::md5(&bytes));
    plan.uploaded_file = Some(UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: "synthetic-owned-object".into(),
            aes_key: vec![4; 16],
            quality: file_upload_quality(bytes.len()),
            expected_bytes: Some(bytes.len() as u64),
            expected_md5: Some(md5.clone()),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: bytes.len() as u32,
        md5: md5.clone(),
        sha256: source.sha256.clone(),
        file_name: source.name.clone(),
        width: None,
        height: None,
    });
    tests::plan_job(&core, "send", &plan);
    let mut row = core.store.media_job("one", "send").unwrap();
    row.state = "accepted".into();
    row.data = json!({"sourceId":source.id,"threadId":"filehelper","serverMessageId":"9000000000000000002"});
    core.store.save_media_job("one", &row).unwrap();

    core.project_media_send_receipts("one", "send").unwrap();
    let result = core.store.media_job("one", "send").unwrap().data["result"].clone();
    assert_eq!(result["profileProjection"], "complete");
    assert_eq!(result["officialMediaWriteback"], "complete");
    let message = result["messageIds"][0].as_str().unwrap();
    let assets = core.media_assets("one", message).unwrap();
    assert!(!assets.is_empty());
    for asset in &assets {
        assert_eq!(asset.state, "available");
        assert_eq!(asset.official_writeback, "complete");
        // Files are located in the profile by the MD5 of their contents.
        assert_eq!(
            core.store
                .media_asset_profile_key("one", &asset.id)
                .unwrap()
                .as_deref(),
            Some(md5.as_str())
        );
        assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, bytes);
    }
    // Only the upload still has a file here; the sent copy lives in the profile.
    assert_eq!(media_files(&dir).len(), 1);
    assert_eq!(
        core.maintain_media_storage("one").unwrap()["removedUploads"],
        0
    );
    control(&dir)
        .execute(
            "UPDATE media_jobs SET updated_at='2020-01-01T00:00:00+00:00'",
            [],
        )
        .unwrap();
    assert_eq!(
        core.maintain_media_storage("one").unwrap()["removedUploads"],
        1
    );
    assert!(media_files(&dir).is_empty());
    for asset in &assets {
        assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, bytes);
    }
    // Repair of an already complete job no longer needs the upload.
    assert_eq!(
        core.repair_media_writeback("one", 10).unwrap()["scanned"],
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_converts_an_earlier_database_in_the_background_without_blocking_use() {
    let (dir, core) = tests::test_core();
    let mut expected = vec![];
    for n in 0..20 {
        let id = format!("sticker-{n:02}");
        let bytes = format!("synthetic sticker {n}").into_bytes();
        sidecar_asset(&core, &id, &bytes);
        expected.push((id, bytes));
    }
    drop(core);
    downgrade_to_embedded_payloads(&dir);
    let core = reopen(&dir);
    core.spawn_media_storage_maintenance().unwrap();
    // Reads work while the conversion runs, whichever form a row is in.
    for (id, bytes) in &expected {
        assert_eq!(&core.media_content("one", id).unwrap().bytes, bytes);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !core
        .store
        .embedded_media_payloads("one", 100)
        .unwrap()
        .is_empty()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "conversion did not finish"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(media_files(&dir).len(), expected.len());
    for (id, bytes) in &expected {
        assert_eq!(&core.media_content("one", id).unwrap().bytes, bytes);
    }
    // It runs once per process.
    core.spawn_media_storage_maintenance().unwrap();
}

#[tokio::test]
async fn indexed_voice_metadata_is_readable_from_a_read_only_snapshot() {
    let (_directory, core) = profile_core();
    let (encoded, assets) = profile_voice(&core);
    cache_complete(&core, &encoded, &assets);
    let message = assets[0].message_id.clone().unwrap();
    let query = message.clone();
    let indexed = core
        .read("one", move |view| view.indexed_message_media("one", &query))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(indexed.len(), assets.len());
    let rows = core
        .media_assets_concurrent("one", vec![message])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1.as_ref().unwrap().len(), assets.len());
}

/// A chat image download keeps a WXGF original whose preview can't be made, as sticker paths
/// already did.
#[test]
fn wxgf_original_without_a_readable_first_frame_is_kept_without_a_preview() {
    let (_dir, core) = tests::test_core();
    // Header of the version-2 fixture with no fixed delay, then a bare length prefix
    // where the frame header belongs: the layout of an old synthetic sticker the lab
    // daemon stored. Inspection accepts its header; the still reader cannot walk it.
    let fixture = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
    let mut raw = fixture[..19].to_vec();
    raw[16..19].copy_from_slice(&[0, 0, 0]);
    let hevc = &fixture[28..];
    raw.extend_from_slice(&(hevc.len() as u32).to_be_bytes());
    raw.extend_from_slice(hevc);
    let (mime, _) = validate_asset_bytes(MediaKind::Image, MediaVariant::Original, &raw).unwrap();
    assert_eq!(mime, "image/x-wxgf");
    let asset: MediaAsset = serde_json::from_value(json!({
        "id":"asset_old_wxgf", "accountId":"one", "kind":"image", "variant":"original",
        "state":"pending", "retryable":true, "officialWriteback":"unsupported", "expiresAt":1
    }))
    .unwrap();
    core.store
        .put_media_asset(
            "one",
            &MediaAssetRecord {
                id: asset.id.clone(),
                message_id: None,
                variant: "original".into(),
                kind: "image".into(),
                metadata: serde_json::to_value(&asset).unwrap(),
                plan: vec![],
                payload: None,
            },
        )
        .unwrap();
    let available = core
        .cache_asset(
            "one",
            &asset.id,
            &raw,
            &mime,
            Some(MediaVariant::Original),
            Some(1),
        )
        .unwrap();
    assert_eq!(available.state, "available");
    assert!(available.preview.is_none());
    assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, raw);
}

#[test]
fn unsupported_readback_send_keeps_upload_in_use_for_reuse() {
    let (dir, core) = tests::test_core();
    let source = core
        .upload_source("one", "photo.jpg", "image/jpeg", b"synthetic image")
        .unwrap();
    let mut plan = tests::file_plan();
    plan.request.source_id = source.id.clone();
    tests::plan_job(&core, "send-unsupported", &plan);
    let mut row = core.store.media_job("one", "send-unsupported").unwrap();
    row.state = "unsupported".into();
    row.phase = "readback".into();
    row.error_code = Some("unsupported_media".into());
    row.retryable = false;
    row.data = json!({"sourceId": source.id});
    core.store.save_media_job("one", &row).unwrap();
    control(&dir)
        .execute(
            "UPDATE media_jobs SET updated_at='2020-01-01T00:00:00+00:00' WHERE id='send-unsupported'",
            [],
        )
        .unwrap();

    let err = core.release_upload("one", &source.id).unwrap_err();
    assert!(codes::UPLOAD_IN_USE.is(&err), "{err:#}");
    assert_eq!(
        core.maintain_media_storage("one").unwrap()["removedUploads"],
        0
    );
    assert_eq!(
        core.source_bytes("one", &source.id).unwrap().0.id,
        source.id
    );
}

#[test]
fn accepted_grouped_image_send_projects_media_group_into_profile() {
    let (_dir, core) = profile_core();
    let png_bytes = send::tests::png(16);
    let uploaded_media = |quality: MediaQuality, bytes: &[u8], tag: &str| UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: format!("synthetic-group-{tag}"),
            aes_key: vec![4; 16],
            quality,
            expected_bytes: Some(bytes.len() as u64),
            expected_md5: Some(hex_string(&wechat_protocol::crypto::md5(bytes))),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: bytes.len() as u32,
        md5: hex_string(&wechat_protocol::crypto::md5(bytes)),
        sha256: digest(bytes),
        file_name: "set.png".into(),
        width: Some(16),
        height: Some(16),
    };
    let project_image =
        |job_id: &str, server_id: &str, group: Option<wechat_protocol::media_send::MediaGroup>| {
            let source = core
                .upload_source("one", "set.png", "image/png", &png_bytes)
                .unwrap();
            let (orig, std_img, thumb) = image_variants(
                &png_bytes,
                None,
                None,
                ImageVariantSizing::default(),
                ImageSendQuality::default(),
            )
            .unwrap()
            .parts();
            let mut plan = tests::file_plan();
            plan.request.kind = MediaKind::Image;
            plan.request.source_id = source.id.clone();
            plan.uploaded_file = None;
            plan.uploaded_image = Some(ImageUploadReceipt {
                uploaded: UploadedImage {
                    original: Some(uploaded_media(MediaQuality::Original, &orig, job_id)),
                    standard: uploaded_media(MediaQuality::Standard, &std_img, job_id),
                    thumbnail: uploaded_media(MediaQuality::Thumbnail, &thumb, job_id),
                },
                unadvertised_original: None,
            });
            plan.media_group = group;
            tests::plan_job(&core, job_id, &plan);
            let mut row = core.store.media_job("one", job_id).unwrap();
            row.state = "accepted".into();
            row.data = json!({
                "sourceId": source.id,
                "threadId": "filehelper",
                "serverMessageId": server_id,
            });
            core.store.save_media_job("one", &row).unwrap();
            core.project_media_send_receipts("one", job_id).unwrap();
        };

    let group_uuid = uuid::Uuid::parse_str("0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f").unwrap();
    let group = wechat_protocol::media_send::MediaGroup::new(group_uuid, 3)
        .unwrap()
        .with_media_expire_at(1_701_209_600);
    project_image("send-grouped", "9000000000000000010", Some(group));
    project_image("send-plain", "9000000000000000011", None);

    let messages = core.messages("one", "filehelper", None, None).unwrap();
    let items = messages["items"].as_array().unwrap();
    let grouped = items
        .iter()
        .find(|m| m["serverId"] == "9000000000000000010")
        .expect("grouped outgoing message");
    assert_eq!(
        grouped["mediaGroup"],
        json!({
            "id": group_uuid.to_string(),
            "count": 3,
            "type": 1,
        })
    );
    let plain = items
        .iter()
        .find(|m| m["serverId"] == "9000000000000000011")
        .expect("plain outgoing message");
    assert!(plain.get("mediaGroup").is_none());
}

fn synthetic_jpeg_bytes(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            ((x * 19 + y * 37) as u8).wrapping_add(seed),
            ((x * 23 + y * 11) as u8).wrapping_add(seed.wrapping_mul(3)),
            ((x * 13 + y * 29) as u8).wrapping_add(seed.wrapping_mul(5)),
        ])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    let mut bytes = out.into_inner();
    while bytes.len() < 1200 {
        bytes.push(0);
    }
    bytes
}

fn count_original_dat_files(root: &std::path::Path) -> usize {
    let mut total = 0;
    let mut stack = vec![root.join("msg/attach")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("_h.dat"))
            {
                total += 1;
            }
        }
    }
    total
}

#[test]
fn duplicate_profile_original_image_remains_readable_after_standard_writeback_and_restart() {
    let (dir, core) = profile_core();
    let orig = synthetic_jpeg_bytes(64, 48, 7);
    let std_img = synthetic_jpeg_bytes(32, 24, 17);
    let thumb = synthetic_jpeg_bytes(16, 12, 27);
    let orig_md5 = hex_string(&wechat_protocol::crypto::md5(&orig));
    let image_xml = |tag: &str| {
        format!(
            "<msg><img aeskey=\"{}\" cdnbigimgurl=\"big-{tag}\" cdnmidimgurl=\"mid-{tag}\" cdnthumburl=\"thumb-{tag}\" cdnthumbaeskey=\"{}\" md5=\"{orig_md5}\" hdlength=\"{}\" length=\"{}\" cdnthumblength=\"{}\"/></msg>",
            "11".repeat(16),
            "22".repeat(16),
            orig.len(),
            std_img.len(),
            thumb.len(),
        )
    };
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let project_msg = |tag: &str, ts: u64, sid: &str| {
        core.project_accepted_media(
            "one",
            "filehelper",
            3,
            &image_xml(tag),
            "",
            ts,
            sid,
            &format!("dup-orig-{tag}"),
        )
        .unwrap()
    };
    let cache_variant = |src: &wechat_profile::SourceMessageId,
                         tag: &str,
                         quality: wechat_profile::ImageQuality,
                         bytes: &[u8]| {
        let opts = core
            .write_options("one", &format!("dup-orig-{tag}"))
            .unwrap();
        wechat_profile::cache_image_projection(
            &location,
            &keys,
            src,
            "filehelper",
            quality,
            bytes,
            &opts,
        )
        .unwrap()
    };

    // 1. Message 1 writes its Original into the official profile.
    let msg1_src = project_msg("m1", 1_700_000_100, "9000000000000000101");
    let orig_written = cache_variant(
        &msg1_src,
        "m1",
        wechat_profile::ImageQuality::Original,
        &orig,
    );
    assert_eq!(count_original_dat_files(location.root()), 1);

    // 2. Message 2 arrives with the same original MD5 and is adopted before its Standard lands.
    let msg2_src = project_msg("m2", 1_700_000_200, "9000000000000000102");
    let msg2_id = crate::message_id(&msg2_src).unwrap();
    let msg2_orig = core
        .media_assets("one", &msg2_id)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Original)
        .unwrap();
    assert_eq!(msg2_orig.state, "available");
    assert_eq!(msg2_orig.actual_variant, Some(MediaVariant::Original));
    assert_eq!(msg2_orig.official_writeback, "complete");
    assert_eq!(msg2_orig.byte_length, Some(orig.len() as u64));
    assert_eq!(msg2_orig.sha256.as_deref(), Some(digest(&orig).as_str()));
    assert_eq!(msg2_orig.job_id, None);
    assert_eq!(
        core.store
            .media_asset_profile_key("one", &msg2_orig.id)
            .unwrap()
            .as_deref(),
        Some("message")
    );
    assert!(media_files(&dir).is_empty());

    // 3. Auto-download caches Message 2's Standard and Thumbnail, creating MessageResourceInfo
    //    for Message 2 without detail 65537.
    cache_variant(
        &msg2_src,
        "m2",
        wechat_profile::ImageQuality::Standard,
        &std_img,
    );
    cache_variant(
        &msg2_src,
        "m2",
        wechat_profile::ImageQuality::Thumbnail,
        &thumb,
    );

    // 4. Content read, content stream, and direct image read must all serve the owned original
    //    without copying or re-downloading.
    let content = core.media_content("one", &msg2_orig.id).unwrap();
    assert_eq!(content.bytes, orig);
    assert_eq!(content.sha256, digest(&orig));
    let mut streamed = Vec::new();
    core.media_content_stream("one", &msg2_orig.id, |_, _| None)
        .unwrap()
        .body
        .read_to_end(&mut streamed)
        .unwrap();
    assert_eq!(streamed, orig);
    assert_eq!(
        core.image("one", &msg2_id, wechat_profile::ImageQuality::Original)
            .unwrap()
            .media
            .bytes,
        orig
    );
    assert_eq!(
        core.image("one", &msg2_id, wechat_profile::ImageQuality::Standard)
            .unwrap()
            .media
            .bytes,
        std_img
    );
    assert!(media_files(&dir).is_empty());
    assert_eq!(count_original_dat_files(location.root()), 1);

    // 5. Reverse order: Message 3 caches Standard first, then listing adopts Original directly.
    let msg3_src = project_msg("m3", 1_700_000_300, "9000000000000000103");
    cache_variant(
        &msg3_src,
        "m3",
        wechat_profile::ImageQuality::Standard,
        &std_img,
    );
    let msg3_id = crate::message_id(&msg3_src).unwrap();
    let msg3_orig = core
        .media_assets("one", &msg3_id)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Original)
        .unwrap();
    assert_eq!(msg3_orig.state, "available");
    assert_eq!(
        core.media_content("one", &msg3_orig.id).unwrap().bytes,
        orig
    );
    assert_eq!(count_original_dat_files(location.root()), 1);

    // 6. Restart recovers persisted affected rows automatically without migration or user action.
    let orig_asset_id = msg2_orig.id.clone();
    drop(core);
    let core = reopen(&dir);
    assert_eq!(
        core.media_content("one", &orig_asset_id).unwrap().bytes,
        orig
    );

    // 7. Genuinely missing backing file still returns media_not_cached (404 is not weakened).
    std::fs::remove_file(location.root().join(&orig_written.relative_path)).unwrap();
    assert_eq!(
        error_code(core.media_content("one", &orig_asset_id)),
        "media_not_cached"
    );
}
