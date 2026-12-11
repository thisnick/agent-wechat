use crate::{Active, Desktop};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    future::Future,
    sync::Arc,
    time::Duration,
};
use tauri::{http::HeaderValue, ipc::Channel, State};
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::Mutex,
};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

const STREAM_CHUNK_BYTES: usize = 128 * 1024;
const STREAM_CREDITS: usize = 8;
const MAX_ACTIVE_REQUESTS: usize = 64;
const UPLOAD_CHUNK_BYTES: usize = 256 * 1024;
const FRAME_DATA: u8 = 0;
const FRAME_END: u8 = 1;
const FRAME_ERROR: u8 = 2;

fn data_frame(part: &[u8]) -> tauri::ipc::InvokeResponseBody {
    let mut frame = Vec::with_capacity(1 + part.len());
    frame.push(FRAME_DATA);
    frame.extend_from_slice(part);
    tauri::ipc::InvokeResponseBody::Raw(frame)
}

fn control_frame(tag: u8) -> tauri::ipc::InvokeResponseBody {
    tauri::ipc::InvokeResponseBody::Raw(vec![tag])
}

pub struct Control {
    pub cancel: CancellationToken,
    pub credits: std::sync::Arc<tokio::sync::Semaphore>,
}
pub struct Upload {
    pub temp: tempfile::NamedTempFile,
    pub file: tokio::fs::File,
    length: usize,
}
#[derive(Serialize)]
pub struct Head {
    status: u16,
    headers: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub connection_id: String,
    pub path: String,
    pub method: String,
    pub headers: BTreeMap<String, String>,
    pub body: bool,
}
fn forward_headers(
    mut builder: reqwest::RequestBuilder,
    headers: &BTreeMap<String, String>,
) -> reqwest::RequestBuilder {
    for (name, value) in headers {
        if [
            "content-type",
            "range",
            "if-match",
            "if-none-match",
            "idempotency-key",
            "accept",
        ]
        .contains(&name.to_ascii_lowercase().as_str())
        {
            builder = builder.header(name, value);
        }
    }
    builder
}
fn request_builder(
    active: &Active,
    request: &Request,
    url: reqwest::Url,
) -> reqwest::RequestBuilder {
    let builder = active
        .http
        .request(
            reqwest::Method::from_bytes(request.method.as_bytes()).unwrap(),
            url,
        )
        .bearer_auth(active.key.as_str());
    forward_headers(builder, &request.headers)
}

const UNREACHABLE: &str = "Cannot reach the hub; check its connection and certificate";

fn is_retryable_transport_error(error: &reqwest::Error) -> bool {
    !(error.is_timeout() || error.is_builder() || error.is_redirect())
        && (error.is_connect() || error.is_request() || error.is_body())
}

async fn send_request(
    builder: reqwest::RequestBuilder,
    active: Arc<Active>,
    request: &Request,
    url: reqwest::Url,
    cancel: &CancellationToken,
    local_still_running: impl Future<Output = Result<(), String>>,
) -> Result<reqwest::Response, String> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("Request cancelled".into()),
        response = builder.send() => response,
    };
    match response {
        Ok(response) => return Ok(response),
        Err(error)
            if matches!(request.method.as_str(), "GET" | "HEAD")
                && !request.body
                && is_retryable_transport_error(&error) => {}
        Err(_) => return Err(UNREACHABLE.into()),
    }

    tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("Request cancelled".into()),
        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
    }

    if active.connection.local {
        // Never retry against a local hub that has already exited or been stopped.
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("Request cancelled".into()),
            result = local_still_running => result?,
        }
    }

    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("Request cancelled".into()),
        response = request_builder(&active, request, url).send() => {
            response.map_err(|_| UNREACHABLE.into())
        }
    }
}

fn request_id(id: &str) -> Result<()> {
    uuid::Uuid::parse_str(id)?;
    Ok(())
}
fn request_path(path: &str) -> Result<()> {
    if !path.starts_with("/v1/") && path != "/health" {
        bail!("Only hub API requests are allowed");
    }
    if path.contains(['\\', '#', '\r', '\n']) || path.len() > 16384 {
        bail!("Invalid API path");
    }
    let decoded = path
        .split('?')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if decoded.split('/').any(|part| part == "." || part == "..")
        || decoded.contains("%2e")
        || decoded.contains("%2f")
        || decoded.contains("%5c")
    {
        bail!("Invalid API path");
    }
    Ok(())
}
#[tauri::command]
pub async fn http_body_begin(state: State<'_, Desktop>, id: String) -> Result<(), String> {
    request_id(&id).map_err(|_| "Invalid request identity")?;
    let mut uploads = state.uploads.lock().await;
    if uploads.len() >= 8 || uploads.contains_key(&id) {
        return Err("Too many active uploads".into());
    }
    let directory = state.data.parent().unwrap().join("transfers");
    wechat_platform::private_dir(&directory).map_err(|_| "Cannot create the transfer folder")?;
    let temp = wechat_platform::private_tempfile_in(&directory, ".upload-")
        .map_err(|_| "Cannot prepare upload")?;
    let file = tokio::fs::File::from_std(
        temp.as_file()
            .try_clone()
            .map_err(|_| "Cannot prepare upload")?,
    );
    uploads.insert(
        id,
        Upload {
            temp,
            file,
            length: 0,
        },
    );
    Ok(())
}
fn parse_upload_chunk<'a>(
    id_header: Option<&'a HeaderValue>,
    body: &'a tauri::ipc::InvokeBody,
) -> Result<(&'a str, Cow<'a, [u8]>), String> {
    let id = id_header
        .and_then(|value| value.to_str().ok())
        .ok_or("Invalid request identity")?;
    request_id(id).map_err(|_| "Invalid request identity")?;
    let bytes = match body {
        tauri::ipc::InvokeBody::Raw(bytes) => {
            if bytes.len() > UPLOAD_CHUNK_BYTES {
                return Err("Upload chunk is too large".into());
            }
            Cow::Borrowed(bytes.as_slice())
        }
        // Tauri's postMessage fallback JSON-encodes a Uint8Array payload as a byte array.
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(items)) => {
            if items.len() > UPLOAD_CHUNK_BYTES {
                return Err("Upload chunk is too large".into());
            }
            let mut decoded = Vec::with_capacity(items.len());
            for item in items {
                let byte = item
                    .as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or("Binary upload chunk is required")?;
                decoded.push(byte);
            }
            Cow::Owned(decoded)
        }
        tauri::ipc::InvokeBody::Json(_) => return Err("Binary upload chunk is required".into()),
    };
    Ok((id, bytes))
}
#[tauri::command]
pub async fn http_body_chunk(
    state: State<'_, Desktop>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let (id, bytes) = parse_upload_chunk(request.headers().get("x-upload-id"), request.body())?;
    let mut uploads = state.uploads.lock().await;
    let upload = uploads.get_mut(id).ok_or("Upload was cancelled")?;
    if upload.length + bytes.len() > 513 * 1024 * 1024 {
        return Err("Upload is too large".into());
    }
    upload
        .file
        .write_all(bytes.as_ref())
        .await
        .map_err(|_| "Cannot store upload")?;
    upload.length += bytes.len();
    Ok(())
}
#[tauri::command]
pub async fn http_cancel(state: State<'_, Desktop>, id: String) -> Result<(), String> {
    state.uploads.lock().await.remove(&id);
    if let Some(control) = state.requests.lock().await.remove(&id) {
        control.cancel.cancel();
    }
    Ok(())
}
#[tauri::command]
pub async fn http_ack(state: State<'_, Desktop>, id: String) -> Result<(), String> {
    if let Some(control) = state.requests.lock().await.get(&id) {
        if control.credits.available_permits() < STREAM_CREDITS {
            control.credits.add_permits(1);
        }
    }
    Ok(())
}
#[tauri::command]
pub async fn http_request(
    state: State<'_, Desktop>,
    request: Request,
    channel: Channel<tauri::ipc::InvokeResponseBody>,
) -> Result<Head, String> {
    request_id(&request.id).map_err(|_| "Invalid request identity")?;
    request_path(&request.path).map_err(|_| "Invalid API path")?;
    if !matches!(
        request.method.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
    ) {
        return Err("Invalid API method".into());
    }
    // Register cancellation before locking inner so an early http_cancel
    // always finds and cancels this request.
    let cancel = CancellationToken::new();
    let credits = std::sync::Arc::new(tokio::sync::Semaphore::new(STREAM_CREDITS));
    {
        let mut requests = state.requests.lock().await;
        if requests.len() >= MAX_ACTIVE_REQUESTS || requests.contains_key(&request.id) {
            return Err("Too many active requests".into());
        }
        requests.insert(
            request.id.clone(),
            Control {
                cancel: cancel.clone(),
                credits: credits.clone(),
            },
        );
    }
    http_request_registered(&state, request, channel, cancel, credits).await
}

async fn http_request_registered(
    state: &Desktop,
    request: Request,
    channel: Channel<tauri::ipc::InvokeResponseBody>,
    cancel: CancellationToken,
    credits: std::sync::Arc<tokio::sync::Semaphore>,
) -> Result<Head, String> {
    let cleanup = |requests: Arc<Mutex<HashMap<String, Control>>>, id: String| async move {
        requests.lock().await.remove(&id);
    };
    let active = {
        let inner = state.inner.lock().await;
        let active = match inner
            .active
            .clone()
            .filter(|active| active.connection.id == request.connection_id)
        {
            Some(active) => active,
            None => {
                drop(inner);
                cleanup(state.requests.clone(), request.id).await;
                return Err("Reconnect to the selected hub".into());
            }
        };
        if active.connection.local {
            if let Err(reason) = state.check_local_hub_running(&inner) {
                drop(inner);
                cleanup(state.requests.clone(), request.id).await;
                return Err(reason);
            }
        }
        active
    };
    let base = match crate::config::endpoint(&active.connection.endpoint) {
        Ok(base) => base,
        Err(_) => {
            cleanup(state.requests.clone(), request.id).await;
            return Err("Invalid hub address".into());
        }
    };
    if cancel.is_cancelled() {
        cleanup(state.requests.clone(), request.id).await;
        return Err("Request cancelled".into());
    }
    let url = match base.join(&request.path) {
        Ok(url) => url,
        Err(_) => {
            cleanup(state.requests.clone(), request.id).await;
            return Err("Invalid API path".into());
        }
    };
    if url.origin() != base.origin() {
        cleanup(state.requests.clone(), request.id).await;
        return Err("Invalid API origin".into());
    }
    let mut builder = request_builder(&active, &request, url.clone());
    let mut uploaded = state.uploads.lock().await.remove(&request.id);
    if request.body {
        let prepared = async {
            let upload = uploaded.as_mut().ok_or("Upload was cancelled")?;
            upload
                .file
                .flush()
                .await
                .map_err(|_| "Cannot prepare upload")?;
            upload
                .file
                .rewind()
                .await
                .map_err(|_| "Cannot prepare upload")?;
            let file = upload
                .file
                .try_clone()
                .await
                .map_err(|_| "Cannot prepare upload")?;
            Ok::<_, &'static str>(reqwest::Body::wrap_stream(ReaderStream::new(file)))
        }
        .await;
        match prepared {
            Ok(body) => builder = builder.body(body),
            Err(error) => {
                cleanup(state.requests.clone(), request.id).await;
                return Err(error.into());
            }
        }
    } else if uploaded.is_some() {
        cleanup(state.requests.clone(), request.id).await;
        return Err("Unexpected request body".into());
    }
    let response = send_request(
        builder,
        active,
        &request,
        url,
        &cancel,
        state.local_hub_ready_for_retry(),
    )
    .await;
    let mut response = match response {
        Ok(value) => value,
        Err(error) => {
            cleanup(state.requests.clone(), request.id).await;
            return Err(error);
        }
    };
    let head = Head {
        status: response.status().as_u16(),
        headers: response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.to_string(), value.to_string()))
            })
            .collect(),
    };
    let requests = state.requests.clone();
    tokio::spawn(async move {
        // Keep the upload file until the HTTP request finishes on every platform.
        let _upload_guard = uploaded.take().map(|upload| upload.temp);
        loop {
            let next = tokio::select! { _ = cancel.cancelled() => break, chunk = response.chunk() => chunk };
            match next {
                Ok(Some(bytes)) => {
                    for part in bytes.chunks(STREAM_CHUNK_BYTES) {
                        let permit = tokio::select! { _ = cancel.cancelled() => break, permit = credits.acquire() => permit };
                        let Ok(permit) = permit else {
                            break;
                        };
                        permit.forget();
                        if channel.send(data_frame(part)).is_err() {
                            cancel.cancel();
                            break;
                        }
                    }
                }
                Ok(None) => {
                    let _ = channel.send(control_frame(FRAME_END));
                    break;
                }
                Err(_) => {
                    let _ = channel.send(control_frame(FRAME_ERROR));
                    break;
                }
            }
        }
        requests.lock().await.remove(&request.id);
    });
    Ok(head)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::{TcpListener, TcpStream},
        task::JoinHandle,
        time::timeout,
    };
    use zeroize::Zeroizing;

    const UPLOAD_ID: &str = "c4bea3cb-06bc-4e78-b4ec-608ece103b2a";
    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    async fn accept_request(listener: &TcpListener) -> (TcpStream, String) {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        loop {
            let bytes = reader.read_line(&mut headers).await.unwrap();
            assert_ne!(bytes, 0, "socket closed before the request headers");
            if bytes == 2 && headers.ends_with("\r\n") {
                return (reader.into_inner(), headers);
            }
        }
    }

    fn fixture_active(listener: &TcpListener, local: bool) -> Arc<Active> {
        let connection = crate::config::Connection {
            id: "fixture".into(),
            name: "Test hub".into(),
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            local,
            server_id: Some("fixture-server".into()),
            certificate: None,
        };
        Arc::new(Active {
            http: crate::hub::http(&connection).unwrap(),
            connection,
            key: Zeroizing::new("fixture-key".into()),
            stream_cancel: tokio_util::sync::CancellationToken::new(),
        })
    }

    async fn disconnected_hub(local: bool) -> (Arc<Active>, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let active = fixture_active(&listener, local);
        let server = tokio::spawn(async move {
            // Accept the first request but close the socket without a response.
            drop(accept_request(&listener).await);
            let (mut socket, headers) = accept_request(&listener).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            headers
        });
        (active, server)
    }

    async fn send_fixture_request(
        method: &str,
        body: bool,
        active: Arc<Active>,
        cancel: &CancellationToken,
        local_still_running: impl Future<Output = Result<(), String>>,
    ) -> Result<reqwest::Response, String> {
        let request = Request {
            id: UPLOAD_ID.into(),
            connection_id: active.connection.id.clone(),
            path: "/v1/status".into(),
            method: method.into(),
            headers: BTreeMap::from([("Accept".into(), "application/json".into())]),
            body,
        };
        let url = crate::config::endpoint(&active.connection.endpoint)
            .unwrap()
            .join(&request.path)
            .unwrap();
        let mut builder = request_builder(&active, &request, url.clone());
        if body {
            builder = builder.body("fixture body");
        }
        timeout(
            TEST_TIMEOUT,
            send_request(builder, active, &request, url, cancel, local_still_running),
        )
        .await
        .expect("request did not complete")
    }

    async fn assert_no_retry(mut server: JoinHandle<String>) {
        assert!(
            timeout(Duration::from_millis(200), &mut server)
                .await
                .is_err(),
            "the hub received a second request"
        );
        server.abort();
    }

    #[tokio::test]
    async fn disconnected_socket_is_retried_only_for_bodyless_reads() {
        for (method, body, retry) in [
            ("GET", false, true),
            ("HEAD", false, true),
            ("POST", false, false),
            ("PUT", false, false),
            ("PATCH", false, false),
            ("DELETE", false, false),
            ("GET", true, false),
        ] {
            let (active, server) = disconnected_hub(false).await;
            let response =
                send_fixture_request(method, body, active, &CancellationToken::new(), async {
                    panic!("remote requests must not poll local recovery")
                })
                .await;
            if retry {
                assert_eq!(response.unwrap().status(), reqwest::StatusCode::OK);
                let headers = timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
                assert!(headers.starts_with(&format!("{method} /v1/status HTTP/1.1\r\n")));
                assert!(headers.contains("accept: application/json\r\n"));
                assert!(headers.contains("authorization: Bearer fixture-key\r\n"));
            } else {
                assert_eq!(response.unwrap_err(), UNREACHABLE);
                assert_no_retry(server).await;
            }
        }
    }

    #[tokio::test]
    async fn disconnected_socket_client_timeout_is_not_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut active = fixture_active(&listener, true);
        Arc::get_mut(&mut active).unwrap().http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap();
        let server = tokio::spawn(async move {
            // Keep both requests open without sending response headers.
            let (_probe, _) = accept_request(&listener).await;
            let (_request, _) = accept_request(&listener).await;
            accept_request(&listener).await.1
        });

        let error = active
            .http
            .get(format!("{}/v1/status", active.connection.endpoint))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_timeout());
        assert!(!is_retryable_transport_error(&error));
        let response =
            send_fixture_request("GET", false, active, &CancellationToken::new(), async {
                panic!("a client timeout must not trigger local recovery")
            })
            .await;
        assert_eq!(response.unwrap_err(), UNREACHABLE);
        assert_no_retry(server).await;
    }

    #[tokio::test]
    async fn local_retry_proceeds_while_running_and_fails_fast_when_stopped() {
        let cancel = CancellationToken::new();
        let (active, server) = disconnected_hub(true).await;
        let response = send_fixture_request("GET", false, active, &cancel, async { Ok(()) }).await;
        assert_eq!(response.unwrap().status(), reqwest::StatusCode::OK);
        let headers = timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
        assert!(headers.contains("authorization: Bearer fixture-key\r\n"));

        let (active, server) = disconnected_hub(true).await;
        let response = send_fixture_request("GET", false, active, &cancel, async {
            Err("This device's hub isn't running".into())
        })
        .await;
        assert_eq!(response.unwrap_err(), "This device's hub isn't running");
        assert_no_retry(server).await;

        let (active, server) = disconnected_hub(true).await;
        let (started, checking) = tokio::sync::oneshot::channel();
        let (response, ()) = tokio::join!(
            send_fixture_request("GET", false, active, &cancel, async {
                started.send(()).unwrap();
                std::future::pending().await
            }),
            async {
                checking.await.unwrap();
                cancel.cancel();
            }
        );
        assert_eq!(response.unwrap_err(), "Request cancelled");
        assert_no_retry(server).await;
    }

    #[test]
    fn data_frames_prefix_the_binary_payload() {
        let tauri::ipc::InvokeResponseBody::Raw(bytes) = data_frame(&[0, 128, 255]) else {
            panic!("expected a raw data frame");
        };
        assert_eq!(bytes, [0, 0, 128, 255]);
    }

    #[test]
    fn control_frames_contain_only_their_tag() {
        for (tag, expected) in [(FRAME_END, [1]), (FRAME_ERROR, [2])] {
            let tauri::ipc::InvokeResponseBody::Raw(bytes) = control_frame(tag) else {
                panic!("expected a raw control frame");
            };
            assert_eq!(bytes, expected);
        }
    }

    #[test]
    fn upload_chunk_accepts_raw_bytes() {
        let header = HeaderValue::from_static(UPLOAD_ID);
        let body = tauri::ipc::InvokeBody::Raw(vec![0, 128, 255]);
        let (id, bytes) = parse_upload_chunk(Some(&header), &body).unwrap();
        assert_eq!(id, UPLOAD_ID);
        assert_eq!(bytes.as_ref(), &[0, 128, 255][..]);
    }

    #[test]
    fn upload_chunk_rejects_missing_or_invalid_upload_ids() {
        let invalid_uuid = HeaderValue::from_static("not-a-uuid");
        let invalid_utf8 = HeaderValue::from_bytes(&[0xff]).unwrap();
        let body = tauri::ipc::InvokeBody::Raw(vec![0]);
        for header in [None, Some(&invalid_uuid), Some(&invalid_utf8)] {
            assert_eq!(
                parse_upload_chunk(header, &body).unwrap_err(),
                "Invalid request identity"
            );
        }
    }

    #[test]
    fn upload_chunk_accepts_postmessage_fallback_json_byte_array() {
        let header = HeaderValue::from_static(UPLOAD_ID);
        let body = tauri::ipc::InvokeBody::Json(serde_json::json!([0, 128, 255]));
        let (id, bytes) = parse_upload_chunk(Some(&header), &body).unwrap();
        assert_eq!(id, UPLOAD_ID);
        assert_eq!(bytes.as_ref(), &[0, 128, 255][..]);

        let oversized = tauri::ipc::InvokeBody::Json(serde_json::Value::Array(vec![
            serde_json::Value::from(0);
            UPLOAD_CHUNK_BYTES + 1
        ]));
        assert_eq!(
            parse_upload_chunk(Some(&header), &oversized).unwrap_err(),
            "Upload chunk is too large"
        );
    }

    #[test]
    fn upload_chunk_rejects_invalid_json() {
        let header = HeaderValue::from_static(UPLOAD_ID);
        for body in [
            tauri::ipc::InvokeBody::Json(serde_json::json!({ "bytes": [0, 1] })),
            tauri::ipc::InvokeBody::Json(serde_json::json!([256])),
            tauri::ipc::InvokeBody::Json(serde_json::json!([-1])),
            tauri::ipc::InvokeBody::Json(serde_json::json!(["0"])),
        ] {
            assert_eq!(
                parse_upload_chunk(Some(&header), &body).unwrap_err(),
                "Binary upload chunk is required"
            );
        }
    }

    #[test]
    fn upload_chunk_accepts_empty_and_max_sized_raw_bytes() {
        let header = HeaderValue::from_static(UPLOAD_ID);
        let empty = tauri::ipc::InvokeBody::Raw(Vec::new());
        let (id, bytes) = parse_upload_chunk(Some(&header), &empty).unwrap();
        assert_eq!(id, UPLOAD_ID);
        assert!(bytes.is_empty());
        let max = vec![0x5a; UPLOAD_CHUNK_BYTES];
        let body = tauri::ipc::InvokeBody::Raw(max.clone());
        let (id, bytes) = parse_upload_chunk(Some(&header), &body).unwrap();
        assert_eq!(id, UPLOAD_ID);
        assert_eq!(bytes.as_ref(), max.as_slice());
    }

    #[test]
    fn upload_chunk_rejects_oversized_raw_bytes() {
        let header = HeaderValue::from_static(UPLOAD_ID);
        let body = tauri::ipc::InvokeBody::Raw(vec![0; UPLOAD_CHUNK_BYTES + 1]);
        assert_eq!(
            parse_upload_chunk(Some(&header), &body).unwrap_err(),
            "Upload chunk is too large"
        );
    }

    #[test]
    fn conditional_sticker_mutations_keep_revision_and_native_credentials() {
        for method in [reqwest::Method::PATCH, reqwest::Method::DELETE] {
            for name in ["if-match", "If-Match"] {
                let revision = format!("\"{}\"", "a".repeat(64));
                let headers = BTreeMap::from([
                    (name.into(), revision.clone()),
                    ("Idempotency-Key".into(), "saved-intent".into()),
                    ("Authorization".into(), "Bearer webview-placeholder".into()),
                    ("Host".into(), "untrusted.example".into()),
                ]);
                let request = forward_headers(
                    reqwest::Client::new()
                        .request(
                            method.clone(),
                            "http://127.0.0.1/v1/accounts/a/custom-stickers/s",
                        )
                        .bearer_auth("native-key"),
                    &headers,
                )
                .build()
                .unwrap();
                assert_eq!(request.headers()["if-match"], revision);
                assert_eq!(request.headers()["idempotency-key"], "saved-intent");
                assert_eq!(request.headers()["authorization"], "Bearer native-key");
                assert!(!request.headers().contains_key("host"));
            }
        }
    }
    #[test]
    fn paths_cannot_escape_to_another_origin_or_resource() {
        for value in [
            "https://other/v1/status",
            "//other/v1/status",
            "/v1/../secret",
            "/v1/%2e%2e/secret",
            "/v1/../../health",
            "/v1/a\\b",
            "/secrets",
        ] {
            assert!(request_path(value).is_err());
        }
        for value in [
            "/v1/status",
            "/v1/accounts/a/events/stream?after=0",
            "/health",
        ] {
            assert!(request_path(value).is_ok());
        }
    }
}
