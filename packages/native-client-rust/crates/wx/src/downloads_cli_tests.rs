use super::*;
use crate::{Cli, Command, MessageCommand};
use axum::{
    extract::{Path as AxumPath, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use clap::Parser;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use wechat_core::{
    downloads::zip_stream::{dos_datetime, ZipArchiveStream, ZipEntryData, ZipEntrySpec},
    DownloadBundleState, DownloadItemKind, DownloadItemState, DownloadOriginalUpgrade,
    DownloadPackaging, DownloadQuality, DownloadVariant, MessageDownload, MessageDownloadItem,
    MessageDownloadPreview, MessageDownloadSummary,
};

#[derive(Clone)]
struct MockServerState {
    preview: MessageDownloadPreview,
    bundle: MessageDownload,
    content: Vec<u8>,
    content_type: String,
    delete_count: Arc<AtomicUsize>,
}

async fn start_mock_server(state: MockServerState) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/v1/accounts/{a}/downloads/preview",
            post(|State(s): State<MockServerState>| async move { Json(s.preview) }),
        )
        .route(
            "/v1/accounts/{a}/downloads",
            post(|State(s): State<MockServerState>| async move {
                (StatusCode::ACCEPTED, Json(s.bundle))
            }),
        )
        .route(
            "/v1/accounts/{a}/downloads/{id}",
            get(|State(s): State<MockServerState>| async move { Json(s.bundle) }).delete(
                |State(s): State<MockServerState>,
                 AxumPath((_a, _id)): AxumPath<(String, String)>| async move {
                    s.delete_count.fetch_add(1, Ordering::SeqCst);
                    let mut cancelled = s.bundle;
                    cancelled.state = DownloadBundleState::Cancelled;
                    Json(cancelled)
                },
            ),
        )
        .route(
            "/v1/accounts/{a}/downloads/{id}/content",
            get(|State(s): State<MockServerState>| async move {
                (
                    [
                        (header::CONTENT_TYPE, s.content_type),
                        (header::CONTENT_LENGTH, s.content.len().to_string()),
                    ],
                    s.content,
                )
                    .into_response()
            }),
        )
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/"), handle)
}

fn sample_zip_bytes() -> Vec<u8> {
    use std::io::Read;
    let body = b"hello from zip".to_vec();
    let spec = ZipEntrySpec {
        name: "messages.txt".into(),
        mtime: dos_datetime(1_700_000_000),
        data: ZipEntryData::Memory(body),
    };
    let mut stream = ZipArchiveStream::new(vec![spec]).unwrap();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).unwrap();
    out
}

fn mock_bundle(packaging: DownloadPackaging, filename: &str, bytes: usize) -> MessageDownload {
    MessageDownload {
        id: "dl_test_1".into(),
        account_id: "one".into(),
        state: DownloadBundleState::Ready,
        packaging,
        quality: DownloadQuality::Original,
        suggested_filename: filename.into(),
        content_bytes: Some(bytes as u64),
        content_type: Some(if packaging == DownloadPackaging::Zip {
            "application/zip".into()
        } else {
            "text/plain; charset=utf-8".into()
        }),
        completed_bytes: bytes as u64,
        total_bytes: Some(bytes as u64),
        summary: MessageDownloadSummary {
            total_items: 1,
            included_items: 1,
            skipped_items: 0,
            failed_items: 0,
            fallback_items: 0,
            cached_bytes: bytes as u64,
            fetch_bytes: 0,
            unknown_size_count: 0,
            fetch_count: 0,
        },
        items: vec![MessageDownloadItem {
            message_id: "m1".into(),
            kind: DownloadItemKind::Text,
            archive_path: Some("messages.txt".into()),
            requested_variant: DownloadVariant::Text,
            resolved_variant: Some(DownloadVariant::Text),
            fallback_reason: None,
            state: DownloadItemState::Ready,
            estimated_bytes: Some(bytes as u64),
            size_known: true,
            actual_bytes: Some(bytes as u64),
            completed_bytes: bytes as u64,
            asset_id: None,
            job_id: None,
            reason: None,
        }],
        reason: None,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        expires_at: "2026-01-01T00:30:00Z".into(),
    }
}

#[test]
fn clap_parses_download_and_downloads_subcommands() {
    let parsed = Cli::try_parse_from([
        "wx",
        "messages",
        "download",
        "m1",
        "m2",
        "--standard",
        "--cached-only",
        "--format",
        "dir",
        "--from",
        "peer_1",
        "--output",
        "out-dir",
    ])
    .unwrap();
    match parsed.command {
        Command::Messages {
            command: MessageCommand::Download(args),
        } => {
            assert_eq!(args.message_ids, vec!["m1", "m2"]);
            assert!(args.standard);
            assert!(args.cached_only);
            assert_eq!(args.format, "dir");
            assert_eq!(args.from.as_deref(), Some("peer_1"));
            assert_eq!(args.output, Some(PathBuf::from("out-dir")));
        }
        _ => panic!("expected messages download"),
    }

    let parsed_get =
        Cli::try_parse_from(["wx", "messages", "downloads", "cancel", "dl_9"]).unwrap();
    match parsed_get.command {
        Command::Messages {
            command:
                MessageCommand::Downloads {
                    command: DownloadsAction::Cancel { id },
                },
        } => assert_eq!(id, "dl_9"),
        _ => panic!("expected messages downloads cancel"),
    }
}

#[tokio::test]
async fn run_download_handles_dry_run_zip_dir_extract_no_clobber_and_cleanup() {
    let zip_bytes = sample_zip_bytes();
    let delete_count = Arc::new(AtomicUsize::new(0));
    let bundle = mock_bundle(DownloadPackaging::Zip, "wechat-chat.zip", zip_bytes.len());
    let preview = MessageDownloadPreview {
        suggested_filename: "wechat-chat.zip".into(),
        packaging: DownloadPackaging::Zip,
        quality: DownloadQuality::Original,
        includes_text_file: true,
        summary: bundle.summary.clone(),
        original_upgrade: DownloadOriginalUpgrade {
            upgradable_count: 0,
            additional_bytes: 0,
            unknown_size_count: 0,
        },
        items: bundle.items.clone(),
    };
    let (base, server) = start_mock_server(MockServerState {
        preview,
        bundle,
        content: zip_bytes.clone(),
        content_type: "application/zip".into(),
        delete_count: delete_count.clone(),
    })
    .await;

    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&base).unwrap(),
        "test-token",
        Some("one".into()),
    );
    let tmp = tempfile::tempdir().unwrap();

    // --dry-run hits preview and creates no files or DELETE calls.
    let dry = run_download(
        &remote,
        DownloadArgs {
            message_ids: vec!["m1".into()],
            from: None,
            standard: false,
            cached_only: false,
            dry_run: true,
            format: "zip".into(),
            output: Some(tmp.path().join("unused.zip")),
            detach: false,
            wait: 10,
        },
    )
    .await
    .unwrap();
    assert_eq!(dry["packaging"], "zip");
    assert!(!tmp.path().join("unused.zip").exists());
    assert_eq!(delete_count.load(Ordering::SeqCst), 0);

    // Save ZIP and verify no-clobber + daemon cleanup DELETE.
    let zip_dest = tmp.path().join("saved.zip");
    let saved = run_download(
        &remote,
        DownloadArgs {
            message_ids: vec!["m1".into()],
            from: None,
            standard: false,
            cached_only: false,
            dry_run: false,
            format: "zip".into(),
            output: Some(zip_dest.clone()),
            detach: false,
            wait: 10,
        },
    )
    .await
    .unwrap();
    assert_eq!(saved["output"], json!(zip_dest));
    assert_eq!(std::fs::read(&zip_dest).unwrap(), zip_bytes);
    assert_eq!(delete_count.load(Ordering::SeqCst), 1);

    // Refuses to overwrite existing path.
    assert!(run_download(
        &remote,
        DownloadArgs {
            message_ids: vec!["m1".into()],
            from: None,
            standard: false,
            cached_only: false,
            dry_run: false,
            format: "zip".into(),
            output: Some(zip_dest),
            detach: false,
            wait: 10,
        },
    )
    .await
    .is_err());

    // --format dir extracts cleanly into a new directory.
    let dir_dest = tmp.path().join("extracted-dir");
    run_downloads_action(
        &remote,
        DownloadsAction::Save {
            id: "dl_test_1".into(),
            output: Some(dir_dest.clone()),
            format: "dir".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir_dest.join("messages.txt")).unwrap(),
        "hello from zip"
    );
    assert_eq!(delete_count.load(Ordering::SeqCst), 2);

    server.abort();
}

#[tokio::test]
async fn run_download_marks_wait_expired_and_exits_7_without_writing_file() {
    let mut preparing = mock_bundle(DownloadPackaging::Zip, "slow.zip", 1024);
    preparing.state = DownloadBundleState::Preparing;
    preparing.content_bytes = None;
    preparing.content_type = None;
    let preview = MessageDownloadPreview {
        suggested_filename: "slow.zip".into(),
        packaging: DownloadPackaging::Zip,
        quality: DownloadQuality::Original,
        includes_text_file: false,
        summary: preparing.summary.clone(),
        original_upgrade: DownloadOriginalUpgrade {
            upgradable_count: 0,
            additional_bytes: 0,
            unknown_size_count: 0,
        },
        items: preparing.items.clone(),
    };
    let delete_count = Arc::new(AtomicUsize::new(0));
    let (base, server) = start_mock_server(MockServerState {
        preview,
        bundle: preparing,
        content: Vec::new(),
        content_type: "application/zip".into(),
        delete_count: delete_count.clone(),
    })
    .await;

    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&base).unwrap(),
        "test-token",
        Some("one".into()),
    );
    let tmp = tempfile::tempdir().unwrap();
    let out_path = tmp.path().join("never-written.zip");

    let expired = run_download(
        &remote,
        DownloadArgs {
            message_ids: vec!["m1".into()],
            from: None,
            standard: false,
            cached_only: false,
            dry_run: false,
            format: "zip".into(),
            output: Some(out_path.clone()),
            detach: false,
            wait: 1,
        },
    )
    .await
    .unwrap();
    assert_eq!(expired["state"], "preparing");
    assert_eq!(expired["clientWaitExpired"], true);
    assert_eq!(crate::outcome::result_exit(&expired), 7);
    assert!(!out_path.exists());
    assert_eq!(delete_count.load(Ordering::SeqCst), 0);

    // --wait 0 without --detach also marks wait expired instead of exiting 0 with no file.
    let zero_wait = run_download(
        &remote,
        DownloadArgs {
            message_ids: vec!["m1".into()],
            from: None,
            standard: false,
            cached_only: false,
            dry_run: false,
            format: "zip".into(),
            output: Some(out_path.clone()),
            detach: false,
            wait: 0,
        },
    )
    .await
    .unwrap();
    assert_eq!(zero_wait["clientWaitExpired"], true);
    assert_eq!(crate::outcome::result_exit(&zero_wait), 7);
    assert!(!out_path.exists());

    server.abort();
}
