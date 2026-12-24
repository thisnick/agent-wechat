use super::*;
use crate::{
    moments_cli::{notices, save_media, MomentNoticesCommand, MomentsCommand},
    output,
};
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
use wechat_core::{
    downloads::extract_zip_file_to_new_dir, Moment, MomentFeedIndicator, MomentFeedRead,
    MomentFeedReadSyncState, MomentKind, MomentMediaItem, MomentMediaKind, MomentNoticePage,
    MomentNoticeReadSyncState, MomentNoticesRead, MomentShare, MomentShareKind, MomentsStatus,
};

#[derive(Clone)]
enum MockMediaReply {
    Bytes {
        content_type: String,
        body: Vec<u8>,
        etag_override: Option<String>,
    },
    Chunked {
        content_type: String,
        body: Vec<u8>,
        etag: String,
    },
    Error {
        status: StatusCode,
        code: &'static str,
    },
}

#[derive(Clone)]
enum MockReadReply {
    Ok(MomentNoticesRead),
    Error(StatusCode, &'static str),
}

type ContentRequestLog = Arc<Mutex<Vec<(String, u32, Option<String>)>>>;

#[derive(Clone)]
struct MockMomentsServer {
    moments: BTreeMap<String, Moment>,
    media: BTreeMap<(String, u32, String), MockMediaReply>,
    read_reply: MockReadReply,
    feed_status_reply: MomentsStatus,
    feed_read_reply: MomentFeedRead,
    seen_feed_read_bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    post_get_calls: Arc<AtomicUsize>,
    content_calls: Arc<AtomicUsize>,
    seen_content_requests: ContentRequestLog,
    seen_notices_read_bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    seen_notices_queries: Arc<Mutex<Vec<BTreeMap<String, String>>>>,
}

impl Default for MockMomentsServer {
    fn default() -> Self {
        Self {
            moments: BTreeMap::new(),
            media: BTreeMap::new(),
            read_reply: MockReadReply::Ok(MomentNoticesRead {
                updated: 0,
                up_to: None,
                remote_sync: MomentNoticeReadSyncState::NotNeeded,
                service_code: None,
            }),
            feed_status_reply: MomentsStatus {
                feed: None,
                unread_notice_count: 0,
            },
            feed_read_reply: MomentFeedRead {
                cleared: false,
                up_to: None,
                remote_sync: MomentFeedReadSyncState::NotNeeded,
            },
            seen_feed_read_bodies: Arc::new(Mutex::new(Vec::new())),
            post_get_calls: Arc::new(AtomicUsize::new(0)),
            content_calls: Arc::new(AtomicUsize::new(0)),
            seen_content_requests: Arc::new(Mutex::new(Vec::new())),
            seen_notices_read_bodies: Arc::new(Mutex::new(Vec::new())),
            seen_notices_queries: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl MockMomentsServer {
    fn add_moment(&mut self, moment: Moment) {
        self.moments.insert(moment.id.clone(), moment);
    }

    fn add_media(&mut self, id: &str, index: u32, variant: &str, content_type: &str, body: &[u8]) {
        self.media.insert(
            (id.to_owned(), index, variant.to_owned()),
            MockMediaReply::Bytes {
                content_type: content_type.to_owned(),
                body: body.to_vec(),
                etag_override: None,
            },
        );
    }

    fn add_media_error(
        &mut self,
        id: &str,
        index: u32,
        variant: &str,
        status: StatusCode,
        code: &'static str,
    ) {
        self.media.insert(
            (id.to_owned(), index, variant.to_owned()),
            MockMediaReply::Error { status, code },
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn make_moment(
    id: &str,
    author: &str,
    author_name: Option<&str>,
    kind: MomentKind,
    media: Vec<MomentMediaItem>,
    deleted: bool,
) -> Moment {
    Moment {
        pinned: false,
        id: id.into(),
        author: author.into(),
        author_name: author_name.map(str::to_owned),
        created_at: 1_700_000_000,
        text: String::new(),
        kind,
        media,
        share: (kind == MomentKind::Channels).then(|| MomentShare {
            kind: MomentShareKind::Channels,
            title: "Channels clip".into(),
            source: Some("Creator".into()),
            url: None,
            subtitle: None,
            album: None,
            audio_url: None,
            low_audio_url: None,
            cover_url: None,
            app_id: None,
            item_id: None,
            live_status: None,
        }),
        location: None,
        likes: vec![],
        comments: vec![],
        liked_by_me: false,
        deleted,
    }
}

fn media_item(index: u32, kind: MomentMediaKind, full: bool) -> MomentMediaItem {
    MomentMediaItem {
        index,
        kind,
        width: Some(1080),
        height: Some(1920),
        duration_seconds: (kind == MomentMediaKind::Video).then_some(15.0),
        full,
    }
}

async fn handle_get_moment(
    State(s): State<MockMomentsServer>,
    AxumPath((_a, id)): AxumPath<(String, String)>,
) -> Response {
    s.post_get_calls.fetch_add(1, Ordering::SeqCst);
    match s.moments.get(&id) {
        Some(moment) => Json(moment.clone()).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "moment_not_found"}})),
        )
            .into_response(),
    }
}

async fn handle_get_moment_media(
    State(s): State<MockMomentsServer>,
    AxumPath((_a, id, index)): AxumPath<(String, String, u32)>,
    AxumQuery(params): AxumQuery<BTreeMap<String, String>>,
) -> Response {
    s.content_calls.fetch_add(1, Ordering::SeqCst);
    let variant_param = params.get("variant").cloned();
    s.seen_content_requests
        .lock()
        .unwrap()
        .push((id.clone(), index, variant_param.clone()));
    let variant = variant_param.unwrap_or_else(|| "full".into());
    match s.media.get(&(id, index, variant)) {
        Some(MockMediaReply::Bytes {
            content_type,
            body,
            etag_override,
        }) => {
            let etag = etag_override
                .clone()
                .unwrap_or_else(|| format!("\"{}\"", sha256_hex(body)));
            (
                [
                    (header::CONTENT_TYPE, content_type.clone()),
                    (header::CONTENT_LENGTH, body.len().to_string()),
                    (header::ETAG, etag),
                ],
                body.clone(),
            )
                .into_response()
        }
        Some(MockMediaReply::Chunked {
            content_type,
            body,
            etag,
        }) => {
            let chunk = axum::body::Bytes::from(body.clone());
            let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(chunk) });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type.clone())
                .header(header::ETAG, etag.clone())
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }
        Some(MockMediaReply::Error { status, code }) => {
            (*status, Json(json!({"error": {"code": code}}))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "moment_media_unavailable"}})),
        )
            .into_response(),
    }
}

async fn handle_list_notices(
    State(s): State<MockMomentsServer>,
    AxumQuery(params): AxumQuery<BTreeMap<String, String>>,
) -> Response {
    s.seen_notices_queries.lock().unwrap().push(params);
    Json(MomentNoticePage {
        items: vec![],
        next: None,
    })
    .into_response()
}

async fn handle_read_notices(
    State(s): State<MockMomentsServer>,
    body: axum::body::Bytes,
) -> Response {
    s.seen_notices_read_bodies
        .lock()
        .unwrap()
        .push(body.to_vec());
    match &s.read_reply {
        MockReadReply::Ok(res) => Json(res.clone()).into_response(),
        MockReadReply::Error(status, code) => {
            (*status, Json(json!({"error": {"code": code}}))).into_response()
        }
    }
}

async fn handle_moments_status(State(s): State<MockMomentsServer>) -> Response {
    Json(s.feed_status_reply.clone()).into_response()
}

async fn handle_moments_read(
    State(s): State<MockMomentsServer>,
    body: axum::body::Bytes,
) -> Response {
    s.seen_feed_read_bodies.lock().unwrap().push(body.to_vec());
    Json(s.feed_read_reply.clone()).into_response()
}

async fn start_mock_server(state: MockMomentsServer) -> (Remote, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/v1/accounts/{a}/moments/status",
            get(handle_moments_status),
        )
        .route("/v1/accounts/{a}/moments/read", post(handle_moments_read))
        .route("/v1/accounts/{a}/moments/{id}", get(handle_get_moment))
        .route(
            "/v1/accounts/{a}/moments/{id}/media/{index}/content",
            get(handle_get_moment_media),
        )
        .route("/v1/accounts/{a}/moment-notices", get(handle_list_notices))
        .route(
            "/v1/accounts/{a}/moment-notices/read",
            post(handle_read_notices),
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

fn dl_args(ids: &[&str], output: Option<PathBuf>) -> MomentDownloadArgs {
    MomentDownloadArgs {
        ids: ids.iter().map(|s| (*s).to_owned()).collect(),
        thumb: false,
        dry_run: false,
        format: "zip".into(),
        output,
    }
}

#[test]
fn cli_parses_moments_notices_read_and_download_flags() {
    // Existing `wx moments notices` list flags stay backwards-compatible.
    let list_cli = Cli::try_parse_from([
        "wx", "moments", "notices", "--unread", "--before", "99", "--limit", "10",
    ])
    .unwrap();
    match list_cli.command {
        Command::Moments {
            command:
                MomentsCommand::Notices {
                    command: None,
                    unread: true,
                    before,
                    limit: Some(10),
                },
        } => assert_eq!(before.as_deref(), Some("99")),
        _ => panic!("expected moments notices list"),
    }

    // `wx moments notices read` accepts global flags in every position.
    for argv in [
        ["wx", "moments", "notices", "read"].as_slice(),
        ["wx", "--json", "moments", "notices", "read"].as_slice(),
        ["wx", "moments", "notices", "--json", "read"].as_slice(),
        ["wx", "moments", "notices", "read", "--json"].as_slice(),
        ["wx", "moments", "notices", "--account", "one", "read"].as_slice(),
    ] {
        let parsed = Cli::try_parse_from(argv).unwrap_or_else(|e| panic!("{argv:?}: {e}"));
        assert!(matches!(
            parsed.command,
            Command::Moments {
                command: MomentsCommand::Notices {
                    command: Some(MomentNoticesCommand::Read),
                    unread: false,
                    before: None,
                    limit: None,
                }
            }
        ));
    }

    // List flags after `read` are rejected at parse time.
    for invalid in [
        ["wx", "moments", "notices", "read", "--unread"].as_slice(),
        ["wx", "moments", "notices", "read", "--limit", "5"].as_slice(),
        ["wx", "moments", "notices", "read", "--before", "42"].as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(invalid).is_err(),
            "expected parse error for {invalid:?}"
        );
    }

    // List flags placed before `read` parse into `Notices` and are rejected by `notices()` with exit 2.
    let mixed = Cli::try_parse_from(["wx", "moments", "notices", "--unread", "read"]).unwrap();
    assert!(matches!(
        mixed.command,
        Command::Moments {
            command: MomentsCommand::Notices {
                command: Some(MomentNoticesCommand::Read),
                unread: true,
                before: None,
                limit: None,
            }
        }
    ));

    // `wx moments download` parses IDs and options cleanly.
    let dl_cli = Cli::try_parse_from([
        "wx",
        "moments",
        "download",
        "100",
        "200",
        "--thumb",
        "--dry-run",
        "--format",
        "dir",
        "-o",
        "out-dir",
    ])
    .unwrap();
    match dl_cli.command {
        Command::Moments {
            command: MomentsCommand::Download(args),
        } => {
            assert_eq!(args.ids, vec!["100", "200"]);
            assert!(args.thumb);
            assert!(args.dry_run);
            assert_eq!(args.format, "dir");
            assert_eq!(args.output, Some(PathBuf::from("out-dir")));
        }
        _ => panic!("expected moments download"),
    }

    for invalid in [
        ["wx", "moments", "download"].as_slice(),
        ["wx", "moments", "download", "100", "--format", "tar"].as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(invalid).is_err(),
            "expected parse error for {invalid:?}"
        );
    }
}

#[tokio::test]
async fn moments_notices_read_posts_and_formats_result_and_errors() {
    let mut mock = MockMomentsServer {
        read_reply: MockReadReply::Ok(MomentNoticesRead {
            updated: 3,
            up_to: Some(1_700_000_123),
            remote_sync: MomentNoticeReadSyncState::Accepted,
            service_code: Some(0),
        }),
        ..MockMomentsServer::default()
    };
    let bodies = mock.seen_notices_read_bodies.clone();
    let queries = mock.seen_notices_queries.clone();
    let (remote, server) = start_mock_server(mock.clone()).await;

    // 1. `wx moments notices read` calls POST /moment-notices/read with empty body.
    let res = notices(&remote, Some(MomentNoticesCommand::Read), false, None, None)
        .await
        .unwrap();
    assert_eq!(res["updated"], 3);
    assert_eq!(res["upTo"], 1_700_000_123);
    assert_eq!(res["remoteSync"], "accepted");
    assert_eq!(res["serviceCode"], 0);
    assert_eq!(outcome::result_exit(&res), 0);
    assert_eq!(bodies.lock().unwrap().as_slice(), &[Vec::<u8>::new()]);
    let human = output::details(&res);
    assert!(human.contains("Updated: 3"), "{human}");
    assert!(human.contains("Up To: 1700000123"), "{human}");
    assert!(human.contains("Remote Sync: accepted"), "{human}");

    // 2. Listing notices still hits GET /moment-notices?unread=true.
    let list = notices(&remote, None, true, Some("50".into()), Some(10))
        .await
        .unwrap();
    assert_eq!(list["items"], json!([]));
    {
        let seen = queries.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].get("unread").map(String::as_str), Some("true"));
        assert_eq!(seen[0].get("before").map(String::as_str), Some("50"));
        assert_eq!(seen[0].get("limit").map(String::as_str), Some("10"));
    }

    // 3. Direct calls mixing `read` with list flags are rejected with exit 2 without HTTP.
    for (unread, before, limit) in [
        (true, None, None),
        (false, Some("42".into()), None),
        (false, None, Some(5)),
    ] {
        let bad = notices(
            &remote,
            Some(MomentNoticesCommand::Read),
            unread,
            before,
            limit,
        )
        .await
        .unwrap_err();
        assert_eq!(outcome::classify(&bad).0, 2);
    }
    assert_eq!(bodies.lock().unwrap().len(), 1);
    server.abort();

    // 4. `not_needed` and `failed` remoteSync states serialize and exit 0 cleanly.
    for (reply, expected_sync) in [
        (
            MomentNoticesRead {
                updated: 0,
                up_to: None,
                remote_sync: MomentNoticeReadSyncState::NotNeeded,
                service_code: None,
            },
            "not_needed",
        ),
        (
            MomentNoticesRead {
                updated: 2,
                up_to: Some(1_700_000_200),
                remote_sync: MomentNoticeReadSyncState::Failed,
                service_code: None,
            },
            "failed",
        ),
    ] {
        mock.read_reply = MockReadReply::Ok(reply);
        let (remote, server) = start_mock_server(mock.clone()).await;
        let out = notices(&remote, Some(MomentNoticesCommand::Read), false, None, None)
            .await
            .unwrap();
        assert_eq!(out["remoteSync"], expected_sync);
        assert_eq!(outcome::result_exit(&out), 0);
        server.abort();
    }

    // 5. Scope / auth failures map to exits 4 and 5.
    for (status, code, expected_exit) in [
        (StatusCode::FORBIDDEN, "forbidden", 4),
        (StatusCode::CONFLICT, "auth_required", 5),
    ] {
        mock.read_reply = MockReadReply::Error(status, code);
        let (remote, server) = start_mock_server(mock.clone()).await;
        let err = notices(&remote, Some(MomentNoticesCommand::Read), false, None, None)
            .await
            .unwrap_err();
        assert_eq!(outcome::classify(&err).0, expected_exit);
        server.abort();
    }
}

#[tokio::test]
async fn moments_media_downloads_channels_video_and_cover_with_integrity_and_noclobber() {
    let mp4_bytes = b"\x00\x00\x00\x18ftypmp42channels-video-payload".to_vec();
    let cover_bytes = b"RIFF\x10\x00\x00\x00WEBPchannels-cover".to_vec();
    let mut mock = MockMomentsServer::default();
    mock.add_media("9001", 0, "full", "video/mp4", &mp4_bytes);
    mock.add_media("9001", 0, "thumb", "image/webp", &cover_bytes);
    mock.media.insert(
        ("9002".into(), 0, "full".into()),
        MockMediaReply::Bytes {
            content_type: "video/mp4".into(),
            body: mp4_bytes.clone(),
            etag_override: Some(
                "\"0000000000000000000000000000000000000000000000000000000000000000\"".into(),
            ),
        },
    );
    let content_calls = mock.content_calls.clone();
    let seen = mock.seen_content_requests.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. Full Channels video streams to MP4 file and verifies SHA-256 ETag.
    let clip = tmp.path().join("channels.mp4");
    let res = save_media(&remote, "9001", 0, false, clip.clone())
        .await
        .unwrap();
    assert_eq!(res["output"], json!(clip));
    assert_eq!(res["byteLength"], mp4_bytes.len());
    assert_eq!(res["mediaType"], "video/mp4");
    assert_eq!(outcome::result_exit(&res), 0);
    assert_eq!(std::fs::read(&clip).unwrap(), mp4_bytes);

    // 2. `--thumb` fetches cover image with `?variant=thumb`.
    let cover = tmp.path().join("cover.webp");
    let thumb_res = save_media(&remote, "9001", 0, true, cover.clone())
        .await
        .unwrap();
    assert_eq!(thumb_res["mediaType"], "image/webp");
    assert_eq!(std::fs::read(&cover).unwrap(), cover_bytes);
    {
        let reqs = seen.lock().unwrap();
        assert_eq!(reqs[0], ("9001".into(), 0, Some("full".into())));
        assert_eq!(reqs[1], ("9001".into(), 0, Some("thumb".into())));
    }

    // 3. Existing output fails fast with exit 2 without making any HTTP call.
    let before = content_calls.load(Ordering::SeqCst);
    let clobber = save_media(&remote, "9001", 0, false, clip)
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&clobber).0, 2);
    assert_eq!(content_calls.load(Ordering::SeqCst), before);

    // 4. Bad ETag digest fails integrity check without creating output or leaving tempfiles.
    let bad_dir = tmp.path().join("integrity");
    std::fs::create_dir(&bad_dir).unwrap();
    let bad_out = bad_dir.join("bad.mp4");
    assert!(save_media(&remote, "9002", 0, false, bad_out.clone())
        .await
        .is_err());
    assert!(!bad_out.exists());
    assert_eq!(std::fs::read_dir(&bad_dir).unwrap().count(), 0);

    server.abort();
}

#[tokio::test]
async fn moments_download_dry_run_reports_plan_without_downloading_or_writing() {
    let mut mock = MockMomentsServer::default();
    mock.add_moment(make_moment(
        "100",
        "wxid_alice",
        Some("Alice/Dev"),
        MomentKind::Images,
        vec![
            media_item(0, MomentMediaKind::Image, true),
            media_item(1, MomentMediaKind::Image, true),
        ],
        false,
    ));
    mock.add_moment(make_moment(
        "200",
        "wxid_bob",
        Some("Bob"),
        MomentKind::Channels,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.add_moment(make_moment(
        "300",
        "wxid_carol",
        None,
        MomentKind::Link,
        vec![media_item(0, MomentMediaKind::Image, false)],
        false,
    ));
    mock.add_moment(make_moment(
        "400",
        "wxid_dan",
        None,
        MomentKind::Images,
        vec![media_item(0, MomentMediaKind::Image, true)],
        true,
    ));
    mock.add_moment(make_moment(
        "500",
        "wxid_eve",
        None,
        MomentKind::Text,
        vec![],
        false,
    ));
    let content_calls = mock.content_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let unused = tmp.path().join("dry.zip");

    let mut args = dl_args(&["100", "200", "300", "400", "500"], Some(unused.clone()));
    args.dry_run = true;
    let dry = run_download(&remote, args).await.unwrap();
    assert_eq!(dry["packaging"], "zip");
    assert_eq!(dry["variant"], "full");
    assert_eq!(dry["summary"]["totalPosts"], 5);
    assert_eq!(dry["summary"]["totalItems"], 5);
    assert_eq!(dry["summary"]["includedItems"], 3);
    assert_eq!(dry["summary"]["skippedItems"], 2);
    assert_eq!(dry["summary"]["failedItems"], 0);
    assert_eq!(dry["summary"]["downloadedBytes"], 0);
    assert_eq!(dry["moments"][0]["folder"], "100-Alice-Dev");
    assert_eq!(
        dry["moments"][0]["items"][0]["archivePath"],
        "100-Alice-Dev/moment-100-0.jpg"
    );
    assert_eq!(
        dry["moments"][1]["items"][0]["archivePath"],
        "200-Bob/moment-200-0.mp4"
    );
    assert_eq!(dry["moments"][2]["items"][0]["state"], "unsupported");
    assert_eq!(
        dry["moments"][2]["items"][0]["reason"],
        "moment_media_full_not_offered"
    );
    assert!(dry["moments"][2]["items"][0]["archivePath"].is_null());
    assert_eq!(dry["moments"][3]["deleted"], true);
    assert_eq!(dry["moments"][3]["items"][0]["state"], "unavailable");
    assert_eq!(dry["moments"][3]["items"][0]["reason"], "moment_not_found");
    assert_eq!(outcome::result_exit(&dry), 0);
    assert!(!unused.exists());
    assert_eq!(content_calls.load(Ordering::SeqCst), 0);
    let human = output::details(&dry);
    assert!(human.contains("Total Posts: 5"), "{human}");

    server.abort();
}

#[tokio::test]
async fn moments_download_batch_images_video_and_channels_writes_zip_dir_and_noclobber() {
    let jpg = b"photo-jpeg-bytes".to_vec();
    let png = b"photo-png-bytes".to_vec();
    let vid = b"regular-moment-mp4".to_vec();
    let chan = b"channels-moment-mp4".to_vec();

    let mut mock = MockMomentsServer::default();
    mock.add_moment(make_moment(
        "101",
        "wxid_a",
        Some("Alice"),
        MomentKind::Images,
        vec![
            media_item(0, MomentMediaKind::Image, true),
            media_item(1, MomentMediaKind::Image, true),
        ],
        false,
    ));
    mock.add_moment(make_moment(
        "102",
        "wxid_b",
        None,
        MomentKind::Video,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.add_moment(make_moment(
        "103",
        "wxid_c",
        Some("Creator"),
        MomentKind::Channels,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.add_media("101", 0, "full", "image/jpeg", &jpg);
    mock.add_media("101", 1, "full", "image/png; charset=binary", &png);
    mock.add_media("102", 0, "full", "video/mp4", &vid);
    mock.add_media("103", 0, "full", "video/mp4", &chan);
    let post_gets = mock.post_get_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. Default ZIP archive groups posts into folders and deduplicates repeated IDs.
    let zip_dest = tmp.path().join("moments.zip");
    let res = run_download(
        &remote,
        dl_args(&["101", "102", "103", "101"], Some(zip_dest.clone())),
    )
    .await
    .unwrap();
    assert_eq!(res["state"], "ready");
    assert_eq!(res["packaging"], "zip");
    assert_eq!(res["output"], json!(zip_dest));
    assert_eq!(res["summary"]["totalPosts"], 3);
    assert_eq!(res["summary"]["includedItems"], 4);
    assert_eq!(
        res["summary"]["downloadedBytes"],
        (jpg.len() + png.len() + vid.len() + chan.len()) as u64
    );
    assert_eq!(outcome::result_exit(&res), 0);
    assert_eq!(post_gets.load(Ordering::SeqCst), 3);

    let extracted = tmp.path().join("unzipped");
    extract_zip_file_to_new_dir(&zip_dest, &extracted).unwrap();
    assert_eq!(
        std::fs::read(extracted.join("101-Alice/moment-101-0.jpg")).unwrap(),
        jpg
    );
    assert_eq!(
        std::fs::read(extracted.join("101-Alice/moment-101-1.png")).unwrap(),
        png
    );
    assert_eq!(
        std::fs::read(extracted.join("102-video/moment-102-0.mp4")).unwrap(),
        vid
    );
    assert_eq!(
        std::fs::read(extracted.join("103-Creator/moment-103-0.mp4")).unwrap(),
        chan
    );

    // 2. Existing output path is refused with exit 2.
    let clobber = run_download(&remote, dl_args(&["101"], Some(zip_dest)))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&clobber).0, 2);

    // 3. `--format dir` writes the same per-post directory tree directly.
    let dir_dest = tmp.path().join("moments-dir");
    let mut dir_args = dl_args(&["101", "102", "103"], Some(dir_dest.clone()));
    dir_args.format = "dir".into();
    let dir_res = run_download(&remote, dir_args).await.unwrap();
    assert_eq!(dir_res["state"], "ready");
    assert_eq!(outcome::result_exit(&dir_res), 0);
    assert_eq!(
        std::fs::read(dir_dest.join("101-Alice/moment-101-0.jpg")).unwrap(),
        jpg
    );
    assert_eq!(
        std::fs::read(dir_dest.join("101-Alice/moment-101-1.png")).unwrap(),
        png
    );
    assert_eq!(
        std::fs::read(dir_dest.join("102-video/moment-102-0.mp4")).unwrap(),
        vid
    );
    assert_eq!(
        std::fs::read(dir_dest.join("103-Creator/moment-103-0.mp4")).unwrap(),
        chan
    );

    server.abort();
}

#[tokio::test]
async fn moments_download_single_channels_post_supports_full_thumb_and_dir_format() {
    let mp4 = b"channels-full-mp4".to_vec();
    let cover = b"channels-cover-webp".to_vec();
    let mut mock = MockMomentsServer::default();
    mock.add_moment(make_moment(
        "9001",
        "wxid_c",
        Some("Creator"),
        MomentKind::Channels,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.add_media("9001", 0, "full", "video/mp4", &mp4);
    mock.add_media("9001", 0, "thumb", "image/webp", &cover);
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. Default full Channels video saves as raw single file.
    let raw_mp4 = tmp.path().join("clip.mp4");
    let full_res = run_download(&remote, dl_args(&["9001"], Some(raw_mp4.clone())))
        .await
        .unwrap();
    assert_eq!(full_res["state"], "ready");
    assert_eq!(full_res["packaging"], "single_file");
    assert_eq!(full_res["suggestedFilename"], "moment-9001-0.mp4");
    assert_eq!(outcome::result_exit(&full_res), 0);
    assert_eq!(std::fs::read(&raw_mp4).unwrap(), mp4);

    // 2. `--thumb` saves the Channels cover with resolved `.webp` extension.
    let cover_out = tmp.path().join("cover.webp");
    let mut thumb_args = dl_args(&["9001"], Some(cover_out.clone()));
    thumb_args.thumb = true;
    let thumb_res = run_download(&remote, thumb_args).await.unwrap();
    assert_eq!(thumb_res["state"], "ready");
    assert_eq!(thumb_res["variant"], "thumb");
    assert_eq!(thumb_res["suggestedFilename"], "moment-9001-0-thumb.webp");
    assert_eq!(outcome::result_exit(&thumb_res), 0);
    assert_eq!(std::fs::read(&cover_out).unwrap(), cover);

    // 3. `--format dir` on a single-item post writes into a new directory.
    let single_dir = tmp.path().join("single-out");
    let mut dir_args = dl_args(&["9001"], Some(single_dir.clone()));
    dir_args.format = "dir".into();
    let dir_res = run_download(&remote, dir_args).await.unwrap();
    assert_eq!(dir_res["state"], "ready");
    assert_eq!(
        std::fs::read(single_dir.join("moment-9001-0.mp4")).unwrap(),
        mp4
    );

    server.abort();
}

#[tokio::test]
async fn moments_download_partial_and_failed_exit_codes_match_favorites() {
    let ok_png = b"good-png-photo".to_vec();
    let card_cover = b"card-thumb-jpeg".to_vec();
    let mut mock = MockMomentsServer::default();
    mock.add_moment(make_moment(
        "201",
        "wxid_a",
        Some("Mixed"),
        MomentKind::Images,
        vec![
            media_item(0, MomentMediaKind::Image, true),
            media_item(1, MomentMediaKind::Image, true),
            media_item(2, MomentMediaKind::Image, true),
            media_item(3, MomentMediaKind::Video, true),
        ],
        false,
    ));
    mock.add_moment(make_moment(
        "202",
        "wxid_b",
        Some("Card"),
        MomentKind::Link,
        vec![media_item(0, MomentMediaKind::Image, false)],
        false,
    ));
    mock.add_moment(make_moment(
        "203",
        "wxid_c",
        None,
        MomentKind::Text,
        vec![],
        false,
    ));
    mock.add_moment(make_moment(
        "204",
        "wxid_d",
        None,
        MomentKind::Images,
        vec![],
        true,
    ));
    mock.add_media("201", 0, "full", "image/png", &ok_png);
    mock.add_media_error(
        "201",
        1,
        "full",
        StatusCode::NOT_FOUND,
        "moment_media_unavailable",
    );
    mock.add_media_error(
        "201",
        2,
        "full",
        StatusCode::BAD_GATEWAY,
        "moments_media_download_failed",
    );
    mock.add_media_error(
        "201",
        3,
        "full",
        StatusCode::BAD_GATEWAY,
        "moments_media_too_large",
    );
    mock.add_media("202", 0, "thumb", "image/jpeg", &card_cover);

    let content_calls = mock.content_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // 1. Partial batch saves the succeeded item, reports each failure, and exits 9.
    let partial_zip = tmp.path().join("partial.zip");
    let partial = run_download(&remote, dl_args(&["201", "202"], Some(partial_zip.clone())))
        .await
        .unwrap();
    assert_eq!(partial["state"], "partial");
    assert_eq!(outcome::result_exit(&partial), 9);
    assert_eq!(partial["summary"]["includedItems"], 1);
    assert_eq!(partial["summary"]["skippedItems"], 3);
    assert_eq!(partial["summary"]["failedItems"], 1);
    assert_eq!(partial["moments"][0]["items"][0]["state"], "ready");
    assert_eq!(partial["moments"][0]["items"][1]["state"], "unavailable");
    assert_eq!(
        partial["moments"][0]["items"][1]["reason"],
        "moment_media_unavailable"
    );
    assert_eq!(partial["moments"][0]["items"][2]["state"], "failed");
    assert_eq!(
        partial["moments"][0]["items"][2]["reason"],
        "moments_media_download_failed"
    );
    assert_eq!(partial["moments"][0]["items"][3]["state"], "unsupported");
    assert_eq!(
        partial["moments"][0]["items"][3]["reason"],
        "moments_media_too_large"
    );
    assert_eq!(partial["moments"][1]["items"][0]["state"], "unsupported");
    assert_eq!(
        partial["moments"][1]["items"][0]["reason"],
        "moment_media_full_not_offered"
    );
    // Only post 201's 4 items hit `/content`; post 202 (`full: false`) made 0 calls.
    assert_eq!(content_calls.load(Ordering::SeqCst), 4);
    let extracted = tmp.path().join("partial-out");
    extract_zip_file_to_new_dir(&partial_zip, &extracted).unwrap();
    assert_eq!(
        std::fs::read(extracted.join("201-Mixed/moment-201-0.png")).unwrap(),
        ok_png
    );
    let human = output::details(&partial);
    assert!(human.contains("State: partial"), "{human}");

    // 2. Cover-only share card without `--thumb` fails cleanly with exit 9 and writes nothing.
    let card_fail_out = tmp.path().join("card-fail.jpg");
    let card_fail = run_download(&remote, dl_args(&["202"], Some(card_fail_out.clone())))
        .await
        .unwrap();
    assert_eq!(card_fail["state"], "failed");
    assert_eq!(card_fail["reason"], "moment_media_full_not_offered");
    assert_eq!(outcome::result_exit(&card_fail), 9);
    assert!(!card_fail_out.exists());
    assert_eq!(content_calls.load(Ordering::SeqCst), 4);

    // 3. Same cover-only share card with `--thumb` succeeds with exit 0.
    let card_ok_out = tmp.path().join("card-cover.jpg");
    let mut thumb_args = dl_args(&["202"], Some(card_ok_out.clone()));
    thumb_args.thumb = true;
    let card_ok = run_download(&remote, thumb_args).await.unwrap();
    assert_eq!(card_ok["state"], "ready");
    assert_eq!(outcome::result_exit(&card_ok), 0);
    assert_eq!(std::fs::read(&card_ok_out).unwrap(), card_cover);

    // 4. Text-only post and deleted post write nothing and exit 9 with clear reasons.
    let text_out = tmp.path().join("text.zip");
    let text_res = run_download(&remote, dl_args(&["203"], Some(text_out.clone())))
        .await
        .unwrap();
    assert_eq!(text_res["state"], "failed");
    assert_eq!(text_res["reason"], "no_downloadable_items");
    assert_eq!(outcome::result_exit(&text_res), 9);
    assert!(!text_out.exists());

    let del_out = tmp.path().join("deleted.zip");
    let del_res = run_download(&remote, dl_args(&["204"], Some(del_out.clone())))
        .await
        .unwrap();
    assert_eq!(del_res["state"], "failed");
    assert_eq!(del_res["reason"], "moment_not_found");
    assert_eq!(outcome::result_exit(&del_res), 9);
    assert!(!del_out.exists());

    server.abort();
}

#[tokio::test]
async fn moments_download_aborts_immediately_on_auth_errors() {
    let mut mock = MockMomentsServer::default();
    mock.add_moment(make_moment(
        "301",
        "wxid_a",
        None,
        MomentKind::Images,
        vec![
            media_item(0, MomentMediaKind::Image, true),
            media_item(1, MomentMediaKind::Image, true),
        ],
        false,
    ));
    mock.add_media_error("301", 0, "full", StatusCode::CONFLICT, "auth_required");
    mock.add_media("301", 1, "full", "image/jpeg", b"never-reached");
    let content_calls = mock.content_calls.clone();
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("aborted.zip");

    let err = run_download(&remote, dl_args(&["301"], Some(out.clone())))
        .await
        .unwrap_err();
    assert_eq!(outcome::classify(&err).0, 5);
    assert_eq!(content_calls.load(Ordering::SeqCst), 1);
    assert!(!out.exists());

    server.abort();
}

#[tokio::test]
async fn moments_media_and_download_accept_streaming_etags_and_chunked_responses() {
    let mut mock = MockMomentsServer::default();
    let channels_bytes = b"\x00\x00\x00\x18ftypisom\x00\x00\x00\x00isommp41channels-stream";
    let chunked_bytes = b"\x00\x00\x00\x18ftypisom\x00\x00\x00\x00isommp41chunked-stream";
    mock.add_moment(make_moment(
        "401",
        "wxid_ch",
        Some("Creator"),
        MomentKind::Channels,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.media.insert(
        ("401".into(), 0, "full".into()),
        MockMediaReply::Bytes {
            content_type: "video/mp4".into(),
            body: channels_bytes.to_vec(),
            etag_override: Some(format!("\"channels-401-{}\"", channels_bytes.len())),
        },
    );
    mock.add_moment(make_moment(
        "402",
        "wxid_ch2",
        Some("Chunked"),
        MomentKind::Channels,
        vec![media_item(0, MomentMediaKind::Video, true)],
        false,
    ));
    mock.media.insert(
        ("402".into(), 0, "full".into()),
        MockMediaReply::Chunked {
            content_type: "video/mp4".into(),
            body: chunked_bytes.to_vec(),
            etag: "\"channels-402\"".into(),
        },
    );
    let (remote, server) = start_mock_server(mock).await;
    let tmp = tempfile::tempdir().unwrap();

    // `wx moments media` succeeds with non-SHA-256 Channels ETag + Content-Length.
    let single_out = tmp.path().join("channels-401.mp4");
    save_media(&remote, "401", 0, false, single_out.clone())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&single_out).unwrap(), channels_bytes);

    // `wx moments download` succeeds on chunked response with no Content-Length and opaque ETag.
    let chunked_out = tmp.path().join("channels-402.mp4");
    let dl_res = run_download(&remote, dl_args(&["402"], Some(chunked_out.clone())))
        .await
        .unwrap();
    assert_eq!(dl_res["state"], "ready");
    assert_eq!(outcome::result_exit(&dl_res), 0);
    assert_eq!(std::fs::read(&chunked_out).unwrap(), chunked_bytes);

    server.abort();
}

#[tokio::test]
async fn moments_status_and_feed_read_cli_commands_work_and_validate_up_to() {
    let cli_status = Cli::try_parse_from(["wx", "moments", "status"]).unwrap();
    assert!(matches!(
        cli_status.command,
        Command::Moments {
            command: MomentsCommand::Status
        }
    ));
    let cli_read = Cli::try_parse_from(["wx", "moments", "read", "--up-to", "1790000500"]).unwrap();
    assert!(matches!(
        cli_read.command,
        Command::Moments {
            command: MomentsCommand::Read {
                up_to: Some(1_790_000_500)
            }
        }
    ));

    let mock = MockMomentsServer {
        feed_status_reply: MomentsStatus {
            feed: Some(MomentFeedIndicator {
                has_unread: true,
                latest_moment_id: "15078812808890716707".into(),
                author: "wxid_friend".into(),
                created_at: 1_790_000_500,
                last_read_at: None,
            }),
            unread_notice_count: 2,
        },
        feed_read_reply: MomentFeedRead {
            cleared: true,
            up_to: Some(1_790_000_500),
            remote_sync: MomentFeedReadSyncState::NotSupported,
        },
        ..MockMomentsServer::default()
    };
    let bodies = mock.seen_feed_read_bodies.clone();
    let (remote, server) = start_mock_server(mock).await;

    let status_out = moments_cli::status(&remote).await.unwrap();
    assert_eq!(status_out["unreadNoticeCount"], 2);
    assert_eq!(status_out["feed"]["hasUnread"], true);
    assert_eq!(status_out["feed"]["latestMomentId"], "15078812808890716707");

    let read_out = moments_cli::read_feed(&remote, None).await.unwrap();
    assert_eq!(read_out["cleared"], true);
    assert_eq!(read_out["remoteSync"], "not_supported");

    let _ = moments_cli::read_feed(&remote, Some(1_790_000_500))
        .await
        .unwrap();
    {
        let seen = bodies.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&seen[1]).unwrap(),
            json!({"upTo": 1_790_000_500})
        );
    }

    for bad in [0, 0x7fff_ffff, 4_000_000_000] {
        let err = moments_cli::read_feed(&remote, Some(bad))
            .await
            .unwrap_err();
        assert_eq!(outcome::classify(&err).0, 2);
    }

    server.abort();
}
