//! Sealed plans rewritten without bytes the account keeps elsewhere. All
//! values are synthetic. The upstream counts voice transfers and refuses every
//! native request, so a rewrite or reuse that tried to transfer would fail.
use super::sticker_pack_download::{Acquisition, PackContents};
use super::*;
use std::sync::atomic::AtomicUsize;
use wechat_error::codes;
use wechat_protocol::sticker_packs as wire;

#[derive(Default)]
struct CountingUpstream {
    voice_transfers: AtomicUsize,
}
impl crate::upstream::Upstream for CountingUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn download_voice(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: u64,
        _: u32,
        _: u32,
    ) -> Result<wechat_protocol::wire::VoiceChunk> {
        self.voice_transfers.fetch_add(1, Ordering::SeqCst);
        bail!(codes::TRANSPORT_UNAVAILABLE)
    }
}
/// A managed official profile whose only upstream counts transfers.
fn counting_core() -> (tempfile::TempDir, Arc<Core>, Arc<CountingUpstream>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let upstream = Arc::new(CountingUpstream::default());
    let core = Core::with_upstream(store, None, upstream.clone()).unwrap();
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
    (dir, core, upstream)
}
fn control(dir: &tempfile::TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.path().join("data/accounts/one/agent/control.sqlite")).unwrap()
}
fn voice_plan(core: &Core, id: &str) -> (usize, Option<Vec<u8>>) {
    let row = core.store.media_asset("one", id).unwrap();
    let DownloadPlan::Voice { inline, .. } = core.asset_plan("one", &row).unwrap().plan else {
        panic!("not a voice plan");
    };
    (row.plan.len(), inline)
}
/// Seal a voice plan as earlier versions wrote it, with encoded audio inside.
fn with_audio(core: &Core, id: &str, audio: Vec<u8>) {
    let row = core.store.media_asset("one", id).unwrap();
    let mut authorized = core.asset_plan("one", &row).unwrap();
    let DownloadPlan::Voice { inline, .. } = &mut authorized.plan else {
        panic!("not a voice plan");
    };
    *inline = Some(audio);
    let sealed = core
        .vault
        .seal(
            "one",
            &format!("plan:{id}"),
            &serde_json::to_vec(&authorized).unwrap(),
        )
        .unwrap();
    assert!(core
        .store
        .replace_media_asset_plan("one", id, &row.plan, &sealed)
        .unwrap());
}

#[test]
fn voice_plans_drop_audio_the_profile_holds_and_downloads_read_the_profile() {
    let (_dir, core, upstream) = counting_core();
    let (encoded, assets) = storage_tests::profile_voice(&core);
    for asset in &assets {
        with_audio(&core, &asset.id, encoded.clone());
        assert!(voice_plan(&core, &asset.id).0 > 3 * encoded.len());
    }
    // One step of one plan, as if the process stopped after it: every plan is
    // either whole or rewritten, and each still opens.
    let first = core.compact_voice_plans("one", "", 1).unwrap();
    assert_eq!(first.rewritten, 1);
    let inline = assets
        .iter()
        .map(|asset| voice_plan(&core, &asset.id).1)
        .collect::<Vec<_>>();
    assert_eq!(inline.iter().filter(|audio| audio.is_none()).count(), 1);
    assert!(inline.contains(&Some(encoded.clone())));
    // The next pass finishes, and another finds nothing to do.
    assert_eq!(core.run_plan_compaction("one").unwrap().voice, 1);
    assert_eq!(core.run_plan_compaction("one").unwrap().voice, 0);
    for asset in &assets {
        let (length, inline) = voice_plan(&core, &asset.id);
        assert!(inline.is_none());
        assert!(length < 1024);
    }
    // A download reads the profile's copy; nothing is transferred.
    for (index, asset) in assets.iter().enumerate() {
        let job = format!("download-{index}");
        core.store
            .create_media_job(
                "one",
                &job,
                &format!("download:{job}"),
                &digest(job.as_bytes()),
                "download",
                &json!({"assetId":asset.id}),
                b"",
            )
            .unwrap();
        core.perform_download("one", &job).unwrap();
        let done = core.media_asset("one", &asset.id).unwrap();
        assert_eq!(done.state, "available");
        assert_eq!(done.official_writeback, "complete");
        let content = core.media_content("one", &asset.id).unwrap().bytes;
        if asset.variant == MediaVariant::Encoded {
            assert_eq!(content, encoded);
        } else {
            assert_eq!(
                content,
                wechat_protocol::silk::wav(&wechat_protocol::silk::decode(&encoded).unwrap())
                    .unwrap()
            );
        }
    }
    assert_eq!(upstream.voice_transfers.load(Ordering::SeqCst), 0);
}

#[test]
fn voice_plans_keep_audio_the_profile_does_not_return() {
    let (_dir, core, _) = counting_core();
    let (encoded, assets) = storage_tests::profile_voice(&core);
    // Same length, different bytes: the profile does not hold this audio.
    let mut other = encoded.clone();
    let last = other.len() - 1;
    other[last] ^= 0xff;
    with_audio(&core, &assets[0].id, other.clone());
    // A length a download would ignore is never read, so it is dropped.
    with_audio(&core, &assets[1].id, encoded[..encoded.len() - 1].to_vec());
    assert_eq!(core.run_plan_compaction("one").unwrap().voice, 1);
    assert_eq!(voice_plan(&core, &assets[0].id).1, Some(other));
    assert_eq!(voice_plan(&core, &assets[1].id).1, None);
}

#[test]
fn media_cache_repair_after_a_voice_rewrite_uses_only_owned_bytes() {
    let (_dir, core, upstream) = counting_core();
    let (encoded, assets) = storage_tests::profile_voice(&core);
    for asset in &assets {
        with_audio(&core, &asset.id, encoded.clone());
        let mut pending = core.media_asset("one", &asset.id).unwrap();
        pending.official_writeback = "pending".into();
        core.store
            .save_media_asset(
                "one",
                &asset.id,
                &serde_json::to_value(&pending).unwrap(),
                None,
            )
            .unwrap();
        let (bytes, mime) = if asset.variant == MediaVariant::Encoded {
            (encoded.clone(), "audio/silk")
        } else {
            (
                wechat_protocol::silk::wav(&wechat_protocol::silk::decode(&encoded).unwrap())
                    .unwrap(),
                "audio/wav",
            )
        };
        let cached = core
            .cache_asset("one", &asset.id, &bytes, mime, Some(asset.variant), None)
            .unwrap();
        assert_eq!(cached.official_writeback, "pending");
    }
    assert_eq!(core.run_plan_compaction("one").unwrap().voice, 2);
    let repaired = core.repair_media_writeback("one", 10).unwrap();
    assert_eq!(repaired["repaired"], 2, "{repaired}");
    for asset in &assets {
        assert_eq!(
            core.media_asset("one", &asset.id)
                .unwrap()
                .official_writeback,
            "complete"
        );
    }
    assert_eq!(upstream.voice_transfers.load(Ordering::SeqCst), 0);
}

const PACK: &str = "pack.fixture";
const ITEMS: [&str; 2] = [
    "2c5f182a5005cfdeec4bd4071fad0e39",
    "3cba29f7d86c1245ca196c29923a28eb",
];
fn archive() -> &'static [u8] {
    include_bytes!("../../wechat-media/tests/fixtures/sticker-pack.zip")
}
/// A finished acquisition's plan as earlier versions sealed it: the raw reply
/// and the decoded detail and captions, byte fields as JSON number arrays.
fn legacy_acquisition() -> Vec<u8> {
    let raw = |n: usize| vec![7_u8; n];
    let plan = Acquisition {
        pack: PACK.into(),
        item: None,
        fence: MediaAuthorizationFence {
            authorization: [3; 32],
            logout_epoch: None,
        },
        submitted: true,
        reply: None,
        detail: Some(wire::StickerPackDetail {
            summary: wire::StickerPackSummary {
                id: PACK.into(),
                name: "Fixture".into(),
                description: String::new(),
                icon_url: "https://example.invalid/icon".into(),
                cover_url: "https://example.invalid/cover".into(),
                pack_type: 4,
                flags: 0,
                expiry: 0,
                raw: raw(2_000),
            },
            items: ITEMS
                .iter()
                .map(|id| wire::StickerPackItem {
                    id: (*id).into(),
                    original_url: "https://example.invalid/original".into(),
                    thumbnail_url: "https://example.invalid/thumbnail".into(),
                    raw: raw(4_000),
                })
                .collect(),
            raw: raw(12_000),
        }),
        captions: Some(wire::StickerPackCaptions {
            items: vec![wire::StickerPackCaption {
                id: ITEMS[0].into(),
                captions: vec![("en".into(), "wave".into())],
            }],
            raw: raw(1_000),
        }),
        contents: None,
        locator: Some(MediaDescriptor {
            file_id: "synthetic-file".into(),
            aes_key: vec![5; 16],
            quality: wechat_protocol::media::MediaQuality::File,
            expected_bytes: Some(archive().len() as u64),
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        }),
    };
    let mut value = serde_json::to_value(&plan).unwrap();
    value["reply"] = json!(raw(3_000));
    serde_json::to_vec(&value).unwrap()
}
/// A finished acquisition of a pack that was not added, with its archive.
fn finished_acquisition(core: &Core, dir: &tempfile::TempDir, id: &str, days_ago: i64) {
    let payload = core
        .vault
        .seal("one", &format!("media-job:{id}"), &legacy_acquisition())
        .unwrap();
    let (mut row, _) = core
        .store
        .create_media_job(
            "one",
            id,
            &format!("pack-download:{id}"),
            &digest(id.as_bytes()),
            "sticker_acquire",
            &json!({"packId":PACK,"preparationId":id,"serverAcceptance":"accepted","profileWriteback":"not_applicable"}),
            &payload,
        )
        .unwrap();
    core.store_pack_bytes(
        "one",
        id,
        &format!("{id}_archive"),
        "pack.zip",
        archive(),
        "application/zip",
        0,
    )
    .unwrap();
    row.state = "available".into();
    row.phase = "completed".into();
    row.retryable = false;
    core.store.save_media_job("one", &row).unwrap();
    let when = (chrono::Utc::now() - chrono::Duration::days(days_ago)).to_rfc3339();
    control(dir)
        .execute(
            "UPDATE media_jobs SET updated_at=?2 WHERE id=?1",
            rusqlite::params![id, when],
        )
        .unwrap();
}
fn acquisition(core: &Core, id: &str) -> (usize, Acquisition) {
    let row = core.store.media_job("one", id).unwrap();
    let plain = core
        .vault
        .open_record("one", &format!("media-job:{id}"), &row.payload)
        .unwrap();
    (row.payload.len(), serde_json::from_slice(&plain).unwrap())
}

#[test]
fn reduced_acquisitions_still_let_a_re_added_pack_reuse_its_archive() {
    let (dir, core, upstream) = counting_core();
    finished_acquisition(&core, &dir, "job_old", 2);
    finished_acquisition(&core, &dir, "job_recent", 0);
    let (before, legacy) = acquisition(&core, "job_old");
    assert!(legacy.detail.is_some() && legacy.reply.is_some());
    let updated = core.store.media_job("one", "job_old").unwrap().updated_at;

    assert_eq!(
        core.run_plan_compaction("one")
            .unwrap()
            .sticker_acquisitions,
        1
    );
    assert_eq!(
        core.run_plan_compaction("one")
            .unwrap()
            .sticker_acquisitions,
        0
    );
    let (after, reduced) = acquisition(&core, "job_old");
    assert!(after * 10 < before, "{after} of {before} bytes");
    assert!(reduced.reply.is_none() && reduced.detail.is_none() && reduced.captions.is_none());
    let PackContents { items, captions } = reduced.contents.clone().unwrap();
    assert_eq!(items, ITEMS);
    assert_eq!(captions.len(), 1);
    assert_eq!(
        captions[0].captions,
        vec![("en".to_string(), "wave".to_string())]
    );
    assert!(reduced.locator.is_some());
    // The job itself is unchanged, including the time that orders reuse.
    let row = core.store.media_job("one", "job_old").unwrap();
    assert_eq!((row.state.as_str(), row.updated_at), ("available", updated));
    // A finished acquisition less than a day old keeps its whole plan.
    assert!(acquisition(&core, "job_recent").1.detail.is_some());

    // Adding the pack later reuses the newest owned archive. Make the reduced
    // plan the only candidate, then add the pack.
    control(&dir)
        .execute(
            "UPDATE media_jobs SET state='failed' WHERE id='job_recent'",
            [],
        )
        .unwrap();
    core.ensure_sticker_database("one", "test").unwrap();
    core.project_sticker_packs(
        "one",
        vec![wechat_profile::StickerPackRecord {
            id: PACK.into(),
            name: "Fixture".into(),
            sort_order: 1,
            ..Default::default()
        }],
    )
    .unwrap();
    core.promote_owned_sticker_pack("one", PACK).unwrap();
    let row = core.store.media_job("one", "job_old").unwrap();
    assert_eq!(row.data["profileWriteback"], "complete");
    assert_eq!(row.data["result"]["membership"], "added");
    let decoded =
        wechat_media::decode_sticker_archive(archive(), PACK, &ITEMS.map(String::from)).unwrap();
    assert_eq!(
        core.pack_cache_item("one", PACK, ITEMS[1], "original")
            .unwrap(),
        decoded.items[1].original
    );
    assert_eq!(upstream.voice_transfers.load(Ordering::SeqCst), 0);
}

#[test]
fn new_job_plans_write_byte_fields_as_text_and_read_earlier_arrays() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Plan {
        #[serde(default, with = "super::plan_compaction::plan_bytes::option")]
        one: Option<Vec<u8>>,
        #[serde(with = "super::plan_compaction::plan_bytes::list")]
        many: Vec<Vec<u8>>,
    }
    let plan = Plan {
        one: Some(vec![0, 1, 2, 255]),
        many: vec![vec![9; 300], vec![]],
    };
    let written = serde_json::to_value(&plan).unwrap();
    assert_eq!(written["one"], "AAEC/w==");
    assert!(written["many"][0].is_string());
    assert_eq!(serde_json::from_value::<Plan>(written).unwrap(), plan);
    let earlier = json!({"one":[0,1,2,255],"many":[vec![9;300],[]]});
    assert_eq!(serde_json::from_value::<Plan>(earlier).unwrap(), plan);
    assert_eq!(
        serde_json::from_value::<Plan>(json!({"one":null,"many":[]})).unwrap(),
        Plan {
            one: None,
            many: vec![]
        }
    );
    // Encoded size against the earlier number arrays.
    let bytes = (0..=255u8).cycle().take(30_000).collect::<Vec<_>>();
    let text = serde_json::to_vec(&Plan {
        one: Some(bytes.clone()),
        many: vec![],
    })
    .unwrap();
    let array = serde_json::to_vec(&json!({"one":bytes,"many":[]})).unwrap();
    assert!(
        text.len() * 2 < array.len(),
        "{} vs {}",
        text.len(),
        array.len()
    );
}

#[test]
fn a_removed_never_downloaded_row_comes_back_when_the_message_is_listed() {
    let (dir, core, upstream) = counting_core();
    // A shared link's never-downloaded thumbnail and a profile-backed voice
    // note; both recreate cleanly from the profile when their message is listed.
    let link = core
        .project_accepted_media(
            "one",
            "filehelper",
            49,
            std::str::from_utf8(include_bytes!("../tests/fixtures/shared-link.xml")).unwrap(),
            "Synthetic preview",
            1_700_000_100,
            "9000000000000000002",
            "link-test",
        )
        .unwrap();
    let message = crate::message_id(&link).unwrap();
    let thumbnails = core.media_assets("one", &message).unwrap();
    assert!(!thumbnails.is_empty());
    assert!(thumbnails.iter().all(|asset| asset.state == "pending"));
    let (encoded, voice) = storage_tests::profile_voice(&core);
    let voice_message = voice[0].message_id.clone().unwrap();
    // Voice note already in media_0.db restores directly as profile-backed
    // `available` without writing sidecar copies under `agent/media/`.
    assert!(voice.iter().all(|asset| asset.state == "available"));
    for asset in &voice {
        assert_eq!(
            core.store
                .media_asset_profile_key("one", &asset.id)
                .unwrap()
                .as_deref(),
            Some("message")
        );
    }
    let old = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();
    control(&dir)
        .execute(
            "UPDATE media_assets SET updated_at=?1",
            rusqlite::params![old],
        )
        .unwrap();
    let retention = core.maintain_media_storage("one").unwrap()["retention"].clone();
    assert_eq!(
        retention["idleAssets"],
        thumbnails.len() + voice.len(),
        "{retention}"
    );
    // Recreatable message assets are pruned without growing retired_keys.
    for asset in thumbnails.iter().chain(voice.iter()) {
        let err = core.media_asset("one", &asset.id).unwrap_err();
        assert!(
            !wechat_error::codes::OPERATION_EXPIRED.is(&err),
            "pruned recreatable asset should not retire its key: {err}"
        );
        assert_eq!(
            err.downcast_ref::<rusqlite::Error>(),
            Some(&rusqlite::Error::QueryReturnedNoRows)
        );
    }
    let again = core.media_assets("one", &message).unwrap();
    assert_eq!(
        again.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
        thumbnails.iter().map(|a| a.id.clone()).collect::<Vec<_>>()
    );
    for asset in &again {
        assert_eq!(core.media_asset("one", &asset.id).unwrap().state, "pending");
    }
    let voice_again = core.media_assets("one", &voice_message).unwrap();
    assert_eq!(
        voice_again.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
        voice.iter().map(|a| a.id.clone()).collect::<Vec<_>>()
    );
    for (asset, original) in voice_again.iter().zip(voice.iter()) {
        assert_eq!(
            core.media_asset("one", &asset.id).unwrap().state,
            "available"
        );
        assert_eq!(asset.state, original.state);
        assert_eq!(
            core.store
                .media_asset_profile_key("one", &asset.id)
                .unwrap()
                .as_deref(),
            Some("message")
        );
        let content = core.media_content("one", &asset.id).unwrap();
        if asset.variant == MediaVariant::Encoded {
            assert_eq!(content.bytes, encoded);
        } else {
            assert!(!content.bytes.is_empty());
        }
    }
    // Restoring profile-backed voice notes writes zero files into agent/media/.
    let media_dir = dir.path().join("data/accounts/one/agent/media");
    let sidecar_files: Vec<_> = std::fs::read_dir(&media_dir)
        .ok()
        .into_iter()
        .flat_map(|entries| entries.flatten())
        .collect();
    assert!(
        sidecar_files.is_empty(),
        "profile-backed voice restoration should not copy bytes into agent/media/: {sidecar_files:?}"
    );
    // A listing restarts the idle clock: rows listed after aging stay.
    control(&dir)
        .execute(
            "UPDATE media_assets SET updated_at=?1",
            rusqlite::params![old],
        )
        .unwrap();
    core.media_assets("one", &message).unwrap();
    core.media_assets("one", &voice_message).unwrap();
    let retention = core.maintain_media_storage("one").unwrap()["retention"].clone();
    assert_eq!(retention["idleAssets"], 0, "{retention}");
    for asset in again.iter().chain(voice_again.iter()) {
        assert!(core.media_asset("one", &asset.id).is_ok());
    }
    assert_eq!(upstream.voice_transfers.load(Ordering::SeqCst), 0);
}

#[test]
fn short_inline_voice_and_md5less_hardlink_assets_stay_while_verified_recreatable_plans_prune() {
    let (dir, core, _upstream) = counting_core();
    let old = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();

    // 1. Short inline voice clip (<1024 bytes sealed) that is NOT in media_0.db:
    //    must NEVER be pruned even when aged past 7 days.
    let short_inline = b"#!AMR\n\x3c\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
    let voice_xml = wechat_protocol::media_send::local_voice_xml(short_inline.len(), 1000).unwrap();
    let voice_src = core
        .project_accepted_media(
            "one",
            "filehelper",
            34,
            &voice_xml,
            "",
            1_700_000_200,
            "9000000000000000003",
            "short-voice-test",
        )
        .unwrap();
    let voice_msg = crate::message_id(&voice_src).unwrap();
    let voice_assets = core.media_assets("one", &voice_msg).unwrap();
    assert_eq!(voice_assets.len(), 2);
    // Attach short inline audio to the first variant (sealed < 1024 bytes),
    // leave the second variant with inline: None.
    with_audio(&core, &voice_assets[0].id, short_inline.clone());
    assert!(
        voice_plan(&core, &voice_assets[0].id).0 < 1024,
        "test fixture should exercise the <1024 byte sealed plan case"
    );
    assert!(voice_plan(&core, &voice_assets[1].id).1.is_none());

    // 2. Profile-backed file assets: one whose sealed plan has matching expected_md5
    //    (recreatable -> prunes), and one whose sealed plan has expected_md5: None
    //    (like a sent/WeCom video thumbnail -> MUST be kept).
    let msg_identity = core
        .asset_plan(
            "one",
            &core.store.media_asset("one", &voice_assets[0].id).unwrap(),
        )
        .unwrap()
        .identity;
    let md5_hex = "0123456789abcdef0123456789abcdef";
    let make_file_asset = |id: &str, expected_md5: Option<&str>| {
        let plan = DownloadPlan::Cdn {
            descriptor: wechat_protocol::media::MediaDescriptor {
                file_id: "3050020100044930470201000204".into(),
                aes_key: vec![1; 16],
                quality: wechat_protocol::media::MediaQuality::File,
                expected_bytes: Some(128),
                strict_size: false,
                expected_md5: expected_md5.map(str::to_owned),
                expires_at: None,
            },
        };
        let sealed = core
            .vault
            .seal(
                "one",
                &format!("plan:{id}"),
                &serde_json::to_vec(&identity::AuthorizedPlan {
                    identity: msg_identity.clone(),
                    favorite: None,
                    plan,
                })
                .unwrap(),
            )
            .unwrap();
        let asset = MediaAsset {
            id: id.into(),
            account_id: "one".into(),
            message_id: Some(voice_msg.clone()),
            favorite_id: None,
            item_id: None,
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            actual_variant: Some(MediaVariant::Original),
            state: "available".into(),
            content_type: Some("application/octet-stream".into()),
            byte_length: Some(128),
            advertised_byte_length: Some(128),
            auto_download_allowed: Some(false),
            sha256: Some("a".repeat(64)),
            filename: Some("doc.bin".into()),
            expires_at: None,
            reason: None,
            retryable: false,
            job_id: None,
            content_url: Some(format!("/v1/accounts/one/media/{id}/content")),
            animation_frames: None,
            preview: None,
            official_writeback: "complete".into(),
        };
        let meta = serde_json::to_value(&asset).unwrap();
        core.store
            .put_media_asset(
                "one",
                &MediaAssetRecord {
                    id: id.into(),
                    message_id: Some(voice_msg.clone()),
                    variant: "original".into(),
                    kind: "file".into(),
                    metadata: meta.clone(),
                    plan: sealed,
                    payload: None,
                },
            )
            .unwrap();
        core.store
            .save_media_asset_in_profile("one", id, &meta, md5_hex)
            .unwrap();
    };
    make_file_asset("asset_file_with_md5", Some(md5_hex));
    make_file_asset("asset_file_without_md5", None);

    control(&dir)
        .execute(
            "UPDATE media_assets SET updated_at=?1",
            rusqlite::params![old],
        )
        .unwrap();
    let report = core.maintain_media_storage("one").unwrap();
    assert_eq!(report["retention"]["idleAssets"], 2, "{report}");

    // Short inline voice note & MD5-less hardlink asset are kept intact.
    assert!(core.media_asset("one", &voice_assets[0].id).is_ok());
    assert_eq!(voice_plan(&core, &voice_assets[0].id).1, Some(short_inline));
    assert!(core.media_asset("one", "asset_file_without_md5").is_ok());

    // Inline-less voice row & MD5-matching file row were pruned cleanly.
    assert!(core.media_asset("one", &voice_assets[1].id).is_err());
    assert!(core.media_asset("one", "asset_file_with_md5").is_err());
}

#[test]
fn truncated_profile_voice_stays_pending_and_fails_download_with_integrity_error() {
    let (_dir, core, upstream) = counting_core();
    let pcm: Vec<i16> = (0..16_000)
        .map(|n| ((n % 80) * 200 - 8000) as i16)
        .collect();
    let encoded = wechat_protocol::silk::encode(&pcm).unwrap();
    let truncated = encoded[..encoded.len() / 2].to_vec();
    assert!(truncated.len() > 16);
    let content = wechat_protocol::media_send::local_voice_xml(encoded.len(), 1000).unwrap();
    let receipt = "truncated-voice-test";
    let source = core
        .project_accepted_media(
            "one",
            "filehelper",
            34,
            &content,
            "",
            1_700_000_010,
            "9000000000000000099",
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
        &truncated,
        &options,
    )
    .unwrap();

    let message = crate::message_id(&source).unwrap();
    let assets = core.media_assets("one", &message).unwrap();
    assert_eq!(assets.len(), 2);
    for asset in &assets {
        assert_eq!(
            asset.state, "pending",
            "truncated profile voice must not restore as available ({:?})",
            asset.variant
        );
    }

    let encoded_asset = assets
        .iter()
        .find(|a| a.variant == MediaVariant::Encoded)
        .unwrap();
    core.store
        .create_media_job(
            "one",
            "dl-truncated-voice",
            &format!("download:{}", encoded_asset.id),
            &digest(b"dl-truncated-voice"),
            "download",
            &json!({"assetId": encoded_asset.id}),
            b"",
        )
        .unwrap();
    let err = core
        .perform_download("one", "dl-truncated-voice")
        .unwrap_err();
    assert!(
        codes::MEDIA_INTEGRITY_FAILED.is_in(&err),
        "expected media_integrity_failed, got: {err:#}"
    );
    assert_eq!(upstream.voice_transfers.load(Ordering::SeqCst), 0);
}

fn seed_recreatable_file_asset(
    core: &Core,
    voice_msg: String,
    msg_identity: Option<identity::MessageIdentity>,
) {
    let md5_hex = "0123456789abcdef0123456789abcdef";
    let plan = DownloadPlan::Cdn {
        descriptor: wechat_protocol::media::MediaDescriptor {
            file_id: "3050020100044930470201000204".into(),
            aes_key: vec![1; 16],
            quality: wechat_protocol::media::MediaQuality::File,
            expected_bytes: Some(128),
            strict_size: false,
            expected_md5: Some(md5_hex.into()),
            expires_at: None,
        },
    };
    let sealed = core
        .vault
        .seal(
            "one",
            "plan:asset_trim_file",
            &serde_json::to_vec(&identity::AuthorizedPlan {
                identity: msg_identity,
                favorite: None,
                plan,
            })
            .unwrap(),
        )
        .unwrap();
    let meta = serde_json::to_value(MediaAsset {
        id: "asset_trim_file".into(),
        account_id: "one".into(),
        message_id: Some(voice_msg.clone()),
        favorite_id: None,
        item_id: None,
        kind: MediaKind::File,
        variant: MediaVariant::Original,
        actual_variant: Some(MediaVariant::Original),
        state: "available".into(),
        content_type: Some("application/octet-stream".into()),
        byte_length: Some(128),
        advertised_byte_length: Some(128),
        auto_download_allowed: Some(false),
        sha256: Some("a".repeat(64)),
        filename: Some("doc.bin".into()),
        expires_at: None,
        reason: None,
        retryable: false,
        job_id: None,
        content_url: Some("/v1/accounts/one/media/asset_trim_file/content".into()),
        animation_frames: None,
        preview: None,
        official_writeback: "complete".into(),
    })
    .unwrap();
    core.store
        .put_media_asset(
            "one",
            &MediaAssetRecord {
                id: "asset_trim_file".into(),
                message_id: Some(voice_msg),
                variant: "original".into(),
                kind: "file".into(),
                metadata: meta.clone(),
                plan: sealed,
                payload: None,
            },
        )
        .unwrap();
    core.store
        .save_media_asset_in_profile("one", "asset_trim_file", &meta, md5_hex)
        .unwrap();
}

fn seed_finished_upload_and_sticker_prep(core: &Core, dir: &tempfile::TempDir, now: i64) {
    // Seed a finished send upload (requires vault in upload_use_with) and an
    // aged sticker preparation asset with a payload file.
    core.store
        .create_media_source(
            "one",
            "src_done",
            "doc.bin",
            "application/octet-stream",
            64,
            &"b".repeat(64),
            &[b'u'; 64],
        )
        .unwrap();
    let (mut send_job, _) = core
        .store
        .create_media_job(
            "one",
            "job_send_done",
            "send:done",
            &"c".repeat(64),
            "send",
            &serde_json::json!({
                "sourceId": "src_done",
                "result": {
                    "profileProjection": "complete",
                    "officialMediaWriteback": "complete"
                }
            }),
            b"",
        )
        .unwrap();
    send_job.state = "accepted".into();
    core.store.save_media_job("one", &send_job).unwrap();

    let prep_meta = serde_json::json!({
        "id": "sticker_prep_old",
        "accountId": "one",
        "kind": "sticker",
        "variant": "original",
        "state": "available",
        "jobId": "prep_job_done",
        "preparationExpiresAt": now - 3600
    });
    core.store
        .put_media_asset(
            "one",
            &MediaAssetRecord {
                id: "sticker_prep_old".into(),
                message_id: None,
                variant: "original".into(),
                kind: "sticker".into(),
                metadata: prep_meta.clone(),
                plan: vec![],
                payload: None,
            },
        )
        .unwrap();
    core.store
        .save_media_asset("one", "sticker_prep_old", &prep_meta, Some(&[b'p'; 64]))
        .unwrap();

    let old = chrono::DateTime::from_timestamp(now - 20 * 86_400, 0)
        .unwrap()
        .to_rfc3339();
    let db = control(dir);
    db.execute(
        "UPDATE media_assets SET updated_at=?1",
        rusqlite::params![old],
    )
    .unwrap();
    db.execute(
        "UPDATE media_jobs SET updated_at=?1 WHERE id='job_send_done'",
        rusqlite::params![old],
    )
    .unwrap();
}

#[test]
fn core_trim_account_store_prunes_sealed_plans_and_vacuums() {
    let (dir, core, _) = counting_core();
    // Voice note NOT in media_0.db: variant 0 carries usable inline audio
    // (must stay), variant 1 has inline: None (must prune).
    let short_inline = b"#!AMR\n\x3c\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
    let voice_xml = wechat_protocol::media_send::local_voice_xml(short_inline.len(), 1000).unwrap();
    let voice_src = core
        .project_accepted_media(
            "one",
            "filehelper",
            34,
            &voice_xml,
            "",
            1_700_000_250,
            "9000000000000000098",
            "trim-voice-test",
        )
        .unwrap();
    let voice_msg = crate::message_id(&voice_src).unwrap();
    let voice_assets = core.media_assets("one", &voice_msg).unwrap();
    assert_eq!(voice_assets.len(), 2);
    with_audio(&core, &voice_assets[0].id, short_inline.clone());

    let msg_identity = core
        .asset_plan(
            "one",
            &core.store.media_asset("one", &voice_assets[0].id).unwrap(),
        )
        .unwrap()
        .identity;
    let now = chrono::Utc::now().timestamp();
    seed_recreatable_file_asset(&core, voice_msg, msg_identity);
    seed_finished_upload_and_sticker_prep(&core, &dir, now);

    let data_dir = dir.path().join("data");
    let agent_dir = data_dir.join("accounts/one/agent");
    let db_path = agent_dir.join("control.sqlite");
    let media_dir = agent_dir.join("media");
    let storage_key = data_dir.join("storage-key");
    std::fs::write(media_dir.join(format!("{}.bin", "0".repeat(32))), b"orphan").unwrap();
    std::fs::write(media_dir.join(".tmp-unfinished"), b"partial").unwrap();

    // Stop the core's store cleanly so preview sees a stopped database.
    core.store.close().unwrap();
    drop(core);

    let db_before = std::fs::read(&db_path).unwrap();
    let media_count_before = std::fs::read_dir(&media_dir).unwrap().count();
    let preview =
        crate::preview_account_trim_offline(&db_path, &media_dir, &storage_key, "one", now, false)
            .unwrap()
            .expect("preview must produce a report");
    assert_eq!(
        db_before,
        std::fs::read(&db_path).unwrap(),
        "preview_account_trim_offline must leave control.sqlite untouched"
    );
    assert_eq!(
        media_count_before,
        std::fs::read_dir(&media_dir).unwrap().count(),
        "preview_account_trim_offline must leave agent/media untouched"
    );
    assert!(!preview.vacuumed);
    assert!(preview.vault_warning.is_none());
    assert!(
        preview
            .tables
            .iter()
            .any(|t| t.name == "media_sources" && t.rows_removed == 1),
        "preview must include released upload rows in media_sources: {:?}",
        preview.tables
    );
    assert_eq!(
        preview.media_files_removed, 4,
        "preview must count upload + sticker prep + orphan + tmp files"
    );

    let store = wechat_store::Store::open_existing(&data_dir).unwrap();
    let report = crate::trim_account_store_offline(&store, "one", None, now).unwrap();
    assert!(report.vacuumed);
    assert!(report.vault_warning.is_none());
    assert_eq!(report.free_bytes_after, 0);
    assert_eq!(report.total_rows_removed, preview.total_rows_removed);
    assert_eq!(report.media_files_removed, preview.media_files_removed);
    assert_eq!(report.tables, preview.tables);
    assert_eq!(report.runtime_families, preview.runtime_families);
    assert!(store.media_asset("one", "asset_trim_file").is_err());
    assert!(store.media_asset("one", &voice_assets[1].id).is_err());
    assert!(store.media_asset("one", &voice_assets[0].id).is_ok());
    assert!(store.media_source("one", "src_done").is_err());
    assert_eq!(
        store
            .media_asset("one", "sticker_prep_old")
            .unwrap()
            .metadata["state"],
        "expired"
    );
    let vault = wechat_store::vault::Vault::open(&storage_key, false).unwrap();
    let kept = store.media_asset("one", &voice_assets[0].id).unwrap();
    let DownloadPlan::Voice { inline, .. } = identity::open_asset_plan(&vault, "one", &kept)
        .unwrap()
        .plan
    else {
        panic!("not a voice plan");
    };
    assert_eq!(inline, Some(short_inline));
    store.close().unwrap();
}
