//! `wx moments pin`, `unpin` and `list --pinned`.
use super::*;

fn command(args: &[&str]) -> Result<MomentsCommand> {
    match Cli::try_parse_from([&["wx", "moments"], args].concat())?.command {
        Command::Moments { command } => Ok(command),
        _ => panic!("moments expected"),
    }
}

#[tokio::test]
async fn pins_are_patched_and_the_pinned_list_needs_an_author() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (patched, listed) = (seen.clone(), seen.clone());
    let app = axum::Router::new()
        .route(
            "/v1/accounts/one/moments/42",
            axum::routing::patch(move |body: String| async move {
                patched.lock().unwrap().push(body);
                axum::Json(json!({"id": "42"}))
            }),
        )
        .route(
            "/v1/accounts/one/moments",
            axum::routing::get(move |uri: axum::http::Uri| async move {
                let query = uri.query().unwrap_or_default().to_owned();
                listed.lock().unwrap().push(query);
                axum::Json(json!({"items": [], "next": null}))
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
    let temp = tempfile::tempdir().unwrap();
    let settings = settings::File::load(
        Some(std::path::Path::new("client.toml")),
        &Default::default(),
        temp.path(),
        true,
    )
    .unwrap();
    for args in [
        &["pin", "42"][..],
        &["unpin", "42"],
        &["list", "--author", "wxid_a", "--pinned"],
        &["list", "--author", "wxid_a"],
    ] {
        run(&remote, &settings, command(args).unwrap())
            .await
            .unwrap();
    }
    server.abort();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            r#"{"pinned":true}"#,
            r#"{"pinned":false}"#,
            "author=wxid_a&pinned=true",
            "author=wxid_a",
        ]
    );
    assert!(command(&["list", "--pinned"]).is_err());
    assert!(command(&["pin"]).is_err());
    assert!(command(&["list", "--search", "coffee", "--refresh"]).is_err());
    assert!(command(&["list", "--author", "wxid_a", "--search", "coffee", "--pinned"]).is_err());
    match command(&[
        "list", "--author", "wxid_a", "--search", "coffee", "--limit", "10",
    ])
    .unwrap()
    {
        MomentsCommand::List {
            author,
            pinned,
            search,
            before,
            limit,
            refresh,
        } => {
            assert_eq!(author.as_deref(), Some("wxid_a"));
            assert!(!pinned);
            assert_eq!(search.as_deref(), Some("coffee"));
            assert_eq!(before, None);
            assert_eq!(limit, Some(10));
            assert!(!refresh);
        }
        _ => panic!("expected moments list"),
    }
}
