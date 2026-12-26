use super::*;
use axum::routing::{delete, post};
use axum::{Json, Router};
use clap::CommandFactory;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;

async fn spawn_mock_daemon(app: Router) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

fn remote(addr: std::net::SocketAddr) -> Remote {
    Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "test-save-token",
        Some("acct_demo".into()),
    )
}

#[test]
fn project_commands_stay_hidden_from_top_level_help_and_completions() {
    let mut top = Cli::command();
    let mut help = Vec::new();
    top.write_long_help(&mut help).unwrap();
    let help_text = String::from_utf8(help).unwrap();
    assert!(!help_text.contains("unsafe"));
    assert!(!help_text.contains("project"));

    for shell in [
        completions::CompletionShell::Bash,
        completions::CompletionShell::Zsh,
        completions::CompletionShell::Fish,
        completions::CompletionShell::PowerShell,
    ] {
        let text = String::from_utf8(completions::render(shell)).unwrap();
        assert!(!text.contains("unsafe"));
        assert!(!text.contains("uproj_"));
    }

    let sub = Cli::command()
        .find_subcommand("unsafe")
        .unwrap()
        .find_subcommand("project")
        .unwrap()
        .find_subcommand("message")
        .unwrap()
        .clone();
    let mut sub_help = Vec::new();
    sub.clone().write_long_help(&mut sub_help).unwrap();
    let sub_help_text = String::from_utf8(sub_help).unwrap();
    assert!(sub_help_text.contains("cannot be undone without a backup"));
    assert!(sub_help_text.contains("unsafe-save"));
    assert!(sub_help_text.contains("Real WeChat sync always wins"));
}

#[tokio::test]
async fn project_message_and_undo_require_yes_and_forward_payload_cleanly() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_post = Arc::clone(&hits);
    let app = Router::new()
        .route(
            "/v1/accounts/acct_demo/unsafe/projections/messages",
            post(move |Json(body): Json<Value>| {
                let hits = Arc::clone(&hits_post);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(body["threadId"], "wxid_peer");
                    assert_eq!(body["direction"], "outgoing");
                    assert_eq!(body["messageType"], 49);
                    assert_eq!(body["serverId"], "900123");
                    assert_eq!(body["createTime"], 1_700_000_000);
                    assert_eq!(body["sourcePushId"], "push_0001");
                    Json(json!({
                        "projectionId": "uproj_0123456789abcdef01234567",
                        "messageId": "msg_demo_1",
                        "threadId": "wxid_peer",
                        "serverId": "900123",
                        "direction": "outgoing",
                        "messageType": 49,
                        "localType": "42945378009137",
                        "createTime": 1_700_000_000,
                        "origin": "unsafe_local",
                        "sourcePushId": "push_0001",
                        "created": true
                    }))
                }
            }),
        )
        .route(
            "/v1/accounts/acct_demo/unsafe/projections/uproj_0123456789abcdef01234567",
            delete(|| async {
                Json(json!({
                    "projectionId": "uproj_0123456789abcdef01234567",
                    "messageId": "msg_demo_1",
                    "threadId": "wxid_peer",
                    "deleted": true,
                    "origin": "unsafe_local"
                }))
            }),
        );
    let addr = spawn_mock_daemon(app).await;
    let r = remote(addr);

    // Without --yes: fails pre-submit with exit 2 and hits == 0.
    let err = run_project(
        &r,
        UnsafeProjectCommand::Message(Box::new(ProjectMessageArgs {
            thread_id: "wxid_peer".into(),
            direction: CliProjectionDirection::Outgoing,
            sender: None,
            message_type: 49,
            server_id: "900123".into(),
            create_time: 1_700_000_000,
            content_file: None,
            content: Some("<msg><appmsg><type>9999</type></appmsg></msg>".into()),
            summary: "[Card]".into(),
            source_file: None,
            source: None,
            source_push: Some("push_0001".into()),
            yes: false,
        })),
        Output::new(true),
    )
    .await
    .unwrap_err();
    assert_eq!(crate::outcome::describe(&err).exit, 2);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // With --content-file and --yes: submits and returns JSON response.
    let dir = tempfile::tempdir().unwrap();
    let xml_file = dir.path().join("card.xml");
    std::fs::write(&xml_file, "<msg><appmsg><type>9999</type></appmsg></msg>").unwrap();
    let res = run_project(
        &r,
        UnsafeProjectCommand::Message(Box::new(ProjectMessageArgs {
            thread_id: "wxid_peer".into(),
            direction: CliProjectionDirection::Outgoing,
            sender: None,
            message_type: 49,
            server_id: "900123".into(),
            create_time: 1_700_000_000,
            content_file: Some(xml_file),
            content: None,
            summary: "[Card]".into(),
            source_file: None,
            source: None,
            source_push: Some("push_0001".into()),
            yes: true,
        })),
        Output::new(true),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(res["projectionId"], "uproj_0123456789abcdef01234567");
    assert_eq!(res["origin"], "unsafe_local");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Undo without --yes fails pre-submit with exit 2.
    let undo_err = run_project(
        &r,
        UnsafeProjectCommand::Undo {
            projection_id: "uproj_0123456789abcdef01234567".into(),
            yes: false,
        },
        Output::new(true),
    )
    .await
    .unwrap_err();
    assert_eq!(crate::outcome::describe(&undo_err).exit, 2);

    // Undo with --yes succeeds.
    let undone = run_project(
        &r,
        UnsafeProjectCommand::Undo {
            projection_id: "uproj_0123456789abcdef01234567".into(),
            yes: true,
        },
        Output::new(true),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(undone["deleted"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn content_file_and_source_file_refuse_symlinks_pre_submit() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.xml");
    std::fs::write(&target, "<msg><appmsg><type>9999</type></appmsg></msg>").unwrap();
    let link = dir.path().join("link.xml");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_post = Arc::clone(&hits);
    let app = Router::new().route(
        "/v1/accounts/acct_demo/unsafe/projections/messages",
        post(move || {
            let hits = Arc::clone(&hits_post);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Json(json!({}))
            }
        }),
    );
    let addr = spawn_mock_daemon(app).await;
    let r = remote(addr);

    let err_content = run_project(
        &r,
        UnsafeProjectCommand::Message(Box::new(ProjectMessageArgs {
            thread_id: "wxid_peer".into(),
            direction: CliProjectionDirection::Outgoing,
            sender: None,
            message_type: 49,
            server_id: "900124".into(),
            create_time: 1_700_000_000,
            content_file: Some(link.clone()),
            content: None,
            summary: "[Card]".into(),
            source_file: None,
            source: None,
            source_push: None,
            yes: true,
        })),
        Output::new(true),
    )
    .await
    .unwrap_err();
    assert_eq!(crate::outcome::describe(&err_content).exit, 2);

    let err_source = run_project(
        &r,
        UnsafeProjectCommand::Message(Box::new(ProjectMessageArgs {
            thread_id: "wxid_peer".into(),
            direction: CliProjectionDirection::Outgoing,
            sender: None,
            message_type: 49,
            server_id: "900125".into(),
            create_time: 1_700_000_000,
            content_file: None,
            content: Some("<msg><appmsg><type>9999</type></appmsg></msg>".into()),
            summary: "[Card]".into(),
            source_file: Some(link),
            source: None,
            source_push: None,
            yes: true,
        })),
        Output::new(true),
    )
    .await
    .unwrap_err();
    assert_eq!(crate::outcome::describe(&err_source).exit, 2);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}
