use super::*;

fn result(outcome: &str) -> Value {
    json!({"id": 5, "outcome": outcome, "serviceCode": null, "profileError": null})
}

#[test]
fn removal_stops_at_a_favorite_wechat_did_not_remove() {
    assert_eq!(removal_exit(&result("applied")).unwrap(), None);
    assert_eq!(removal_exit(&result("refused")).unwrap(), Some(9));
    assert_eq!(removal_exit(&result("unconfirmed")).unwrap(), Some(8));
    assert!(removal_exit(&json!({"id": 5})).is_err());
}

#[test]
fn a_tag_change_exits_with_its_most_serious_tag_outcome() {
    let tags = |outcomes: &[&str]| {
        json!({
            "id": 7,
            "profileError": null,
            "tags": outcomes.iter().map(|outcome| json!({
                "id": 3, "name": "Work", "action": "add", "outcome": outcome,
            })).collect::<Vec<_>>(),
        })
    };
    assert_eq!(tags_exit(&tags(&["applied", "applied"])).unwrap(), None);
    assert_eq!(
        tags_exit(&tags(&["applied", "unconfirmed"])).unwrap(),
        Some(8)
    );
    assert_eq!(
        tags_exit(&tags(&["unconfirmed", "refused"])).unwrap(),
        Some(9)
    );
    assert!(tags_exit(&json!({"id": 7})).is_err());
}

#[test]
fn an_add_exits_with_its_outcome() {
    let add = |outcome: &str| json!({"id": null, "outcome": outcome, "serviceCode": null, "favorite": null, "profileError": null});
    assert_eq!(add_exit(&add("applied")).unwrap(), None);
    assert_eq!(add_exit(&add("refused")).unwrap(), Some(9));
    assert_eq!(add_exit(&add("unconfirmed")).unwrap(), Some(8));
    assert!(add_exit(&json!({"id": 5})).is_err());
}

#[test]
fn a_failed_removal_names_earlier_favorites_only_when_there_are_some() {
    let first = after_earlier(anyhow::anyhow!("daemon request failed"), 5, &[]);
    assert_eq!(format!("{first:#}"), "daemon request failed");
    let later = after_earlier(
        anyhow::anyhow!("daemon request failed"),
        6,
        &[result("applied")],
    );
    assert!(format!("{later:#}").starts_with("favorites before 6 were handled: [{"));
}

#[test]
fn add_note_preserves_flag_order_and_conflicts_with_message_and_text() {
    let cli = Cli::try_parse_from([
        "wx",
        "favorites",
        "add",
        "--note",
        "intro",
        "--image",
        "a.jpg",
        "--note",
        "middle",
        "--video",
        "b.mp4",
        "--from-message",
        "msg-9",
        "--file",
        "c.pdf",
    ])
    .unwrap();
    match cli.command {
        crate::Command::Favorites {
            command:
                FavoriteCommand::Add {
                    message_id,
                    text,
                    note_args,
                },
        } => {
            assert_eq!(message_id, None);
            assert_eq!(text, None);
            assert_eq!(
                note_args.blocks,
                vec![
                    NoteBlockArg::Text("intro".into()),
                    NoteBlockArg::Image(PathBuf::from("a.jpg")),
                    NoteBlockArg::Text("middle".into()),
                    NoteBlockArg::Video(PathBuf::from("b.mp4")),
                    NoteBlockArg::Message("msg-9".into()),
                    NoteBlockArg::File(PathBuf::from("c.pdf")),
                ]
            );
        }
        _ => panic!("expected favorites add"),
    }

    for argv in [
        ["wx", "favorites", "add"].as_slice(),
        ["wx", "favorites", "add", "msg-1", "--image", "a.jpg"].as_slice(),
        ["wx", "favorites", "add", "--text", "hi", "--file", "a.pdf"].as_slice(),
        [
            "wx",
            "favorites",
            "add",
            "--text",
            "hi",
            "--from-message",
            "m1",
        ]
        .as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(argv).is_err(),
            "expected parse error for {argv:?}"
        );
    }
}

#[test]
fn set_note_parses_ordered_blocks_and_conflicts_with_tag_flags() {
    let cli = Cli::try_parse_from([
        "wx",
        "favorites",
        "set",
        "7",
        "--keep",
        "data-1",
        "--note",
        "line 1\nline 2",
        "--image",
        "new.jpg",
    ])
    .unwrap();
    match cli.command {
        crate::Command::Favorites {
            command:
                FavoriteCommand::Set {
                    id,
                    note_args,
                    add_tags,
                    remove_tags,
                    starred: None,
                },
        } => {
            assert_eq!(id, 7);
            assert_eq!(
                note_args.blocks,
                vec![
                    NoteBlockArg::Existing("data-1".into()),
                    NoteBlockArg::Text("line 1\nline 2".into()),
                    NoteBlockArg::Image(PathBuf::from("new.jpg")),
                ]
            );
            assert!(add_tags.is_empty());
            assert!(remove_tags.is_empty());
        }
        _ => panic!("expected favorites set"),
    }

    for argv in [
        [
            "wx",
            "favorites",
            "set",
            "7",
            "--note",
            "x",
            "--add-tag",
            "Work",
        ]
        .as_slice(),
        [
            "wx",
            "favorites",
            "set",
            "7",
            "--note",
            "x",
            "--remove-tag",
            "Work",
        ]
        .as_slice(),
        [
            "wx",
            "favorites",
            "set",
            "7",
            "--keep",
            "d1",
            "--add-tag",
            "Work",
        ]
        .as_slice(),
        [
            "wx",
            "favorites",
            "set",
            "7",
            "--image",
            "a.jpg",
            "--remove-tag",
            "Work",
        ]
        .as_slice(),
    ] {
        assert!(
            Cli::try_parse_from(argv).is_err(),
            "expected conflict for {argv:?}"
        );
    }
}

#[tokio::test]
async fn set_note_calls_put_note_route_and_sets_outcome_exit_codes() {
    use axum::{extract::State, routing::put, Json, Router};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct MockState {
        seen: Arc<Mutex<Vec<Value>>>,
        outcome: Arc<Mutex<&'static str>>,
    }

    let state = MockState {
        seen: Arc::new(Mutex::new(vec![])),
        outcome: Arc::new(Mutex::new("applied")),
    };
    let app = Router::new()
        .route(
            "/v1/accounts/one/favorites/7/note",
            put(
                |State(state): State<MockState>, Json(body): Json<Value>| async move {
                    state.seen.lock().unwrap().push(body);
                    let status = *state.outcome.lock().unwrap();
                    let copy_id = (status == "conflict_copy").then_some(42);
                    Json(json!({
                        "id": 7,
                        "outcome": status,
                        "conflictCopyId": copy_id,
                        "serviceCode": null,
                        "profileError": null
                    }))
                },
            ),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );

    for (status, expected_exit) in [
        ("applied", 0),
        ("conflict_copy", 0),
        ("refused", 9),
        ("unconfirmed", 8),
    ] {
        *state.outcome.lock().unwrap() = status;
        outcome::set_exit(0);
        let value = run(
            &remote,
            FavoriteCommand::Set {
                id: 7,
                note_args: SetNoteArgs {
                    blocks: vec![NoteBlockArg::Text(format!("body-{status}"))],
                },
                add_tags: vec![],
                remove_tags: vec![],
                starred: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(value["outcome"], status);
        assert_eq!(outcome::exit(), expected_exit);
        if status == "conflict_copy" {
            assert_eq!(value["conflictCopyId"], 42);
        }
    }
    outcome::set_exit(0);
    assert_eq!(
        *state.seen.lock().unwrap(),
        vec![
            json!({ "text": "body-applied" }),
            json!({ "text": "body-conflict_copy" }),
            json!({ "text": "body-refused" }),
            json!({ "text": "body-unconfirmed" }),
        ]
    );
    server.abort();
}

#[tokio::test]
async fn add_media_note_stages_uploads_sends_blocks_and_releases_uploads() {
    use axum::{
        extract::{Path as AxumPath, State},
        routing::{delete, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockState {
        posted: Arc<Mutex<Vec<Value>>>,
        released: Arc<Mutex<Vec<String>>>,
    }

    let state = MockState::default();
    let app = Router::new()
        .route(
            "/v1/accounts/one/uploads",
            post(|_body: axum::body::Bytes| async {
                Json(json!({
                    "id": "up-1",
                    "name": "doc.bin",
                    "mediaType": "application/octet-stream",
                    "byteLength": 5,
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "createdAt": "2026-12-09T00:00:00Z"
                }))
            }),
        )
        .route(
            "/v1/accounts/one/uploads/{id}",
            delete(
                |State(state): State<MockState>, AxumPath(id): AxumPath<String>| async move {
                    state.released.lock().unwrap().push(id);
                    Json(json!({ "id": "up-1", "released": true }))
                },
            ),
        )
        .route(
            "/v1/accounts/one/favorites",
            post(
                |State(state): State<MockState>, Json(body): Json<Value>| async move {
                    state.posted.lock().unwrap().push(body);
                    Json(json!({
                        "id": 11,
                        "outcome": "applied",
                        "serviceCode": null,
                        "favorite": null,
                        "profileError": null
                    }))
                },
            ),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("doc.bin");
    std::fs::write(&file_path, b"hello").unwrap();

    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );
    let value = run(
        &remote,
        FavoriteCommand::Add {
            message_id: None,
            text: None,
            note_args: AddNoteArgs {
                note_json: None,
                blocks: vec![
                    NoteBlockArg::Text("hello".into()),
                    NoteBlockArg::File(file_path),
                    NoteBlockArg::Message("msg-1".into()),
                ],
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(value["id"], 11);
    assert_eq!(
        *state.posted.lock().unwrap(),
        vec![json!({
            "note": {
                "blocks": [
                    { "kind": "text", "text": "hello" },
                    { "kind": "file", "sourceId": "up-1" },
                    { "kind": "message", "messageId": "msg-1" }
                ]
            }
        })]
    );
    assert_eq!(*state.released.lock().unwrap(), vec!["up-1".to_string()]);
    server.abort();
}

#[tokio::test]
async fn multiple_note_flags_without_media_join_with_newline_into_text_payload() {
    use axum::{
        extract::State,
        routing::{post, put},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockState {
        posted: Arc<Mutex<Vec<Value>>>,
        put_bodies: Arc<Mutex<Vec<Value>>>,
    }

    let state = MockState::default();
    let app = Router::new()
        .route(
            "/v1/accounts/one/favorites",
            post(
                |State(state): State<MockState>, Json(body): Json<Value>| async move {
                    state.posted.lock().unwrap().push(body);
                    Json(json!({
                        "id": 12,
                        "outcome": "applied",
                        "serviceCode": null,
                        "favorite": null,
                        "profileError": null
                    }))
                },
            ),
        )
        .route(
            "/v1/accounts/one/favorites/7/note",
            put(
                |State(state): State<MockState>, Json(body): Json<Value>| async move {
                    state.put_bodies.lock().unwrap().push(body);
                    Json(json!({
                        "id": 7,
                        "outcome": "applied",
                        "conflictCopyId": null,
                        "serviceCode": null,
                        "profileError": null
                    }))
                },
            ),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );

    let set_cli =
        Cli::try_parse_from(["wx", "favorites", "set", "7", "--note", "A", "--note", "B"]).unwrap();
    let crate::Command::Favorites { command: set_cmd } = set_cli.command else {
        panic!("expected favorites set");
    };
    run(&remote, set_cmd).await.unwrap();
    assert_eq!(
        *state.put_bodies.lock().unwrap(),
        vec![json!({ "text": "A\nB" })]
    );

    let add_cli =
        Cli::try_parse_from(["wx", "favorites", "add", "--note", "A", "--note", "B"]).unwrap();
    let crate::Command::Favorites { command: add_cmd } = add_cli.command else {
        panic!("expected favorites add");
    };
    run(&remote, add_cmd).await.unwrap();
    assert_eq!(
        *state.posted.lock().unwrap(),
        vec![json!({ "note": { "text": "A\nB" } })]
    );
    server.abort();
}

#[derive(Clone, Default)]
struct UploadMockState {
    next_upload: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fail_upload_on: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fail_post: std::sync::Arc<std::sync::atomic::AtomicBool>,
    fail_put: std::sync::Arc<std::sync::atomic::AtomicBool>,
    posted: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    put_bodies: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    released: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

async fn spawn_upload_mock() -> (UploadMockState, Remote, tokio::task::JoinHandle<()>) {
    use axum::{
        extract::{Path as AxumPath, State},
        http::StatusCode,
        routing::{delete, post, put},
        Json, Router,
    };
    use std::sync::atomic::Ordering;

    let state = UploadMockState::default();
    let app = Router::new()
        .route(
            "/v1/accounts/one/uploads",
            post(|State(state): State<UploadMockState>, _body: axum::body::Bytes| async move {
                let n = state.next_upload.fetch_add(1, Ordering::SeqCst) + 1;
                if state.fail_upload_on.load(Ordering::SeqCst) == n {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": "upload_failed" })),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "id": format!("up-{n}"),
                        "name": "doc.bin",
                        "mediaType": "application/octet-stream",
                        "byteLength": 5,
                        "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "createdAt": "2026-12-09T00:00:00Z"
                    })),
                )
            }),
        )
        .route(
            "/v1/accounts/one/uploads/{id}",
            delete(
                |State(state): State<UploadMockState>, AxumPath(id): AxumPath<String>| async move {
                    state.released.lock().unwrap().push(id.clone());
                    Json(json!({ "id": id, "released": true }))
                },
            ),
        )
        .route(
            "/v1/accounts/one/favorites",
            post(
                |State(state): State<UploadMockState>, Json(body): Json<Value>| async move {
                    state.posted.lock().unwrap().push(body);
                    if state.fail_post.load(Ordering::SeqCst) {
                        return (
                            StatusCode::BAD_GATEWAY,
                            Json(json!({ "error": "favorite_media_upload_failed" })),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": 11,
                            "outcome": "applied",
                            "serviceCode": null,
                            "favorite": null,
                            "profileError": null
                        })),
                    )
                },
            ),
        )
        .route(
            "/v1/accounts/one/favorites/7/note",
            put(
                |State(state): State<UploadMockState>, Json(body): Json<Value>| async move {
                    state.put_bodies.lock().unwrap().push(body);
                    if state.fail_put.load(Ordering::SeqCst) {
                        return (
                            StatusCode::CONFLICT,
                            Json(json!({ "error": "favorite_details_incomplete" })),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": 7,
                            "outcome": "applied",
                            "conflictCopyId": null,
                            "serviceCode": null,
                            "profileError": null
                        })),
                    )
                },
            ),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );
    (state, remote, server)
}

#[tokio::test]
async fn add_media_note_releases_staged_uploads_on_staging_and_post_failures() {
    use std::sync::atomic::Ordering;

    let (state, remote, server) = spawn_upload_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.bin");
    let file_b = dir.path().join("b.bin");
    std::fs::write(&file_a, b"alpha").unwrap();
    std::fs::write(&file_b, b"bravo").unwrap();

    // 1. Failed staging on the second upload releases the first upload and sends no POST.
    state.fail_upload_on.store(2, Ordering::SeqCst);
    assert!(run(
        &remote,
        FavoriteCommand::Add {
            message_id: None,
            text: None,
            note_args: AddNoteArgs {
                note_json: None,
                blocks: vec![
                    NoteBlockArg::File(file_a.clone()),
                    NoteBlockArg::File(file_b),
                ],
            },
        },
    )
    .await
    .is_err());
    assert!(state.posted.lock().unwrap().is_empty());
    assert_eq!(*state.released.lock().unwrap(), vec!["up-1".to_string()]);
    state.fail_upload_on.store(0, Ordering::SeqCst);
    state.released.lock().unwrap().clear();

    // 2. Failed POST /favorites releases staged uploads.
    state.fail_post.store(true, Ordering::SeqCst);
    assert!(run(
        &remote,
        FavoriteCommand::Add {
            message_id: None,
            text: None,
            note_args: AddNoteArgs {
                note_json: None,
                blocks: vec![NoteBlockArg::File(file_a)],
            },
        },
    )
    .await
    .is_err());
    assert_eq!(*state.released.lock().unwrap(), vec!["up-3".to_string()]);

    server.abort();
}

#[tokio::test]
async fn set_media_note_releases_staged_uploads_on_success_put_failure_and_staging_failure() {
    use std::sync::atomic::Ordering;

    let (state, remote, server) = spawn_upload_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.bin");
    std::fs::write(&file_a, b"alpha").unwrap();

    // 1. `set` with media stages and releases uploads on success.
    let ok = run(
        &remote,
        FavoriteCommand::Set {
            id: 7,
            note_args: SetNoteArgs {
                blocks: vec![
                    NoteBlockArg::Existing("data-1".into()),
                    NoteBlockArg::File(file_a.clone()),
                ],
            },
            add_tags: vec![],
            remove_tags: vec![],
            starred: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(ok["outcome"], "applied");
    assert_eq!(
        *state.put_bodies.lock().unwrap(),
        vec![json!({
            "blocks": [
                { "kind": "existing", "dataId": "data-1" },
                { "kind": "file", "sourceId": "up-1" }
            ]
        })]
    );
    assert_eq!(*state.released.lock().unwrap(), vec!["up-1".to_string()]);
    state.released.lock().unwrap().clear();

    // 2. `set` releases staged uploads when PUT fails.
    state.fail_put.store(true, Ordering::SeqCst);
    assert!(run(
        &remote,
        FavoriteCommand::Set {
            id: 7,
            note_args: SetNoteArgs {
                blocks: vec![NoteBlockArg::File(file_a.clone())],
            },
            add_tags: vec![],
            remove_tags: vec![],
            starred: None,
        },
    )
    .await
    .is_err());
    assert_eq!(*state.released.lock().unwrap(), vec!["up-2".to_string()]);
    state.fail_put.store(false, Ordering::SeqCst);
    state.released.lock().unwrap().clear();

    // 3. `set` releases earlier uploads when a later staging POST fails.
    state.fail_upload_on.store(4, Ordering::SeqCst);
    assert!(run(
        &remote,
        FavoriteCommand::Set {
            id: 7,
            note_args: SetNoteArgs {
                blocks: vec![
                    NoteBlockArg::File(file_a.clone()),
                    NoteBlockArg::File(file_a)
                ],
            },
            add_tags: vec![],
            remove_tags: vec![],
            starred: None,
        },
    )
    .await
    .is_err());
    assert_eq!(*state.released.lock().unwrap(), vec!["up-3".to_string()]);

    server.abort();
}

#[tokio::test]
async fn note_refuses_files_over_200_mib_before_staging_any_upload() {
    use std::sync::atomic::Ordering;

    let (state, remote, server) = spawn_upload_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let small = dir.path().join("small.bin");
    std::fs::write(&small, b"tiny").unwrap();
    let oversize = dir.path().join("oversize.bin");
    std::fs::File::create(&oversize)
        .unwrap()
        .set_len(wechat_core::FAVORITE_NOTE_FILE_SIZE_LIMIT + 1)
        .unwrap();

    // `add` with a valid file followed by a > 200 MiB sparse file must fail
    // before sending any `POST /uploads` or `POST /favorites`.
    let add_err = run(
        &remote,
        FavoriteCommand::Add {
            message_id: None,
            text: None,
            note_args: AddNoteArgs {
                note_json: None,
                blocks: vec![
                    NoteBlockArg::File(small.clone()),
                    NoteBlockArg::File(oversize.clone()),
                ],
            },
        },
    )
    .await
    .unwrap_err();
    assert!(format!("{add_err:#}").contains("200 MiB"), "{add_err:#}");
    assert_eq!(state.next_upload.load(Ordering::SeqCst), 0);
    assert!(state.posted.lock().unwrap().is_empty());

    // `set` with a valid file followed by a > 200 MiB sparse file also refuses
    // before any `POST /uploads` or `PUT /favorites/{id}/note`.
    let set_err = run(
        &remote,
        FavoriteCommand::Set {
            id: 7,
            note_args: SetNoteArgs {
                blocks: vec![
                    NoteBlockArg::File(small.clone()),
                    NoteBlockArg::Video(oversize),
                ],
            },
            add_tags: vec![],
            remove_tags: vec![],
            starred: None,
        },
    )
    .await
    .unwrap_err();
    assert!(format!("{set_err:#}").contains("200 MiB"), "{set_err:#}");
    assert_eq!(state.next_upload.load(Ordering::SeqCst), 0);
    assert!(state.put_bodies.lock().unwrap().is_empty());

    // A missing later file also refuses before staging an earlier valid file.
    let missing = dir.path().join("does-not-exist.bin");
    assert!(run(
        &remote,
        FavoriteCommand::Set {
            id: 7,
            note_args: SetNoteArgs {
                blocks: vec![NoteBlockArg::File(small), NoteBlockArg::File(missing)],
            },
            add_tags: vec![],
            remove_tags: vec![],
            starred: None,
        },
    )
    .await
    .is_err());
    assert_eq!(state.next_upload.load(Ordering::SeqCst), 0);

    server.abort();
}

#[tokio::test]
async fn set_starred_patches_the_favorite_and_takes_no_other_change() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: FavoriteCommand,
    }
    let parse = |args: &[&str]| Cli::try_parse_from([&["favorites", "set", "42"], args].concat());
    for other in [
        ["--add-tag", "a"],
        ["--remove-tag", "a"],
        ["--note", "a"],
        ["--keep", "d"],
    ] {
        assert!(parse(&[&["--starred", "true"][..], &other].concat()).is_err());
    }
    assert!(parse(&["--starred"]).is_err());

    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen = bodies.clone();
    let app = axum::Router::new().route(
        "/v1/accounts/one/favorites/42",
        axum::routing::patch(move |axum::Json(body): axum::Json<Value>| async move {
            let starred = body["starred"].clone();
            seen.lock().unwrap().push(body);
            axum::Json(json!({"id":42,"starred":starred,"tags":[],"profileError":null}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );
    for (value, expected) in [("true", true), ("false", false)] {
        let command = parse(&["--starred", value]).ok().unwrap().command;
        let reply = run(&remote, command).await.unwrap();
        assert_eq!(reply["starred"], expected);
    }
    server.abort();
    assert_eq!(
        *bodies.lock().unwrap(),
        [json!({"starred":true}), json!({"starred":false})]
    );
}

#[tokio::test]
async fn favorites_list_passes_search_query_parameter() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: FavoriteCommand,
    }
    let parsed = Cli::try_parse_from([
        "favorites",
        "list",
        "--type",
        "link",
        "--search",
        "invoice march",
        "--limit",
        "25",
    ])
    .unwrap();
    let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = queries.clone();
    let app = axum::Router::new().route(
        "/v1/accounts/one/favorites",
        axum::routing::get(move |uri: axum::http::Uri| async move {
            seen.lock()
                .unwrap()
                .push(uri.query().unwrap_or_default().to_owned());
            axum::Json(json!({"items":[],"nextCursor":null,"usage":null,"scanComplete":true,"pendingDetailsCount":0,"synced":true}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );
    let reply = run(&remote, parsed.command).await.unwrap();
    server.abort();
    assert_eq!(reply["scanComplete"], true);
    assert_eq!(
        *queries.lock().unwrap(),
        ["type=link&search=invoice+march&limit=25"]
    );
}

#[tokio::test]
async fn list_starred_passes_starred_true_query_parameter() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: FavoriteCommand,
    }
    let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = queries.clone();
    let app = axum::Router::new().route(
        "/v1/accounts/one/favorites",
        axum::routing::get(move |uri: axum::http::Uri| async move {
            seen.lock()
                .unwrap()
                .push(uri.query().unwrap_or_default().to_owned());
            axum::Json(json!({"items":[],"nextCursor":null,"usage":null}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let remote = Remote::from_parts(
        reqwest::Client::new(),
        reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
        "test-token",
        Some("one".into()),
    );

    let with_flag = Cli::try_parse_from(["favorites", "list", "--starred"])
        .unwrap()
        .command;
    run(&remote, with_flag).await.unwrap();
    let without_flag = Cli::try_parse_from(["favorites", "list"]).unwrap().command;
    run(&remote, without_flag).await.unwrap();

    server.abort();
    assert_eq!(*queries.lock().unwrap(), ["starred=true", ""]);
}

#[test]
fn note_document_is_a_complete_add_source() {
    let args = ["wx", "favorites", "add", "--note-json", "trip.json"];
    assert!(Cli::try_parse_from(args).is_ok());
    for other in [
        vec!["msg"],
        vec!["--note", "extra"],
        vec!["--text", "extra"],
        vec!["--image", "photo.png"],
    ] {
        assert!(Cli::try_parse_from(args.into_iter().chain(other)).is_err());
    }
}
