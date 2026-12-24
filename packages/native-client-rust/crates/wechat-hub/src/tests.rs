use super::*;
use reqwest::StatusCode;
use serde_json::{json, Value};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn url(hub: &Hub, path: &str) -> String {
    format!("http://{}{path}", hub.address())
}

async fn get(hub: &Hub, path: &str, token: Option<&str>) -> reqwest::Response {
    let request = reqwest::Client::new().get(url(hub, path));
    let request = match token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    request.send().await.unwrap()
}

/// A throwaway self-signed certificate for 127.0.0.1 and its PKCS#8 key, as PEM.
pub(crate) fn self_signed() -> (Vec<u8>, Vec<u8>) {
    use openssl::{
        asn1::Asn1Time, bn::BigNum, ec::EcGroup, ec::EcKey, hash::MessageDigest, nid::Nid,
        pkey::PKey, x509::extension::SubjectAlternativeName, x509::X509NameBuilder, x509::X509,
    };
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut builder = X509::builder().unwrap();
    builder.set_version(2).unwrap();
    let serial = BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap();
    builder.set_serial_number(&serial).unwrap();
    builder.set_subject_name(&name).unwrap();
    builder.set_issuer_name(&name).unwrap();
    builder.set_pubkey(&key).unwrap();
    builder
        .set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    builder
        .set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    let names = SubjectAlternativeName::new()
        .ip("127.0.0.1")
        .build(&builder.x509v3_context(None, None))
        .unwrap();
    builder.append_extension(names).unwrap();
    builder.sign(&key, MessageDigest::sha256()).unwrap();
    let certificate = builder.build().to_pem().unwrap();
    (certificate, key.private_key_to_pem_pkcs8().unwrap())
}

async fn status(hub: &Hub) -> Value {
    get(hub, "/v1/status", Some(hub.token()))
        .await
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_the_api_on_loopback_with_a_generated_token() {
    let data = tempfile::tempdir().unwrap();
    let hub = start(Options::new(data.path().join("hub"))).await.unwrap();
    assert!(hub.address().ip().is_loopback());
    assert_ne!(hub.address().port(), 0);
    assert!(hub.token().len() >= 32);

    assert_eq!(get(&hub, "/health", None).await.status(), StatusCode::OK);
    let missing = get(&hub, "/v1/accounts", None).await;
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let accounts = get(&hub, "/v1/accounts", Some(hub.token())).await;
    assert_eq!(accounts.status(), StatusCode::OK);
    assert_eq!(accounts.json::<Value>().await.unwrap(), json!({"items":[]}));
    assert_eq!(status(&hub).await["serverId"], hub.server_id());

    hub.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn uses_the_supplied_token_and_no_other() {
    let data = tempfile::tempdir().unwrap();
    let hub = start(Options::new(data.path().join("hub")).token(TOKEN))
        .await
        .unwrap();
    assert_eq!(hub.token(), TOKEN);
    let accepted = get(&hub, "/v1/accounts", Some(TOKEN)).await;
    assert_eq!(accepted.status(), StatusCode::OK);
    let other = "f".repeat(64);
    let rejected = get(&hub, "/v1/accounts", Some(&other)).await;
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    hub.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_https_on_the_network_listener() {
    let data = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (certificate, key) = self_signed();
    let options = Options::new(data.path().join("hub")).network_listener(
        (Ipv4Addr::LOCALHOST, port).into(),
        certificate,
        key,
    );
    let hub = start(options).await.unwrap();
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let base = format!("https://127.0.0.1:{port}");
    let health = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    let accounts = client
        .get(format!("{base}/v1/accounts"))
        .bearer_auth(hub.token())
        .send()
        .await
        .unwrap();
    assert_eq!(accounts.status(), StatusCode::OK);
    hub.shutdown().await.unwrap();
}

/// The core's account workers keep running until the backend's runtime ends, so a
/// folder with an account is the case where releasing it can go wrong.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_releases_the_data_folder_even_with_account_workers() {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("hub");
    let first = start(Options::new(&folder)).await.unwrap();
    let server_id = first.server_id().to_string();
    let created = reqwest::Client::new()
        .post(url(&first, "/v1/accounts"))
        .bearer_auth(first.token())
        .json(&json!({"id":"first-account"}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    assert!(
        start(Options::new(&folder)).await.is_err(),
        "a second backend must not open a data folder that is in use"
    );
    first.shutdown().await.unwrap();

    // This start begins workers for the stored account.
    let second = start(Options::new(&folder)).await.unwrap();
    assert_eq!(second.server_id(), server_id);
    let accounts: Value = get(&second, "/v1/accounts", Some(second.token()))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(accounts["items"][0]["id"], "first-account");
    second.shutdown().await.unwrap();

    start(Options::new(&folder))
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_completes_after_a_shutdown_request_through_the_api() {
    let data = tempfile::tempdir().unwrap();
    let hub = start(Options::new(data.path().join("hub"))).await.unwrap();
    let status = status(&hub).await;
    let body = json!({
        "pid": status["pid"],
        "serverId": status["serverId"],
        "ownershipGeneration": status["ownershipGeneration"],
    });
    let response = reqwest::Client::new()
        .post(url(&hub, "/v1/daemon/shutdown"))
        .bearer_auth(hub.token())
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // A guard against a hang, not a timing check.
    tokio::time::timeout(Duration::from_secs(60), hub.stopped())
        .await
        .expect("the backend stops after the API asks it to");
    hub.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_hub_stops_the_backend_and_releases_the_folder() {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("hub");
    let hub = start(Options::new(&folder)).await.unwrap();
    let mut stopped = hub.stopped.clone();
    drop(hub);
    tokio::time::timeout(Duration::from_secs(60), stopped.wait_for(|done| *done))
        .await
        .expect("the backend stops once its Hub is dropped")
        .unwrap();
    start(Options::new(&folder))
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

/// The core blocks in place on its runtime, which a current-thread runtime forbids, so
/// the backend must not run on the caller's runtime.
#[tokio::test(flavor = "current_thread")]
async fn starts_and_stops_from_a_current_thread_runtime() {
    let data = tempfile::tempdir().unwrap();
    let hub = start(Options::new(data.path().join("hub"))).await.unwrap();
    assert_eq!(status(&hub).await["state"], "ready");
    hub.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_with_a_configured_computer_name() {
    let data = tempfile::tempdir().unwrap();
    let hub = start(Options::new(data.path().join("hub")).computer_name("My Linux Box"))
        .await
        .unwrap();
    assert_eq!(status(&hub).await["state"], "ready");
    hub.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_bad_settings_before_opening_the_data_folder() {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("hub");
    let certificate = b"unused".to_vec();
    let bad = [
        Options::new(&folder).listen((Ipv4Addr::UNSPECIFIED, 0).into()),
        Options::new(&folder).token("too-short"),
        Options::new(&folder).token(format!("{TOKEN} with spaces")),
        Options::new(&folder).network_listener(
            (Ipv4Addr::UNSPECIFIED, 0).into(),
            certificate.clone(),
            certificate.clone(),
        ),
        Options::new(&folder)
            .listen((Ipv4Addr::LOCALHOST, 7443).into())
            .network_listener(
                (Ipv4Addr::UNSPECIFIED, 7443).into(),
                certificate.clone(),
                certificate,
            ),
        Options::new(&folder).session_renewal(Some(Duration::from_secs(299))),
        Options::new(&folder).computer_name(""),
        Options::new(&folder).computer_name("   "),
        Options::new(&folder).computer_name("bad\nname"),
        Options::new(&folder).computer_name("a".repeat(101)),
    ];
    for (index, options) in bad.into_iter().enumerate() {
        assert!(
            start(options).await.is_err(),
            "setting {index} was accepted"
        );
        assert!(!folder.exists(), "setting {index} opened the data folder");
    }
}

#[test]
fn closing_the_store_waits_for_a_holder_that_finishes_within_the_grace() {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("store");
    let store = Arc::new(Store::open(&folder).unwrap());
    let holder = store.clone();
    let finishing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(holder);
    });
    // The grace is far longer than the holder needs; this is not a timing check.
    close_store(store, Duration::from_secs(60)).unwrap();
    finishing.join().unwrap();
    drop(Store::open(&folder).unwrap());
}

#[test]
fn closing_the_store_reports_a_holder_that_outlasts_the_grace() {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("store");
    let store = Arc::new(Store::open(&folder).unwrap());
    let holder = store.clone();
    assert!(close_store(store, Duration::ZERO).is_err());
    assert!(
        Store::open(&folder).is_err(),
        "the holder still owns the folder"
    );
    drop(holder);
    drop(Store::open(&folder).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn ephemeral_local_port_binds_without_colliding_with_network_listener() {
    let data = tempfile::tempdir().unwrap();
    let probe = wechat_platform::bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
    let net_port = probe.local_addr().unwrap().port();
    drop(probe);
    let (certificate, key) = self_signed();
    let options = Options::new(data.path().join("hub"))
        .listen((Ipv4Addr::LOCALHOST, 0).into())
        .network_listener((Ipv4Addr::UNSPECIFIED, net_port).into(), certificate, key);
    let hub = start(options).await.unwrap();
    assert_ne!(hub.address().port(), net_port);
    assert_eq!(get(&hub, "/health", None).await.status(), StatusCode::OK);
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let https_health = client
        .get(format!("https://127.0.0.1:{net_port}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(https_health.status(), StatusCode::OK);
    hub.shutdown().await.unwrap();
}

#[cfg(any(windows, target_os = "linux"))]
#[tokio::test(flavor = "multi_thread")]
async fn local_and_network_listeners_reject_cross_address_conflicts() {
    fn is_port_conflict(err: &anyhow::Error) -> bool {
        err.chain()
            .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            .is_some_and(wechat_platform::is_port_unavailable)
    }

    // Wildcard held -> local loopback start must fail with a port-conflict OS error.
    let occupied_wild = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port_a = occupied_wild.local_addr().unwrap().port();
    let dir_a = tempfile::tempdir().unwrap();
    let err_a =
        start(Options::new(dir_a.path().join("hub")).listen((Ipv4Addr::LOCALHOST, port_a).into()))
            .await
            .err()
            .expect("hub start must fail when 0.0.0.0:port is held");
    drop(occupied_wild);
    assert!(is_port_conflict(&err_a), "unexpected error: {err_a:#}");

    // Loopback held -> network wildcard start must fail with a port-conflict OS error.
    let occupied_loop = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port_b = occupied_loop.local_addr().unwrap().port();
    let dir_b = tempfile::tempdir().unwrap();
    let (certificate, key) = self_signed();
    let err_b = start(Options::new(dir_b.path().join("hub")).network_listener(
        (Ipv4Addr::UNSPECIFIED, port_b).into(),
        certificate,
        key,
    ))
    .await
    .err()
    .expect("hub start must fail when 127.0.0.1:net_port is held");
    drop(occupied_loop);
    assert!(is_port_conflict(&err_b), "unexpected error: {err_b:#}");
}

fn read_http_ok(stream: &mut impl std::io::Read, expect_eof: bool) {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).expect("read HTTP status headers");
        assert!(n > 0, "unexpected EOF while reading HTTP response headers");
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]);
    assert!(
        headers.starts_with("HTTP/1.1 200 OK\r\n"),
        "expected HTTP 200 OK, got: {headers}"
    );
    let content_length: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .expect("missing Content-Length header");
    while raw.len() < header_end + content_length {
        let n = stream.read(&mut chunk).expect("read HTTP status body");
        assert!(n > 0, "unexpected EOF while reading HTTP response body");
        raw.extend_from_slice(&chunk[..n]);
    }
    if expect_eof {
        let n = stream
            .read(&mut chunk)
            .expect("read server EOF after Connection: close response");
        assert_eq!(n, 0, "expected server FIN after Connection: close response");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_reuses_ports_while_clients_hold_connections_open() {
    use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
    use std::io::Write;

    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("hub");
    let local_probe = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let local_port = local_probe.local_addr().unwrap().port();
    let net_probe = wechat_platform::bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
    let net_port = net_probe.local_addr().unwrap().port();
    drop(net_probe);
    drop(local_probe);
    assert_ne!(local_port, net_port);

    let (certificate, key) = self_signed();
    let first = start(
        Options::new(&folder)
            .listen((Ipv4Addr::LOCALHOST, local_port).into())
            .token(TOKEN)
            .network_listener(
                (Ipv4Addr::UNSPECIFIED, net_port).into(),
                certificate.clone(),
                key.clone(),
            ),
    )
    .await
    .unwrap();

    // Open idle keep-alive sockets AND server-closed `Connection: close` sockets
    // (closed before shutdown began) on both local HTTP and network TLS, and hold
    // every client socket open without closing its side.
    let mut local_client = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, local_port)).unwrap();
    local_client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        local_client,
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{local_port}\r\n\
         Authorization: Bearer {TOKEN}\r\nConnection: keep-alive\r\n\r\n"
    )
    .unwrap();
    read_http_ok(&mut local_client, false);

    let mut local_pre_closed =
        std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, local_port)).unwrap();
    local_pre_closed
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        local_pre_closed,
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{local_port}\r\n\
         Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    read_http_ok(&mut local_pre_closed, true);

    let mut ssl_builder = SslConnector::builder(SslMethod::tls()).unwrap();
    ssl_builder.set_verify(SslVerifyMode::NONE);
    let connector = ssl_builder.build();
    let net_tcp = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, net_port)).unwrap();
    net_tcp
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut tls_client = connector.connect("127.0.0.1", net_tcp).unwrap();
    write!(
        tls_client,
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{net_port}\r\n\
         Authorization: Bearer {TOKEN}\r\nConnection: keep-alive\r\n\r\n"
    )
    .unwrap();
    read_http_ok(&mut tls_client, false);

    let net_closed_tcp = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, net_port)).unwrap();
    net_closed_tcp
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut tls_pre_closed = connector.connect("127.0.0.1", net_closed_tcp).unwrap();
    write!(
        tls_pre_closed,
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{net_port}\r\n\
         Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    read_http_ok(&mut tls_pre_closed, true);

    // Stop the hub and immediately restart on the exact same ports while all
    // client sockets remain held open and never send FIN. The 15 s timeout is
    // shorter than the 30 s TLS shutdown grace, proving idle and already-closed
    // peers do not make shutdown wait.
    tokio::time::timeout(Duration::from_secs(15), first.shutdown())
        .await
        .expect("hub shutdown must complete promptly with lingering clients")
        .unwrap();

    let second = start(
        Options::new(&folder)
            .listen((Ipv4Addr::LOCALHOST, local_port).into())
            .token(TOKEN)
            .network_listener((Ipv4Addr::UNSPECIFIED, net_port).into(), certificate, key),
    )
    .await
    .unwrap_or_else(|err| {
        panic!(
            "immediate hub restart on {local_port}/{net_port} failed while old clients \
             held their sockets open: {err:#}"
        )
    });

    assert_eq!(get(&second, "/health", None).await.status(), StatusCode::OK);
    let https_client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let https_health = https_client
        .get(format!("https://127.0.0.1:{net_port}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(https_health.status(), StatusCode::OK);

    drop(local_client);
    drop(local_pre_closed);
    drop(tls_client);
    drop(tls_pre_closed);
    second.shutdown().await.unwrap();
}

fn gated_handler(
    entered: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
    body: &'static str,
) -> impl Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = &'static str> + Send>>
       + Clone
       + Send
       + Sync
       + 'static {
    use std::sync::Mutex;

    let entered = Arc::new(Mutex::new(Some(entered)));
    let release = Arc::new(Mutex::new(Some(release)));
    move || {
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        Box::pin(async move {
            let tx = entered.lock().unwrap().take();
            if let Some(tx) = tx {
                let _ = tx.send(());
            }
            let rx = release.lock().unwrap().take();
            if let Some(rx) = rx {
                let _ = rx.await;
            }
            body
        })
    }
}

struct ShutdownTestFixture {
    _data: tempfile::TempDir,
    store: Arc<Store>,
    core: Arc<Core>,
    local_listener: TcpListener,
    local_port: u16,
    network: Network,
    net_port: u16,
    client: reqwest::Client,
}

async fn open_shutdown_test_fixture() -> ShutdownTestFixture {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let data = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&data.path().join("hub")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();

    let local_std = bind_listener((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let local_port = local_std.local_addr().unwrap().port();
    let local_listener = TcpListener::from_std(local_std).unwrap();

    let (certificate, key) = self_signed();
    let tls_config = RustlsConfig::from_pem(certificate, key).await.unwrap();
    let tls_std = bind_listener((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let net_port = tls_std.local_addr().unwrap().port();

    let client = reqwest::Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();

    ShutdownTestFixture {
        _data: data,
        store,
        core,
        local_listener,
        local_port,
        network: (tls_std, tls_config),
        net_port,
        client,
    }
}

/// Requests already in progress when shutdown starts must finish instead of being
/// cut off after 5 s: the TLS listener allows 30 s and the local listener waits
/// without a limit. Uses controlled handler gates and Tokio's paused clock so the
/// check is deterministic with no real-time wait.
#[tokio::test(flavor = "current_thread")]
async fn in_progress_responses_survive_past_five_seconds_across_shutdown() {
    use axum::{routing::get, Router};

    let ShutdownTestFixture {
        _data,
        store,
        core,
        local_listener,
        local_port,
        network,
        net_port,
        client,
    } = open_shutdown_test_fixture().await;

    let (local_entered_tx, local_entered_rx) = oneshot::channel::<()>();
    let (local_release_tx, local_release_rx) = oneshot::channel::<()>();
    let (tls_entered_tx, tls_entered_rx) = oneshot::channel::<()>();
    let (tls_release_tx, tls_release_rx) = oneshot::channel::<()>();

    let router = Router::new()
        .route(
            "/slow-local",
            get(gated_handler(
                local_entered_tx,
                local_release_rx,
                "local-completed-after-stop",
            )),
        )
        .route(
            "/slow-tls",
            get(gated_handler(
                tls_entered_tx,
                tls_release_rx,
                "tls-completed-after-stop",
            )),
        );

    let (stop_tx, stop_rx) = watch::channel(false);
    let local_set = tokio::task::LocalSet::new();
    local_set
        .run_until(async move {
            let serve_task = tokio::task::spawn_local(serve(
                core,
                router,
                local_listener,
                Some(network),
                stop_rx,
            ));
            let local_req = tokio::spawn({
                let client = client.clone();
                async move {
                    client
                        .get(format!("http://127.0.0.1:{local_port}/slow-local"))
                        .send()
                        .await
                }
            });
            let tls_req = tokio::spawn({
                let client = client.clone();
                async move {
                    client
                        .get(format!("https://127.0.0.1:{net_port}/slow-tls"))
                        .send()
                        .await
                }
            });

            tokio::time::timeout(Duration::from_secs(10), async {
                local_entered_rx.await.unwrap();
                tls_entered_rx.await.unwrap();
            })
            .await
            .expect("both gated requests must enter their handlers");

            // Pause the clock once both requests are parked at their gates, start
            // shutdown, advance past `stopping()`'s 100 ms poll so both listeners
            // enter graceful shutdown, then advance past the old 5 s cutoff.
            tokio::time::pause();
            stop_tx.send_replace(true);
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            tokio::time::advance(Duration::from_millis(200)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            tokio::time::advance(Duration::from_secs(6)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            assert!(
                !serve_task.is_finished(),
                "hub shutdown ended early after 6 s while gated requests were still in progress"
            );
            tokio::time::resume();

            // Release the TLS response after >5 s (within its 30 s grace) and verify it
            // finishes cleanly.
            let _ = tls_release_tx.send(());
            let tls_resp = tokio::time::timeout(Duration::from_secs(10), tls_req)
                .await
                .expect("TLS request must finish once released")
                .unwrap()
                .expect("TLS in-progress request must not be aborted after 6 s");
            assert_eq!(tls_resp.status(), StatusCode::OK);
            assert_eq!(tls_resp.text().await.unwrap(), "tls-completed-after-stop");

            // Advance another 30 s while the local request is still parked at its gate
            // to confirm the local listener has no timeout on in-progress responses.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(30)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            assert!(
                !serve_task.is_finished(),
                "local listener stopped waiting after 36 s while a gated request was still in progress"
            );
            tokio::time::resume();

            let _ = local_release_tx.send(());
            let local_resp = tokio::time::timeout(Duration::from_secs(10), local_req)
                .await
                .expect("local request must finish once released")
                .unwrap()
                .expect("local in-progress request must not be aborted after 36 s");
            assert_eq!(local_resp.status(), StatusCode::OK);
            assert_eq!(
                local_resp.text().await.unwrap(),
                "local-completed-after-stop"
            );

            tokio::time::timeout(Duration::from_secs(10), serve_task)
                .await
                .expect("serve must finish once both in-progress responses complete")
                .unwrap()
                .unwrap();
            drop(client);
        })
        .await;
    close_store(store, BLOCKING_GRACE).unwrap();
}

/// The TLS listener's graceful shutdown (stopping new accepts and starting the
/// 30 s connection grace timer) must start as soon as `core.stopping` is set,
/// while account draining in `core.shutdown_gracefully()` is still pending,
/// while the local listener keeps waiting on `shutdown_tx`.
#[tokio::test(flavor = "current_thread")]
async fn tls_listener_stops_accepting_and_runs_grace_timer_while_core_drain_is_pending() {
    use axum::{routing::get, Router};

    let ShutdownTestFixture {
        _data,
        store,
        core,
        local_listener,
        local_port,
        network,
        net_port,
        client,
    } = open_shutdown_test_fixture().await;

    let (tls_entered_tx, tls_entered_rx) = oneshot::channel::<()>();
    let (tls_release_tx, tls_release_rx) = oneshot::channel::<()>();
    let (drain_entered_tx, drain_entered_rx) = oneshot::channel::<()>();
    let (drain_release_tx, drain_release_rx) = oneshot::channel::<()>();

    let router = Router::new().route(
        "/slow-tls",
        get(gated_handler(
            tls_entered_tx,
            tls_release_rx,
            "should-expire-before-drain-ends",
        )),
    );

    let (stop_tx, stop_rx) = watch::channel(false);
    let core_for_drain = core.clone();
    let local_set = tokio::task::LocalSet::new();
    local_set
        .run_until(async move {
            let serve_task = tokio::task::spawn_local(serve_with_core_shutdown(
                core,
                router,
                local_listener,
                Some(network),
                stop_rx,
                move || async move {
                    // Matches `Core::shutdown_gracefully`: sets `core.stopping`
                    // before waiting for each account's client shutdown drain.
                    core_for_drain.stopping.store(true, Ordering::SeqCst);
                    let _ = drain_entered_tx.send(());
                    let _ = drain_release_rx.await;
                    core_for_drain.shutdown_gracefully().await;
                },
            ));

            let tls_req = tokio::spawn({
                let client = client.clone();
                async move {
                    client
                        .get(format!("https://127.0.0.1:{net_port}/slow-tls"))
                        .send()
                        .await
                }
            });
            tokio::time::timeout(Duration::from_secs(10), tls_entered_rx)
                .await
                .expect("gated TLS request must enter handler")
                .unwrap();

            // Trigger stop while the account drain stays parked at its gate.
            tokio::time::pause();
            stop_tx.send_replace(true);
            drain_entered_rx.await.unwrap();
            tokio::time::advance(Duration::from_millis(200)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }

            // TLS listener must already refuse new connections while core drain is pending.
            let tls_connect = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, net_port));
            let err = tls_connect.expect_err(
                "TLS listener must stop accepting once core.stopping is set while drain is pending",
            );
            assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);

            // Local listener stays open on `shutdown_tx` until core drain finishes.
            let local_probe = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, local_port))
                .expect("local listener must remain open while core drain is pending");
            drop(local_probe);

            // TLS 30 s grace timer must already be running while drain is still pending.
            tokio::time::advance(Duration::from_secs(20)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            assert!(
                !tls_req.is_finished(),
                "TLS request must remain open at 20 s of its 30 s grace while drain is pending"
            );

            tokio::time::advance(Duration::from_secs(11)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            tokio::time::resume();

            let tls_outcome = tokio::time::timeout(Duration::from_secs(10), tls_req)
                .await
                .expect("TLS request must end once the 30 s grace expires during pending drain")
                .unwrap();
            assert!(
                tls_outcome.is_err(),
                "TLS request past 30 s grace must close while drain is pending, got {tls_outcome:?}"
            );
            assert!(
                !serve_task.is_finished(),
                "serve must keep waiting until core drain completes"
            );

            let _ = drain_release_tx.send(());
            let _ = tls_release_tx.send(());
            tokio::time::timeout(Duration::from_secs(10), serve_task)
                .await
                .expect("serve must finish once core drain completes")
                .unwrap()
                .unwrap();
            drop(client);
        })
        .await;
    close_store(store, BLOCKING_GRACE).unwrap();
}
