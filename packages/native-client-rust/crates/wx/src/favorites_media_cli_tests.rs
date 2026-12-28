use super::*;
use crate::favorites_cli::media::{run_media, FavoriteMediaArgs};
use axum::{
    extract::{Path as AxumPath, Query as AxumQuery, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use wechat_api::contracts::NativeMediaAssets;
use wechat_core::{
    downloads::extract_zip_file_to_new_dir, Favorite, FavoriteChannels, FavoriteChannelsKind,
    FavoriteDataItem, FavoriteDataType, FavoriteMediaTransferRequest, FavoriteSource,
    FavoriteStatus, FavoriteSummary, FavoriteType, MediaAsset, MediaJob, MediaKind, MediaVariant,
    FAVORITE_NOTE_BODY_HTML_ID,
};

#[derive(Clone)]
struct MockAssetSpec {
    asset: MediaAsset,
    content: Vec<u8>,
    transfer_outcome: TransferOutcome,
}

#[derive(Clone)]
enum TransferOutcome {
    CompleteImmediate,
    CompleteOnPoll,
    StayQueued,
    HttpError(StatusCode, &'static str),
}

#[derive(Clone)]
struct MockJobState {
    asset_id: String,
    polls_remaining: usize,
    stay_queued: bool,
}

#[derive(Clone, Default)]
struct MockFavServer {
    favorites: BTreeMap<u32, Favorite>,
    item_assets: BTreeMap<(u32, String), Vec<String>>,
    channels_content: BTreeMap<(u32, String), (StatusCode, String, Vec<u8>)>,
    assets: Arc<Mutex<BTreeMap<String, MockAssetSpec>>>,
    jobs: Arc<Mutex<BTreeMap<String, MockJobState>>>,
    media_list_calls: Arc<AtomicUsize>,
    transfer_calls: Arc<AtomicUsize>,
    channels_calls: Arc<AtomicUsize>,
    seen_transfer_requests: Arc<Mutex<Vec<(u32, String, FavoriteMediaTransferRequest)>>>,
}

impl MockFavServer {
    fn add_favorite(&mut self, fav: Favorite) {
        self.favorites.insert(fav.summary.id, fav);
    }

    fn add_asset(
        &mut self,
        fav_id: u32,
        data_id: &str,
        asset: MediaAsset,
        content: Vec<u8>,
        transfer_outcome: TransferOutcome,
    ) {
        let id = asset.id.clone();
        self.item_assets
            .entry((fav_id, data_id.to_owned()))
            .or_default()
            .push(id.clone());
        self.assets.lock().unwrap().insert(
            id,
            MockAssetSpec {
                asset,
                content,
                transfer_outcome,
            },
        );
    }
}

struct AssetSeed<'a> {
    id: &'a str,
    fav_id: u32,
    data_id: &'a str,
    kind: MediaKind,
    variant: MediaVariant,
    state: &'a str,
    content_type: Option<&'a str>,
    bytes: &'a [u8],
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn make_favorite(
    id: u32,
    favorite_type: FavoriteType,
    title: Option<&str>,
    data_items: Vec<FavoriteDataItem>,
) -> Favorite {
    Favorite {
        summary: FavoriteSummary {
            id,
            favorite_type,
            type_code: favorite_type.code().unwrap_or(0),
            title: title.map(str::to_owned),
            description: None,
            starred: None,
            tags: vec![],
            source: FavoriteSource::default(),
            created_at: Some(1_700_000_000),
            updated_at: 1_700_000_100,
            status: FavoriteStatus::Complete,
        },
        link: None,
        location: None,
        data_items,
        chat_history: None,
        channels: None,
    }
}

fn make_data_item(
    data_id: &str,
    data_type: FavoriteDataType,
    html_id: Option<&str>,
    title: Option<&str>,
    format: Option<&str>,
    size: Option<u64>,
) -> FavoriteDataItem {
    FavoriteDataItem {
        data_id: Some(data_id.into()),
        html_id: html_id.map(str::to_owned),
        data_type,
        type_code: None,
        title: title.map(str::to_owned),
        description: None,
        format: format.map(str::to_owned),
        size,
    }
}

fn make_asset(seed: AssetSeed<'_>) -> MediaAsset {
    let available = seed.state == "available";
    MediaAsset {
        id: seed.id.into(),
        account_id: "one".into(),
        message_id: None,
        favorite_id: Some(seed.fav_id),
        item_id: Some(seed.data_id.into()),
        kind: seed.kind,
        variant: seed.variant,
        actual_variant: available.then_some(seed.variant),
        state: seed.state.into(),
        content_type: available.then(|| {
            seed.content_type
                .unwrap_or("application/octet-stream")
                .into()
        }),
        byte_length: available.then_some(seed.bytes.len() as u64),
        advertised_byte_length: Some(seed.bytes.len() as u64),
        auto_download_allowed: Some(true),
        sha256: available.then(|| sha256_hex(seed.bytes)),
        filename: None,
        expires_at: None,
        reason: None,
        retryable: seed.state == "failed",
        job_id: None,
        content_url: available.then(|| format!("/v1/accounts/one/media/{}/content", seed.id)),
        animation_frames: None,
        official_writeback: if available {
            "complete".into()
        } else {
            "pending".into()
        },
        preview: None,
    }
}

fn make_job(id: &str, asset_id: &str, state: &str, reason: Option<&str>) -> MediaJob {
    MediaJob {
        id: id.into(),
        account_id: "one".into(),
        kind: "download".into(),
        state: state.into(),
        phase: if state == "available" {
            "completed".into()
        } else {
            "downloading".into()
        },
        attempts: 1,
        cancel_requested: false,
        retryable: false,
        reason: reason.map(str::to_owned),
        asset_id: Some(asset_id.into()),
        source_id: None,
        thread_id: None,
        server_message_id: None,
        completed_bytes: 0,
        total_bytes: None,
        result: Value::Null,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn mark_spec_available(spec: &mut MockAssetSpec) {
    spec.asset.state = "available".into();
    spec.asset.actual_variant = Some(spec.asset.variant);
    spec.asset.byte_length = Some(spec.content.len() as u64);
    spec.asset.sha256 = Some(sha256_hex(&spec.content));
    if spec.asset.content_type.is_none() {
        spec.asset.content_type = Some(match spec.asset.kind {
            MediaKind::Image => "image/jpeg".into(),
            MediaKind::Video => "video/mp4".into(),
            _ => "application/octet-stream".into(),
        });
    }
    spec.asset.content_url = Some(format!("/v1/accounts/one/media/{}/content", spec.asset.id));
    spec.asset.official_writeback = "complete".into();
}

async fn handle_get_favorite(
    State(s): State<MockFavServer>,
    AxumPath((_a, id)): AxumPath<(String, u32)>,
) -> Response {
    match s.favorites.get(&id) {
        Some(fav) => (StatusCode::OK, Json(fav.clone())).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "favorite_not_found"}})),
        )
            .into_response(),
    }
}

async fn handle_list_media(
    State(s): State<MockFavServer>,
    AxumPath((_a, id, data_id)): AxumPath<(String, u32, String)>,
) -> Response {
    s.media_list_calls.fetch_add(1, Ordering::SeqCst);
    let ids = s
        .item_assets
        .get(&(id, data_id))
        .cloned()
        .unwrap_or_default();
    let guard = s.assets.lock().unwrap();
    let items = ids
        .iter()
        .filter_map(|aid| guard.get(aid).map(|spec| spec.asset.clone()))
        .collect();
    Json(NativeMediaAssets { items }).into_response()
}

async fn handle_start_transfer(
    State(s): State<MockFavServer>,
    AxumPath((_a, id, data_id)): AxumPath<(String, u32, String)>,
    Json(req): Json<FavoriteMediaTransferRequest>,
) -> Response {
    let call_n = s.transfer_calls.fetch_add(1, Ordering::SeqCst) + 1;
    s.seen_transfer_requests
        .lock()
        .unwrap()
        .push((id, data_id.clone(), req.clone()));
    let ids = s
        .item_assets
        .get(&(id, data_id))
        .cloned()
        .unwrap_or_default();
    let mut guard = s.assets.lock().unwrap();
    let chosen_id = req.asset_id.clone().or_else(|| {
        ids.iter()
            .find(|aid| {
                guard.get(*aid).is_some_and(|spec| {
                    req.quality == MediaVariant::Best || spec.asset.variant == req.quality
                })
            })
            .cloned()
    });
    let Some(aid) = chosen_id else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": {"code": "unsupported_media"}})),
        )
            .into_response();
    };
    let Some(spec) = guard.get_mut(&aid) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "media_asset_not_found"}})),
        )
            .into_response();
    };
    match &spec.transfer_outcome {
        TransferOutcome::HttpError(status, code) => {
            (*status, Json(json!({"error": {"code": code}}))).into_response()
        }
        TransferOutcome::CompleteImmediate => {
            mark_spec_available(spec);
            let job = make_job(&format!("job_{call_n}"), &aid, "available", None);
            (StatusCode::ACCEPTED, Json(job)).into_response()
        }
        TransferOutcome::CompleteOnPoll => {
            let job_id = format!("job_{call_n}");
            s.jobs.lock().unwrap().insert(
                job_id.clone(),
                MockJobState {
                    asset_id: aid.clone(),
                    polls_remaining: 1,
                    stay_queued: false,
                },
            );
            (
                StatusCode::ACCEPTED,
                Json(make_job(&job_id, &aid, "queued", None)),
            )
                .into_response()
        }
        TransferOutcome::StayQueued => {
            let job_id = format!("job_{call_n}");
            s.jobs.lock().unwrap().insert(
                job_id.clone(),
                MockJobState {
                    asset_id: aid.clone(),
                    polls_remaining: 99,
                    stay_queued: true,
                },
            );
            (
                StatusCode::ACCEPTED,
                Json(make_job(&job_id, &aid, "queued", None)),
            )
                .into_response()
        }
    }
}

async fn handle_poll_job(
    State(s): State<MockFavServer>,
    AxumPath((_a, job_id)): AxumPath<(String, String)>,
) -> Response {
    let mut jobs = s.jobs.lock().unwrap();
    let Some(entry) = jobs.get_mut(&job_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "media_job_not_found"}})),
        )
            .into_response();
    };
    if entry.stay_queued {
        return Json(make_job(&job_id, &entry.asset_id, "running", None)).into_response();
    }
    if entry.polls_remaining > 0 {
        entry.polls_remaining -= 1;
    }
    if entry.polls_remaining == 0 {
        let aid = entry.asset_id.clone();
        if let Some(spec) = s.assets.lock().unwrap().get_mut(&aid) {
            mark_spec_available(spec);
        }
        Json(make_job(&job_id, &aid, "available", None)).into_response()
    } else {
        Json(make_job(&job_id, &entry.asset_id, "running", None)).into_response()
    }
}

async fn handle_get_asset(
    State(s): State<MockFavServer>,
    AxumPath((_a, asset_id)): AxumPath<(String, String)>,
) -> Response {
    match s.assets.lock().unwrap().get(&asset_id) {
        Some(spec) => Json(spec.asset.clone()).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "media_asset_not_found"}})),
        )
            .into_response(),
    }
}

async fn handle_get_content(
    State(s): State<MockFavServer>,
    AxumPath((_a, asset_id)): AxumPath<(String, String)>,
) -> Response {
    let guard = s.assets.lock().unwrap();
    let Some(spec) = guard.get(&asset_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "media_asset_not_found"}})),
        )
            .into_response();
    };
    let mime = spec
        .asset
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_LENGTH, spec.content.len().to_string()),
        ],
        spec.content.clone(),
    )
        .into_response()
}

async fn handle_channels_content(
    State(s): State<MockFavServer>,
    AxumPath((_a, id)): AxumPath<(String, u32)>,
    AxumQuery(params): AxumQuery<BTreeMap<String, String>>,
) -> Response {
    s.channels_calls.fetch_add(1, Ordering::SeqCst);
    let variant = params
        .get("variant")
        .cloned()
        .unwrap_or_else(|| "full".into());
    match s.channels_content.get(&(id, variant)) {
        Some((status, mime, bytes)) if status.is_success() => (
            *status,
            [
                (header::CONTENT_TYPE, mime.clone()),
                (header::CONTENT_LENGTH, bytes.len().to_string()),
                (header::ETAG, format!("\"{}\"", sha256_hex(bytes))),
            ],
            bytes.clone(),
        )
            .into_response(),
        Some((status, code, _)) => {
            (*status, Json(json!({"error": {"code": code}}))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "moment_media_unavailable"}})),
        )
            .into_response(),
    }
}

async fn start_mock_server(state: MockFavServer) -> (Remote, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/v1/accounts/{a}/favorites/{id}", get(handle_get_favorite))
        .route(
            "/v1/accounts/{a}/favorites/{id}/channels/content",
            get(handle_channels_content),
        )
        .route(
            "/v1/accounts/{a}/favorites/{id}/items/{data_id}/media",
            get(handle_list_media),
        )
        .route(
            "/v1/accounts/{a}/favorites/{id}/items/{data_id}/media-transfers",
            post(handle_start_transfer),
        )
        .route("/v1/accounts/{a}/media-jobs/{job_id}", get(handle_poll_job))
        .route("/v1/accounts/{a}/media/{asset_id}", get(handle_get_asset))
        .route(
            "/v1/accounts/{a}/media/{asset_id}/content",
            get(handle_get_content),
        )
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );
    (remote, handle)
}

fn dl_args(favorite_ids: Vec<u32>, output: Option<PathBuf>) -> FavoriteDownloadArgs {
    FavoriteDownloadArgs {
        favorite_ids,
        standard: false,
        cached_only: false,
        dry_run: false,
        format: "zip".into(),
        output,
        wait: 10,
    }
}

fn media_args(id: u32, item: Option<&str>, output: Option<PathBuf>) -> FavoriteMediaArgs {
    FavoriteMediaArgs {
        id,
        item: item.map(str::to_owned),
        quality: "best".into(),
        output,
        cached_only: false,
        detach: false,
        wait: 20,
    }
}

fn build_multi_favorite_fixture() -> (MockFavServer, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let body_bytes = b"<html><body>Trip</body></html>".to_vec();
    let pdf1_bytes = b"report-one-bytes".to_vec();
    let pdf2_bytes = b"report-two-bytes".to_vec();
    let pic_bytes = b"standalone-photo-bytes".to_vec();

    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        10,
        FavoriteType::Note,
        Some("Trip/2026 Plan"),
        vec![
            make_data_item(
                "d_body",
                FavoriteDataType::File,
                Some(FAVORITE_NOTE_BODY_HTML_ID),
                None,
                None,
                Some(body_bytes.len() as u64),
            ),
            make_data_item("d_txt", FavoriteDataType::Text, None, None, None, None),
            make_data_item(
                "d_f1",
                FavoriteDataType::File,
                Some("WeNote_1"),
                Some("report.pdf"),
                Some("pdf"),
                Some(pdf1_bytes.len() as u64),
            ),
            make_data_item(
                "d_f2",
                FavoriteDataType::File,
                Some("WeNote_2"),
                Some("report.pdf"),
                Some("pdf"),
                Some(pdf2_bytes.len() as u64),
            ),
        ],
    ));
    mock.add_favorite(make_favorite(
        22,
        FavoriteType::Image,
        None,
        vec![make_data_item(
            "d_pic",
            FavoriteDataType::Image,
            None,
            None,
            Some("png"),
            Some(pic_bytes.len() as u64),
        )],
    ));
    mock.add_asset(
        10,
        "d_body",
        make_asset(AssetSeed {
            id: "a_body",
            fav_id: 10,
            data_id: "d_body",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "available",
            content_type: Some("text/html"),
            bytes: &body_bytes,
        }),
        body_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    mock.add_asset(
        10,
        "d_f1",
        make_asset(AssetSeed {
            id: "a_f1",
            fav_id: 10,
            data_id: "d_f1",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: Some("application/pdf"),
            bytes: &pdf1_bytes,
        }),
        pdf1_bytes.clone(),
        TransferOutcome::CompleteOnPoll,
    );
    mock.add_asset(
        10,
        "d_f2",
        make_asset(AssetSeed {
            id: "a_f2",
            fav_id: 10,
            data_id: "d_f2",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: Some("application/pdf"),
            bytes: &pdf2_bytes,
        }),
        pdf2_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    mock.add_asset(
        22,
        "d_pic",
        make_asset(AssetSeed {
            id: "a_pic",
            fav_id: 22,
            data_id: "d_pic",
            kind: MediaKind::Image,
            variant: MediaVariant::Original,
            state: "available",
            content_type: Some("image/png"),
            bytes: &pic_bytes,
        }),
        pic_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    (mock, body_bytes, pdf1_bytes, pdf2_bytes, pic_bytes)
}

#[test]
fn cli_parses_favorites_media_and_download_flags_and_rejects_omitted_flags() {
    let media_cli = Cli::try_parse_from([
        "wx",
        "favorites",
        "media",
        "42",
        "--item",
        "d_img",
        "--quality",
        "thumbnail",
        "--output",
        "thumb.jpg",
        "--cached-only",
    ])
    .unwrap();
    match media_cli.command {
        crate::Command::Favorites {
            command: crate::favorites_cli::FavoriteCommand::Media(args),
        } => {
            assert_eq!(args.id, 42);
            assert_eq!(args.item.as_deref(), Some("d_img"));
            assert_eq!(args.quality, "thumbnail");
            assert_eq!(args.output, Some(PathBuf::from("thumb.jpg")));
            assert!(args.cached_only);
            assert!(!args.detach);
            assert_eq!(args.wait, 20);
        }
        _ => panic!("expected favorites media"),
    }

    let dl_cli = Cli::try_parse_from([
        "wx",
        "favorites",
        "download",
        "10",
        "20",
        "--standard",
        "--format",
        "dir",
        "--output",
        "out-dir",
        "--wait",
        "15",
    ])
    .unwrap();
    match dl_cli.command {
        crate::Command::Favorites {
            command: crate::favorites_cli::FavoriteCommand::Download(args),
        } => {
            assert_eq!(args.favorite_ids, vec![10, 20]);
            assert!(args.standard);
            assert_eq!(args.format, "dir");
            assert_eq!(args.output, Some(PathBuf::from("out-dir")));
            assert_eq!(args.wait, 15);
        }
        _ => panic!("expected favorites download"),
    }

    for argv in [
        ["wx", "favorites", "download"].as_slice(),
        ["wx", "favorites", "download", "10", "--item", "d1"].as_slice(),
        ["wx", "favorites", "download", "10", "--detach"].as_slice(),
        ["wx", "favorites", "media", "10", "--quality", "standard"].as_slice(),
        ["wx", "favorites", "media", "10", "--detach", "--wait", "5"].as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(argv).is_err(),
            "expected parse error for {argv:?}"
        );
    }
}

#[tokio::test]
async fn favorites_media_single_item_state_printing_cached_only_and_no_clobber() {
    let img_bytes = b"synthetic-favorite-photo-bytes".to_vec();
    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        7,
        FavoriteType::Image,
        None,
        vec![make_data_item(
            "d_photo",
            FavoriteDataType::Image,
            None,
            None,
            Some("jpg"),
            Some(img_bytes.len() as u64),
        )],
    ));
    mock.add_asset(
        7,
        "d_photo",
        make_asset(AssetSeed {
            id: "asset_photo",
            fav_id: 7,
            data_id: "d_photo",
            kind: MediaKind::Image,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: Some("image/jpeg"),
            bytes: &img_bytes,
        }),
        img_bytes.clone(),
        TransferOutcome::CompleteOnPoll,
    );
    let transfer_calls = mock.transfer_calls.clone();
    let seen_transfers = mock.seen_transfer_requests.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. --cached-only never starts a transfer and returns state=not_cached (exit 9).
    let mut cached_args = media_args(7, None, None);
    cached_args.cached_only = true;
    let not_cached = run_media(&remote, cached_args).await.unwrap();
    assert_eq!(not_cached["state"], "not_cached");
    assert_eq!(not_cached["favoriteId"], 7);
    assert_eq!(not_cached["itemId"], "d_photo");
    assert_eq!(outcome::result_exit(&not_cached), 9);
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 0);

    // 2. Single item without --item downloads and saves to --output.
    let out_file = tmp.path().join("photo.jpg");
    let saved = run_media(&remote, media_args(7, None, Some(out_file.clone())))
        .await
        .unwrap();
    assert_eq!(saved["state"], "available");
    assert_eq!(saved["output"], json!(out_file));
    assert_eq!(outcome::result_exit(&saved), 0);
    assert_eq!(std::fs::read(&out_file).unwrap(), img_bytes);
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 1);
    {
        let seen = seen_transfers.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].0, seen[0].1.as_str(), seen[0].2.quality),
            (7, "d_photo", MediaVariant::Best)
        );
    }

    // 3. Without --output, prints cached asset state without starting another transfer.
    let mut state_args = media_args(7, None, None);
    state_args.cached_only = true;
    let state_only = run_media(&remote, state_args).await.unwrap();
    assert_eq!(state_only["state"], "available");
    assert_eq!(state_only["id"], "asset_photo");
    assert!(state_only.get("output").is_none());
    assert_eq!(outcome::result_exit(&state_only), 0);
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 1);

    // 4. Existing --output path is refused with exit 2.
    let clobber = run_media(&remote, media_args(7, None, Some(out_file)))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&clobber).0, 2);

    server.abort();
}

#[tokio::test]
async fn favorites_media_detach_returns_queued_job_with_exit_0() {
    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        8,
        FavoriteType::File,
        None,
        vec![make_data_item(
            "d_big",
            FavoriteDataType::File,
            None,
            Some("big.bin"),
            Some("bin"),
            Some(4096),
        )],
    ));
    mock.add_asset(
        8,
        "d_big",
        make_asset(AssetSeed {
            id: "asset_big",
            fav_id: 8,
            data_id: "d_big",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: Some("application/octet-stream"),
            bytes: &[0u8; 16],
        }),
        vec![0u8; 16],
        TransferOutcome::StayQueued,
    );
    let (remote, server) = start_mock_server(mock).await;
    let mut args = media_args(8, None, None);
    args.quality = "original".into();
    args.detach = true;
    let detached = run_media(&remote, args).await.unwrap();
    assert_eq!(detached["state"], "queued");
    assert_eq!(detached["id"], "job_1");
    assert_eq!(outcome::result_exit(&detached), 0);
    server.abort();
}

#[tokio::test]
async fn favorites_media_multi_item_requires_item_flag_and_lists_items() {
    let pdf_bytes = b"%PDF-1.4 note attachment".to_vec();
    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        18,
        FavoriteType::Note,
        Some("Trip Notes"),
        vec![
            make_data_item(
                "d_body",
                FavoriteDataType::File,
                Some(FAVORITE_NOTE_BODY_HTML_ID),
                None,
                Some("htm"),
                Some(16),
            ),
            make_data_item(
                "d_recording",
                FavoriteDataType::Voice,
                Some("WeNote_2"),
                Some("memo.speex"),
                Some("speex"),
                Some(120),
            ),
            make_data_item(
                "d_chat",
                FavoriteDataType::Voice,
                None,
                None,
                Some("speex"),
                Some(120),
            ),
            make_data_item("d_txt", FavoriteDataType::Text, None, None, None, None),
            make_data_item(
                "d_pdf",
                FavoriteDataType::File,
                Some("WeNote_1"),
                Some("itinerary.pdf"),
                Some("pdf"),
                Some(pdf_bytes.len() as u64),
            ),
        ],
    ));
    mock.add_asset(
        18,
        "d_pdf",
        make_asset(AssetSeed {
            id: "asset_pdf",
            fav_id: 18,
            data_id: "d_pdf",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "available",
            content_type: Some("application/pdf"),
            bytes: &pdf_bytes,
        }),
        pdf_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    let media_list_calls = mock.media_list_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // Omitting --item fails with exit 2 and lists every attachment's dataId and kind.
    let err = run_media(&remote, media_args(18, None, None))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&err).0, 2);
    let msg = format!("{err:#}");
    assert!(
        msg.contains("d_recording") && msg.contains("memo.speex"),
        "{msg}"
    );
    assert!(!msg.contains("d_chat"), "{msg}");
    assert!(msg.contains("d_body") && msg.contains("note_body"), "{msg}");
    assert!(
        msg.contains("d_pdf") && msg.contains("itinerary.pdf"),
        "{msg}"
    );
    assert!(
        !msg.contains("d_txt"),
        "text item should not be listed: {msg}"
    );
    assert_eq!(media_list_calls.load(Ordering::SeqCst), 0);

    // Unknown --item fails with exit 2 before calling /media.
    let unknown = run_media(&remote, media_args(18, Some("no_such_item"), None))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&unknown).0, 2);
    assert_eq!(media_list_calls.load(Ordering::SeqCst), 0);

    // Passing --item selects and saves the attachment.
    let pdf_out = tmp.path().join("itinerary.pdf");
    let mut ok_args = media_args(18, Some("d_pdf"), Some(pdf_out.clone()));
    ok_args.quality = "original".into();
    let ok = run_media(&remote, ok_args).await.unwrap();
    assert_eq!(ok["state"], "available");
    assert_eq!(std::fs::read(&pdf_out).unwrap(), pdf_bytes);

    server.abort();
}

#[tokio::test]
async fn favorites_download_dry_run_groups_files_and_writes_nothing() {
    let (mock, _, _, _, _) = build_multi_favorite_fixture();
    let transfer_calls = mock.transfer_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let dry_out = tmp.path().join("unused.zip");

    let mut args = dl_args(vec![10, 22], Some(dry_out.clone()));
    args.dry_run = true;
    let dry = run_download(&remote, args).await.unwrap();
    assert_eq!(dry["packaging"], "zip");
    assert_eq!(dry["summary"]["totalItems"], 4);
    assert_eq!(dry["summary"]["includedItems"], 4);
    assert_eq!(dry["summary"]["fetchCount"], 2);
    assert_eq!(dry["favorites"].as_array().unwrap().len(), 2);
    assert_eq!(dry["favorites"][0]["folder"], "10-Trip-2026 Plan");
    assert_eq!(dry["favorites"][0]["items"][0]["kind"], "note_body");
    assert_eq!(
        dry["favorites"][0]["items"][0]["archivePath"],
        "10-Trip-2026 Plan/d_body.htm"
    );
    assert_eq!(
        dry["favorites"][0]["items"][2]["archivePath"],
        "10-Trip-2026 Plan/report_2.pdf"
    );
    assert_eq!(dry["favorites"][1]["folder"], "22-image");
    assert_eq!(
        dry["favorites"][1]["items"][0]["archivePath"],
        "22-image/d_pic.png"
    );
    assert_eq!(outcome::result_exit(&dry), 0);
    assert!(!dry_out.exists());
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 0);

    server.abort();
}

#[tokio::test]
async fn favorites_download_several_favorites_zip_dir_and_no_clobber() {
    let (mock, body_bytes, pdf1_bytes, pdf2_bytes, pic_bytes) = build_multi_favorite_fixture();
    let transfer_calls = mock.transfer_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. Default ZIP download creates per-favorite folders inside the ZIP.
    let zip_dest = tmp.path().join("favs.zip");
    let zip_res = run_download(&remote, dl_args(vec![10, 22], Some(zip_dest.clone())))
        .await
        .unwrap();
    assert_eq!(zip_res["state"], "ready");
    assert_eq!(zip_res["output"], json!(zip_dest));
    assert_eq!(outcome::result_exit(&zip_res), 0);
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 2);

    let extracted = tmp.path().join("unzipped");
    extract_zip_file_to_new_dir(&zip_dest, &extracted).unwrap();
    assert_eq!(
        std::fs::read(extracted.join("10-Trip-2026 Plan/d_body.htm")).unwrap(),
        body_bytes
    );
    assert_eq!(
        std::fs::read(extracted.join("10-Trip-2026 Plan/report.pdf")).unwrap(),
        pdf1_bytes
    );
    assert_eq!(
        std::fs::read(extracted.join("10-Trip-2026 Plan/report_2.pdf")).unwrap(),
        pdf2_bytes
    );
    assert_eq!(
        std::fs::read(extracted.join("22-image/d_pic.png")).unwrap(),
        pic_bytes
    );

    // 2. Refuses overwriting existing output path (exit 2).
    let clobber = run_download(&remote, dl_args(vec![10, 22], Some(zip_dest)))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&clobber).0, 2);

    // 3. --format dir writes the same per-favorite layout directly into a new directory.
    let dir_dest = tmp.path().join("favs-dir");
    let mut dir_args = dl_args(vec![10, 22], Some(dir_dest.clone()));
    dir_args.format = "dir".into();
    let dir_res = run_download(&remote, dir_args).await.unwrap();
    assert_eq!(dir_res["state"], "ready");
    assert_eq!(outcome::result_exit(&dir_res), 0);
    assert_eq!(
        std::fs::read(dir_dest.join("10-Trip-2026 Plan/d_body.htm")).unwrap(),
        body_bytes
    );
    assert_eq!(
        std::fs::read(dir_dest.join("10-Trip-2026 Plan/report.pdf")).unwrap(),
        pdf1_bytes
    );
    assert_eq!(
        std::fs::read(dir_dest.join("10-Trip-2026 Plan/report_2.pdf")).unwrap(),
        pdf2_bytes
    );
    assert_eq!(
        std::fs::read(dir_dest.join("22-image/d_pic.png")).unwrap(),
        pic_bytes
    );

    server.abort();
}

#[tokio::test]
async fn favorites_download_single_file_saves_raw_and_standard_picks_cover() {
    let video_bytes = b"full-mp4-video-payload".to_vec();
    let cover_bytes = b"jpeg-cover-thumbnail".to_vec();
    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        31,
        FavoriteType::Video,
        Some("clip"),
        vec![make_data_item(
            "d_vid",
            FavoriteDataType::Video,
            None,
            Some("clip.mp4"),
            Some("mp4"),
            Some(video_bytes.len() as u64),
        )],
    ));
    mock.add_asset(
        31,
        "d_vid",
        make_asset(AssetSeed {
            id: "a_thumb",
            fav_id: 31,
            data_id: "d_vid",
            kind: MediaKind::Video,
            variant: MediaVariant::Thumbnail,
            state: "available",
            content_type: Some("image/jpeg"),
            bytes: &cover_bytes,
        }),
        cover_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    mock.add_asset(
        31,
        "d_vid",
        make_asset(AssetSeed {
            id: "a_orig",
            fav_id: 31,
            data_id: "d_vid",
            kind: MediaKind::Video,
            variant: MediaVariant::Original,
            state: "available",
            content_type: Some("video/mp4"),
            bytes: &video_bytes,
        }),
        video_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    let raw_mp4 = tmp.path().join("saved-clip.mp4");
    let res = run_download(&remote, dl_args(vec![31], Some(raw_mp4.clone())))
        .await
        .unwrap();
    assert_eq!(res["packaging"], "single_file");
    assert_eq!(res["suggestedFilename"], "clip.mp4");
    assert_eq!(outcome::result_exit(&res), 0);
    assert_eq!(std::fs::read(&raw_mp4).unwrap(), video_bytes);

    let cover_out = tmp.path().join("cover.jpg");
    let mut std_args = dl_args(vec![31], Some(cover_out.clone()));
    std_args.standard = true;
    let std_res = run_download(&remote, std_args).await.unwrap();
    assert_eq!(std_res["packaging"], "single_file");
    assert_eq!(std_res["suggestedFilename"], "clip.jpg");
    assert_eq!(outcome::result_exit(&std_res), 0);
    assert_eq!(std::fs::read(&cover_out).unwrap(), cover_bytes);

    server.abort();
}

#[tokio::test]
async fn favorites_download_expired_and_oversized_items_exit_9_while_others_save() {
    let good_bytes = b"available-file-bytes".to_vec();
    let mut mock = MockFavServer::default();
    for (id, kind, title, did, fmt, size) in [
        (
            40,
            FavoriteType::File,
            "Good",
            "d_good",
            "txt",
            good_bytes.len() as u64,
        ),
        (41, FavoriteType::Image, "Old", "d_old", "jpg", 512),
        (
            42,
            FavoriteType::Image,
            "Huge",
            "d_huge",
            "jpg",
            30 * 1024 * 1024,
        ),
    ] {
        let dtype = if kind == FavoriteType::File {
            FavoriteDataType::File
        } else {
            FavoriteDataType::Image
        };
        mock.add_favorite(make_favorite(
            id,
            kind,
            Some(title),
            vec![make_data_item(
                did,
                dtype,
                None,
                Some(&format!("{}.{fmt}", title.to_lowercase())),
                Some(fmt),
                Some(size),
            )],
        ));
    }
    mock.add_asset(
        40,
        "d_good",
        make_asset(AssetSeed {
            id: "a_good",
            fav_id: 40,
            data_id: "d_good",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "available",
            content_type: Some("text/plain"),
            bytes: &good_bytes,
        }),
        good_bytes.clone(),
        TransferOutcome::CompleteImmediate,
    );
    mock.add_asset(
        41,
        "d_old",
        make_asset(AssetSeed {
            id: "a_old",
            fav_id: 41,
            data_id: "d_old",
            kind: MediaKind::Image,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: None,
            bytes: &[0u8; 16],
        }),
        vec![],
        TransferOutcome::HttpError(StatusCode::GONE, "media_expired"),
    );
    mock.add_asset(
        42,
        "d_huge",
        make_asset(AssetSeed {
            id: "a_huge",
            fav_id: 42,
            data_id: "d_huge",
            kind: MediaKind::Image,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: None,
            bytes: &[0u8; 16],
        }),
        vec![],
        TransferOutcome::HttpError(StatusCode::PAYLOAD_TOO_LARGE, "image_size_limit"),
    );

    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let partial_zip = tmp.path().join("partial.zip");
    let partial = run_download(
        &remote,
        dl_args(vec![40, 41, 42], Some(partial_zip.clone())),
    )
    .await
    .unwrap();
    assert_eq!(partial["state"], "partial");
    assert_eq!(outcome::result_exit(&partial), 9);
    assert_eq!(partial["summary"]["includedItems"], 1);
    assert_eq!(partial["summary"]["skippedItems"], 2);
    assert_eq!(partial["favorites"][1]["items"][0]["state"], "expired");
    assert_eq!(
        partial["favorites"][1]["items"][0]["reason"],
        "media_expired"
    );
    assert_eq!(partial["favorites"][2]["items"][0]["state"], "unsupported");
    assert_eq!(
        partial["favorites"][2]["items"][0]["reason"],
        "image_size_limit"
    );

    let extracted = tmp.path().join("partial-extracted");
    extract_zip_file_to_new_dir(&partial_zip, &extracted).unwrap();
    assert_eq!(
        std::fs::read(extracted.join("40-Good/good.txt")).unwrap(),
        good_bytes
    );

    server.abort();
}

#[tokio::test]
async fn favorites_download_cached_only_exits_9_and_wait_timeout_exits_7() {
    let mut mock = MockFavServer::default();
    mock.add_favorite(make_favorite(
        43,
        FavoriteType::File,
        Some("Slow"),
        vec![make_data_item(
            "d_slow",
            FavoriteDataType::File,
            None,
            Some("slow.bin"),
            Some("bin"),
            Some(1024),
        )],
    ));
    mock.add_asset(
        43,
        "d_slow",
        make_asset(AssetSeed {
            id: "a_slow",
            fav_id: 43,
            data_id: "d_slow",
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            state: "pending",
            content_type: None,
            bytes: &[0u8; 16],
        }),
        vec![],
        TransferOutcome::StayQueued,
    );
    let transfer_calls = mock.transfer_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // --cached-only starts no transfers, writes nothing, exits 9.
    let cached_out = tmp.path().join("never-created.bin");
    let mut cached_args = dl_args(vec![43], Some(cached_out.clone()));
    cached_args.cached_only = true;
    let cached_miss = run_download(&remote, cached_args).await.unwrap();
    assert_eq!(cached_miss["state"], "failed");
    assert_eq!(cached_miss["reason"], "media_not_cached");
    assert_eq!(outcome::result_exit(&cached_miss), 9);
    assert!(!cached_out.exists());
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 0);

    // --wait 0 on an active transfer marks clientWaitExpired=true -> exit 7 without writing.
    let slow_out = tmp.path().join("still-running.bin");
    let mut wait_args = dl_args(vec![43], Some(slow_out.clone()));
    wait_args.wait = 0;
    let timed_out = run_download(&remote, wait_args).await.unwrap();
    assert_eq!(timed_out["state"], "preparing");
    assert_eq!(timed_out["clientWaitExpired"], true);
    assert_eq!(outcome::result_exit(&timed_out), 7);
    assert!(!slow_out.exists());

    server.abort();
}

#[tokio::test]
async fn channels_favorites_work_in_media_and_download_commands() {
    let mut mock = MockFavServer::default();
    let cover_bytes = b"\xff\xd8\xff\xe0channels-cover".to_vec();
    let video_bytes = b"\x00\x00\x00\x18ftypisomchannels-mp4".to_vec();
    let mut video_fav = make_favorite(70, FavoriteType::Channels, Some("Coastal Video"), vec![]);
    video_fav.channels = Some(FavoriteChannels {
        kind: FavoriteChannelsKind::Video,
        object_id: Some("14200000000000000888".into()),
        author: Some("Coastal Trails".into()),
        description: Some("Morning fog".into()),
        duration_seconds: Some(96),
        width: Some(720),
        height: Some(1280),
        live_status: None,
        has_cover: true,
        playable: true,
    });
    mock.add_favorite(video_fav);
    mock.channels_content.insert(
        (70, "thumb".into()),
        (StatusCode::OK, "image/jpeg".into(), cover_bytes.clone()),
    );
    mock.channels_content.insert(
        (70, "full".into()),
        (StatusCode::OK, "video/mp4".into(), video_bytes.clone()),
    );
    let mut live_fav = make_favorite(71, FavoriteType::Channels, Some("Ended Live"), vec![]);
    live_fav.channels = Some(FavoriteChannels {
        kind: FavoriteChannelsKind::Live,
        object_id: Some("14200000000000000889".into()),
        author: Some("Studio".into()),
        description: Some("Acoustic set".into()),
        duration_seconds: None,
        width: None,
        height: None,
        live_status: Some(wechat_core::ChannelsLiveStatus::Ended),
        has_cover: false,
        playable: false,
    });
    mock.add_favorite(live_fav);

    let channels_calls = mock.channels_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // `wx favorites media` reports availability without downloading when --output is omitted.
    let info = run_media(
        &remote,
        FavoriteMediaArgs {
            id: 70,
            item: None,
            quality: "best".into(),
            output: None,
            cached_only: false,
            detach: false,
            wait: 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(info["state"], "available");
    assert_eq!(info["variant"], "full");
    assert_eq!(info["playable"], true);
    assert_eq!(channels_calls.load(Ordering::SeqCst), 0);

    // Streams cover (`--quality thumbnail`) and video (`--quality original`) to disk.
    let thumb_path = tmp.path().join("cover.jpg");
    run_media(
        &remote,
        FavoriteMediaArgs {
            id: 70,
            item: None,
            quality: "thumbnail".into(),
            output: Some(thumb_path.clone()),
            cached_only: false,
            detach: false,
            wait: 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&thumb_path).unwrap(), cover_bytes);

    let video_path = tmp.path().join("clip.mp4");
    run_media(
        &remote,
        FavoriteMediaArgs {
            id: 70,
            item: None,
            quality: "original".into(),
            output: Some(video_path.clone()),
            cached_only: false,
            detach: false,
            wait: 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&video_path).unwrap(), video_bytes);

    // Non-playable live favorite without cover fails with exit 9.
    let err = run_media(
        &remote,
        FavoriteMediaArgs {
            id: 71,
            item: None,
            quality: "best".into(),
            output: None,
            cached_only: false,
            detach: false,
            wait: 20,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(outcome::describe(&err).exit, 9);

    // `wx favorites download --dry-run` previews Channels video + unsupported ended live.
    let mut preview_args = dl_args(vec![70, 71], None);
    preview_args.dry_run = true;
    let preview = run_download(&remote, preview_args).await.unwrap();
    assert_eq!(preview["summary"]["totalItems"], 2);
    assert_eq!(preview["summary"]["includedItems"], 1);
    assert_eq!(preview["summary"]["skippedItems"], 1);

    // `wx favorites download --wait 0` honors the wait bound for Channels favorites without streaming.
    let before_wait0 = channels_calls.load(Ordering::SeqCst);
    let mut wait0_args = dl_args(vec![70], Some(tmp.path().join("wait0.mp4")));
    wait0_args.wait = 0;
    let wait0_res = run_download(&remote, wait0_args).await.unwrap();
    assert_eq!(wait0_res["state"], "preparing");
    assert_eq!(wait0_res["clientWaitExpired"], true);
    assert_eq!(channels_calls.load(Ordering::SeqCst), before_wait0);

    // `wx favorites download` saves single Channels video to raw MP4 file.
    let dl_path = tmp.path().join("downloaded.mp4");
    let res = run_download(&remote, dl_args(vec![70], Some(dl_path.clone())))
        .await
        .unwrap();
    assert_eq!(res["state"], "ready");
    assert_eq!(std::fs::read(&dl_path).unwrap(), video_bytes);

    server.abort();
}
