use super::*;
use crate::engine::tests::login;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::Arc;
use wechat_api::contracts::NativeMediaAssets;
use wechat_core::{
    Favorite, FavoriteChannelsKind, FavoriteList, FavoriteMediaTransferRequest, FavoriteStatus,
    FavoriteType, MediaAsset, MediaJob, MediaKind, MediaVariant, MessageArticle,
};
use wechat_protocol::favorites::{
    favorite_file_key, FavoriteDownloadDescriptor, FavoriteDownloadKind,
};

const SIM_TOKEN: &str = "synthetic-sim-token-01234567890123456789";
const HUB_TOKEN: &str = "synthetic-hub-token-01234567890123456789";

fn rpc<T: serde::de::DeserializeOwned>(
    engine: &Engine,
    session: &Session,
    request: FavoritesRpc,
) -> T {
    serde_json::from_value(
        engine
            .request(Request::Favorites {
                session: session.clone(),
                request,
            })
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn seed_favorites_with_media_is_backwards_compatible_and_account_scoped() {
    let scratch = wechat_platform::private_tempdir("simulator-favorites-media-unit-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let personal = login(&engine, "personal");
    let other = login(&engine, "other");

    // Default seeding stays backwards-compatible (6 items).
    let basic = engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: false,
            include_media: false,
        })
        .unwrap();
    assert_eq!(basic["itemIds"].as_array().unwrap().len(), 6);

    // Media seeding upgrades image/file/note and adds video, rich note, article,
    // Channels video/live, and Mini Program items (12 items total).
    let with_media = engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: false,
            include_media: true,
        })
        .unwrap();
    assert_eq!(with_media["itemIds"].as_array().unwrap().len(), 12);

    let ids: Vec<u32> = with_media["itemIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    let batch: FavoriteBatch = rpc(&engine, &personal, FavoritesRpc::BatchGet { ids });
    assert_eq!(batch.objects.len(), 12);

    // The seeded rich note parses as editable with both WeNote_1 image and WeNote_2 file.
    let rich_obj = batch
        .objects
        .iter()
        .find(|obj| obj.xml.contains("sim_seed_rich_note_1"))
        .expect("seeded rich note object");
    let stored = parse_favorite_note(&rich_obj.xml).unwrap();
    assert!(
        stored.is_editable(),
        "seeded rich note must be editable: {stored:?}"
    );
    assert_eq!(stored.media.len(), 2);
    assert_eq!(stored.media[0].html_id, "WeNote_1");
    assert_eq!(stored.media[1].html_id, "WeNote_2");

    // Download verification: valid descriptor succeeds, wrong key / wrong account / bad MD5 fail.
    let expected_jpeg =
        media::render_jpeg("sunset", media::PHOTO_WIDTH, media::PHOTO_HEIGHT).unwrap();
    let expected_md5: String = wechat_protocol::crypto::md5(&expected_jpeg)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let aes_key = media::derive_aes_key("personal", "image_data_1").to_vec();
    let descriptor = FavoriteDownloadDescriptor {
        file_id: "simfav_data_image_1".into(),
        aes_key,
        file_key: favorite_file_key("simimg1", &expected_md5, false),
        kind: FavoriteDownloadKind::Image,
        thumbnail: false,
        expected_bytes: Some(expected_jpeg.len() as u64),
        expected_md5: Some(expected_md5),
    };
    let encoded: String = rpc(
        &engine,
        &personal,
        FavoritesRpc::Download {
            descriptor: descriptor.clone(),
        },
    );
    assert_eq!(STANDARD.decode(encoded).unwrap(), expected_jpeg);

    // Cross-account download is denied.
    assert!(engine
        .request(Request::Favorites {
            session: other,
            request: FavoritesRpc::Download {
                descriptor: descriptor.clone(),
            },
        })
        .is_err());

    // Wrong AES key is denied.
    let mut wrong_key = descriptor.clone();
    wrong_key.aes_key[0] ^= 0xff;
    assert!(engine
        .request(Request::Favorites {
            session: personal.clone(),
            request: FavoritesRpc::Download {
                descriptor: wrong_key,
            },
        })
        .is_err());

    // Tampered expected MD5 is denied.
    let mut wrong_md5 = descriptor;
    wrong_md5.expected_md5 = Some("0".repeat(32));
    assert!(engine
        .request(Request::Favorites {
            session: personal,
            request: FavoritesRpc::Download {
                descriptor: wrong_md5,
            },
        })
        .is_err());
}

struct FavE2eHub {
    _scratch: wechat_platform::PrivateTempDir,
    engine: Arc<Engine>,
    core: Arc<wechat_core::Core>,
    api: String,
    client: reqwest::Client,
}

async fn setup_fav_hub() -> FavE2eHub {
    let scratch = wechat_platform::private_tempdir("simulator-favorites-media-e2e-").unwrap();
    let root = crate::workspace::prepare(&scratch.path().join("sim")).unwrap();
    let hub_dir = crate::workspace::hub_directory(&root).unwrap();
    let engine = Arc::new(Engine::open(&root.join("remote.sqlite")).unwrap());
    let (sim_router, _stopping) = crate::service::router(engine.clone(), SIM_TOKEN).unwrap();
    let sim_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sim_addr = sim_listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(sim_listener, sim_router).await });

    let store = Arc::new(wechat_store::Store::open(&hub_dir).unwrap());
    let upstream =
        Arc::new(crate::adapter::SimulatorUpstream::new(sim_addr, SIM_TOKEN.into()).unwrap());
    let core = wechat_core::Core::with_upstream(store, None, upstream).unwrap();
    core.configure_profile_format_key(&[9; 16]).unwrap();
    core.start_workers().unwrap();

    let hub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hub_addr = hub_listener.local_addr().unwrap();
    let hub_router = wechat_api::router(core.clone(), HUB_TOKEN);
    tokio::spawn(async move { axum::serve(hub_listener, hub_router).await });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let api = format!("http://{hub_addr}/v1");
    let created = client
        .post(format!("{api}/accounts"))
        .bearer_auth(HUB_TOKEN)
        .json(&json!({"id": "personal"}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), reqwest::StatusCode::CREATED);

    let login_op: Value = client
        .post(format!("{api}/accounts/personal/auth/login"))
        .bearer_auth(HUB_TOKEN)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let op_id = login_op["id"].as_str().unwrap().to_owned();
    let mut approved = false;
    let mut succeeded = false;
    for _ in 0..200 {
        let op: Value = client
            .get(format!(
                "{api}/accounts/personal/account-operations/{op_id}"
            ))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        match op["state"].as_str().unwrap() {
            "awaiting_scan" if !approved => {
                engine
                    .control(Control::Login {
                        account: "personal".into(),
                        status: LoginStatus::Approved,
                    })
                    .unwrap();
                approved = true;
            }
            "succeeded" => {
                succeeded = true;
                break;
            }
            "failed" => panic!("simulator login failed: {op}"),
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(succeeded, "simulator login did not settle");

    FavE2eHub {
        _scratch: scratch,
        engine,
        core,
        api,
        client,
    }
}

async fn list_favorite_assets(hub: &FavE2eHub, favorite_id: u32, data_id: &str) -> Vec<MediaAsset> {
    let resp: NativeMediaAssets = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{favorite_id}/items/{data_id}/media",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    resp.items
}

async fn transfer_and_fetch_content(
    hub: &FavE2eHub,
    favorite_id: u32,
    data_id: &str,
    asset: &MediaAsset,
) -> (MediaAsset, String, Vec<u8>) {
    let req = FavoriteMediaTransferRequest {
        asset_id: Some(asset.id.clone()),
        quality: asset.variant,
    };
    let job: MediaJob = hub
        .client
        .post(format!(
            "{}/accounts/personal/favorites/{favorite_id}/items/{data_id}/media-transfers",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .json(&req)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let mut settled = job;
    for _ in 0..200 {
        if matches!(
            settled.state.as_str(),
            "available" | "failed" | "cancelled" | "expired" | "unsupported"
        ) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        settled = hub
            .client
            .get(format!(
                "{}/accounts/personal/media-jobs/{}",
                hub.api, settled.id
            ))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(
        settled.state, "available",
        "transfer for favorite {favorite_id} item {data_id} ({:?}) did not succeed: {settled:?}",
        asset.variant
    );

    let refreshed = list_favorite_assets(hub, favorite_id, data_id)
        .await
        .into_iter()
        .find(|item| item.id == asset.id)
        .expect("refreshed media asset");
    assert_eq!(refreshed.state, "available");
    assert_eq!(refreshed.official_writeback, "complete");

    let content_resp = hub
        .client
        .get(format!(
            "{}/accounts/personal/media/{}/content",
            hub.api, asset.id
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let content_type = content_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = content_resp.bytes().await.unwrap().to_vec();
    (refreshed, content_type, bytes)
}

async fn wait_for_seeded_favorites(hub: &FavE2eHub, expected: usize) -> FavoriteList {
    for _ in 0..200 {
        let list: FavoriteList = hub
            .client
            .get(format!("{}/accounts/personal/favorites?limit=50", hub.api))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if list.items.len() >= expected
            && list
                .items
                .iter()
                .all(|item| item.status == FavoriteStatus::Complete)
        {
            return list;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("seeded favorites did not finish syncing");
}

#[tokio::test]
async fn favorites_media_e2e_download_and_content_delivery() {
    let hub = setup_fav_hub().await;
    hub.engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: true,
            include_media: true,
        })
        .unwrap();

    let list = wait_for_seeded_favorites(&hub, 12).await;
    let photo_id = list
        .items
        .iter()
        .find(|item| item.favorite_type == FavoriteType::Image)
        .expect("photo favorite")
        .id;
    let video_id = list
        .items
        .iter()
        .find(|item| item.favorite_type == FavoriteType::Video)
        .expect("video favorite")
        .id;
    let file_id = list
        .items
        .iter()
        .find(|item| item.favorite_type == FavoriteType::File)
        .expect("file favorite")
        .id;
    let rich_note_id = list
        .items
        .iter()
        .find(|item| {
            item.favorite_type == FavoriteType::Note
                && item.source.source_id.as_deref() == Some("sim_seed_rich_note_1")
        })
        .expect("rich note favorite")
        .id;

    // 1. Photo favorite: thumbnail + original both auto-download-eligible and return JPEG bytes.
    let photo_assets = list_favorite_assets(&hub, photo_id, "simimg1").await;
    assert_eq!(photo_assets.len(), 2);
    for asset in &photo_assets {
        assert_eq!(asset.kind, MediaKind::Image);
        assert_eq!(asset.auto_download_allowed, Some(true));
        let (_, content_type, bytes) =
            transfer_and_fetch_content(&hub, photo_id, "simimg1", asset).await;
        assert_eq!(content_type, "image/jpeg");
        assert!(bytes.starts_with(&[0xff, 0xd8, 0xff]));
    }

    // 2. Video favorite: cover JPEG auto-downloads, full MP4 stays on-demand and downloads cleanly.
    let video_assets = list_favorite_assets(&hub, video_id, "simvid1").await;
    assert_eq!(video_assets.len(), 2);
    let vid_thumb = video_assets
        .iter()
        .find(|a| a.variant == MediaVariant::Thumbnail)
        .expect("video cover");
    let vid_orig = video_assets
        .iter()
        .find(|a| a.variant == MediaVariant::Original)
        .expect("video original");
    assert_eq!(vid_thumb.auto_download_allowed, Some(true));
    assert_eq!(vid_orig.auto_download_allowed, Some(false));
    let (_, cover_ct, cover_bytes) =
        transfer_and_fetch_content(&hub, video_id, "simvid1", vid_thumb).await;
    assert_eq!(cover_ct, "image/jpeg");
    assert!(cover_bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let (_, video_ct, video_bytes) =
        transfer_and_fetch_content(&hub, video_id, "simvid1", vid_orig).await;
    assert_eq!(video_ct, "video/mp4");
    assert_eq!(video_bytes, media::video_fixture_bytes());

    // 3. File favorite: PDF stays on-demand and downloads verified bytes.
    let file_assets = list_favorite_assets(&hub, file_id, "simfile1").await;
    assert_eq!(file_assets.len(), 1);
    assert_eq!(file_assets[0].kind, MediaKind::File);
    assert_eq!(file_assets[0].auto_download_allowed, Some(false));
    let (_, file_ct, file_bytes) =
        transfer_and_fetch_content(&hub, file_id, "simfile1", &file_assets[0]).await;
    assert_eq!(file_ct, "application/octet-stream");
    assert!(file_bytes.starts_with(b"%PDF-1.4\n"));

    // 4. Rich Note: WeNoteHtmlFile body + inline WeNote_1 PNG photo + inline WeNote_2 PDF file.
    let rich_detail: Favorite = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{rich_note_id}",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(rich_detail
        .data_items
        .iter()
        .any(|d| d.html_id.as_deref() == Some("WeNoteHtmlFile")));
    assert!(rich_detail
        .data_items
        .iter()
        .any(|d| d.data_id.as_deref() == Some("simrichimg1")
            && d.html_id.as_deref() == Some("WeNote_1")));
    assert!(rich_detail
        .data_items
        .iter()
        .any(|d| d.data_id.as_deref() == Some("simrichfile1")
            && d.html_id.as_deref() == Some("WeNote_2")));

    let body_assets = list_favorite_assets(&hub, rich_note_id, "simrichbody").await;
    assert_eq!(body_assets.len(), 1);
    let (_, body_ct, body_bytes) =
        transfer_and_fetch_content(&hub, rich_note_id, "simrichbody", &body_assets[0]).await;
    assert!(
        body_ct.starts_with("text/html"),
        "unexpected content-type: {body_ct}"
    );
    let body_html = String::from_utf8(body_bytes).unwrap();
    assert!(body_html.contains("id=\"WeNote_1\""));
    assert!(body_html.contains("id=\"WeNote_2\""));

    let note_img_assets = list_favorite_assets(&hub, rich_note_id, "simrichimg1").await;
    assert_eq!(note_img_assets.len(), 2);
    for asset in &note_img_assets {
        let (_, ct, bytes) =
            transfer_and_fetch_content(&hub, rich_note_id, "simrichimg1", asset).await;
        assert_eq!(ct, "image/png");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    let note_file_assets = list_favorite_assets(&hub, rich_note_id, "simrichfile1").await;
    assert_eq!(note_file_assets.len(), 1);
    let (_, note_file_ct, note_file_bytes) =
        transfer_and_fetch_content(&hub, rich_note_id, "simrichfile1", &note_file_assets[0]).await;
    assert_eq!(note_file_ct, "application/octet-stream");
    assert!(note_file_bytes.starts_with(b"%PDF-1.4\n"));

    assert_channels_and_article_favorites(&hub, &list).await;
    hub.core.shutdown();
}

async fn assert_channels_and_article_favorites(hub: &FavE2eHub, list: &FavoriteList) {
    let find_id = |source_id: &str| {
        list.items
            .iter()
            .find(|item| item.source.source_id.as_deref() == Some(source_id))
            .unwrap_or_else(|| panic!("missing seeded favorite {source_id}"))
            .id
    };
    let article_id = find_id("sim_seed_article_1");
    let channels_video_id = find_id("sim_seed_channels_video_1");
    let channels_live_id = find_id("sim_seed_channels_live_1");
    let miniprogram_id = find_id("sim_seed_miniprogram_1");

    // 5. Seeded Official Account article favorite loads as Markdown.
    let article: MessageArticle = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{article_id}/article",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(article.title, "Five quiet trails for an autumn weekend");
    assert!(article.markdown.contains("Lighthouse loop"));

    // 6. Seeded playable Channels video favorite exposes metadata, cover JPEG, and Range MP4.
    let channels_fav: Favorite = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{channels_video_id}",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch = channels_fav.channels.expect("channels video metadata");
    assert_eq!(ch.kind, FavoriteChannelsKind::Video);
    assert_eq!(ch.object_id.as_deref(), Some("14200000000000000888"));
    assert_eq!(ch.author.as_deref(), Some("Coastal Trails"));
    assert_eq!(ch.duration_seconds, Some(96));
    assert!(ch.has_cover && ch.playable);

    let cover_resp = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{channels_video_id}/channels/content?variant=thumb",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        cover_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/jpeg")
    );
    assert!(cover_resp
        .bytes()
        .await
        .unwrap()
        .starts_with(&[0xff, 0xd8, 0xff]));

    let range_resp = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{channels_video_id}/channels/content",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .header(reqwest::header::RANGE, "bytes=0-15")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp.bytes().await.unwrap().as_ref(),
        &media::video_fixture_bytes()[0..=15]
    );

    // 7. Ended Channels live favorite reports liveStatus="ended", no cover, not playable.
    let live_fav: Favorite = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{channels_live_id}",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let live = live_fav.channels.expect("channels live metadata");
    assert_eq!(live.kind, FavoriteChannelsKind::Live);
    assert_eq!(
        live.live_status,
        Some(wechat_core::ChannelsLiveStatus::Ended)
    );
    assert!(!live.has_cover && !live.playable);

    // 8. Seeded Mini Program favorite carries its type and title.
    let mp_fav: Favorite = hub
        .client
        .get(format!(
            "{}/accounts/personal/favorites/{miniprogram_id}",
            hub.api
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mp_fav.summary.favorite_type, FavoriteType::MiniProgram);
    assert_eq!(mp_fav.summary.title.as_deref(), Some("Trail Pass"));
}
