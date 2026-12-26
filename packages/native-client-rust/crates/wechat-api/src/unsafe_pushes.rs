//! Opt-in unrecognized-push SSE stream, inbox management, and raw saved-message
//! routes (`/v1/accounts/{a}/unsafe/pushes*` and `/v1/accounts/{a}/unsafe/messages/{id}/raw`).
//!
//! All routes require `allowUnsafeProtocol = true` in `server/config.toml` and
//! a dedicated `unsafe-read` scoped token (refusing both the owner token and
//! `admin`), return `Cache-Control: no-store`, and stay hidden from the public
//! docs site and standard SDK while remaining listed in `interfaces/`.

use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use axum::http::Uri;
use wechat_core::{
    UnsafeMessageRawResponse, UnsafePushAckRequest, UnsafePushAckResponse,
    UnsafePushDetailResponse, UnsafePushListQuery, UnsafePushListResponse, UnsafePushStreamBatch,
    UnsafePushStreamCaughtUp,
};
use wechat_error::codes;

const MAX_ACK_HTTP_BODY_BYTES: usize = 4 * 1024;
const STREAM_REPLAY_CHUNK: usize = 100;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/unsafe/pushes/stream",
            get(stream_unsafe_pushes),
        )
        .api_route("/v1/accounts/{a}/unsafe/pushes", get(list_unsafe_pushes))
        .api_route("/v1/accounts/{a}/unsafe/pushes/{id}", get(get_unsafe_push))
        .api_route(
            "/v1/accounts/{a}/unsafe/pushes/{id}/ack",
            post(ack_unsafe_push),
        )
        .api_route(
            "/v1/accounts/{a}/unsafe/messages/{id}/raw",
            get(get_unsafe_message_raw),
        )
        .layer(middleware::from_fn(crate::unsafe_rpc::no_store_response))
}

/// Interface listing rows for opt-in unsafe push and raw saved-message routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/unsafe/pushes/stream",
        id: "unsafePushesStream",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Sse("UnsafePushStreamEvent"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: One-way SSE stream of unrecognized non-call pushes captured while allowUnsafeProtocol = true (kept sealed in the sidecar, never written to the official profile). Emits event: hello followed by at-least-once event: push frames for all unacknowledged pushes (inline up to 512 KiB; larger items set payloadOmitted=true). Reading or disconnecting never acknowledges a push. Handlers only see pushes this build does not handle and never override built-in processing; future releases that learn a push take over automatically.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/unsafe/pushes",
        id: "unsafePushesList",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::Type("UnsafePushListQuery"),
        response: Body::Type("UnsafePushListResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: List metadata (never raw bytes) for unrecognized non-call pushes in the account's sidecar inbox. Pre-switch skipped controls are excluded unless includeRetained=true.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/unsafe/pushes/{id}",
        id: "unsafePushGet",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("UnsafePushDetailResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: Decrypt and return the raw bytes of one unrecognized non-call push from the sidecar (returns 410 unsafe_push_expired if evicted by retention). Reading does not acknowledge the push.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/unsafe/pushes/{id}/ack",
        id: "unsafePushAck",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-read"),
        idempotency: Idempotency::No,
        request: Body::Type("UnsafePushAckRequest"),
        query: Body::None,
        response: Body::Type("UnsafePushAckResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: Explicitly and idempotently mark one unrecognized live push handled so it stops replaying on reconnect and returns to normal per-form retention bounds.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/unsafe/messages/{id}/raw",
        id: "unsafeMessageRaw",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("UnsafeMessageRawResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: Read raw stored XML/content and source metadata for one saved non-call message. Refuses recalled messages, type-50 call records, and VoIP signaling XML.",
    },
];

async fn stream_unsafe_pushes(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-read",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_READ_SCOPE_REQUIRED,
    )?;
    let core = Arc::clone(&app.core);
    let acct = a.clone();
    let (guard, mut rx, hello) = work(move || core.subscribe_unsafe_pushes(&acct)).await?;

    let stream = async_stream::stream! {
        let _listener_guard = guard;
        let _running = app.core.loop_running(wechat_core::LoopKind::UnsafePushStream);
        yield Ok::<_, std::convert::Infallible>(
            Event::default()
                .event("hello")
                .json_data(&hello)
                .expect("serializable unsafe push hello"),
        );
        let mut last_seq: Option<u64> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // Initial replay of all currently pending pushes in arrival order.
        let mut initial_done = false;
        while !initial_done {
            if stream_should_stop(&app.core, &c).await {
                return;
            }
            let pass = app.core.loop_pass(wechat_core::LoopKind::UnsafePushStream);
            let core = Arc::clone(&app.core);
            let acct = a.clone();
            let after = last_seq;
            let batch: Result<UnsafePushStreamBatch, ApiError> =
                work(move || core.pending_unsafe_push_events(&acct, after, STREAM_REPLAY_CHUNK))
                    .await;
            drop(pass);
            match batch {
                Ok(batch) => {
                    if let Some(scanned) = batch.last_scanned_seq {
                        last_seq = Some(scanned);
                    }
                    if !batch.has_more {
                        initial_done = true;
                    }
                    for item in batch.events {
                        last_seq = Some(item.item.seq);
                        yield Ok(Event::default()
                            .event("push")
                            .id(&item.item.id)
                            .json_data(&item)
                            .expect("serializable unsafe push event"));
                    }
                }
                Err(_) => {
                    yield Ok(Event::default()
                        .event("error")
                        .data("{\"error\":{\"code\":\"stream_failed\"}}"));
                    return;
                }
            }
        }
        let core = Arc::clone(&app.core);
        let acct = a.clone();
        let pending_count = work(move || core.unsafe_push_pending_count(&acct))
            .await
            .unwrap_or(0);
        let caught_up = UnsafePushStreamCaughtUp {
            pending_count,
            last_seq,
        };
        yield Ok(Event::default()
            .event("caught_up")
            .json_data(&caught_up)
            .expect("serializable unsafe push caught_up"));

        loop {
            let woke = tokio::select! {
                recv = rx.recv() => match recv {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                _ = tick.tick() => false,
            };
            if stream_should_stop(&app.core, &c).await {
                break;
            }
            if !woke {
                continue;
            }
            loop {
                let pass = app.core.loop_pass(wechat_core::LoopKind::UnsafePushStream);
                let core = Arc::clone(&app.core);
                let acct = a.clone();
                let after = last_seq;
                let batch = work(move || {
                    core.pending_unsafe_push_events(&acct, after, STREAM_REPLAY_CHUNK)
                })
                .await;
                drop(pass);
                match batch {
                    Ok(batch) => {
                        if let Some(scanned) = batch.last_scanned_seq {
                            last_seq = Some(scanned);
                        }
                        for item in batch.events {
                            last_seq = Some(item.item.seq);
                            yield Ok(Event::default()
                                .event("push")
                                .id(&item.item.id)
                                .json_data(&item)
                                .expect("serializable unsafe push event"));
                        }
                        if !batch.has_more {
                            break;
                        }
                    }
                    Err(_) => {
                        yield Ok(Event::default()
                            .event("error")
                            .data("{\"error\":{\"code\":\"stream_failed\"}}"));
                        return;
                    }
                }
            }
        }
    };

    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}

async fn stream_should_stop(core: &Arc<Core>, claims: &Claims) -> bool {
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) || !core.allows_unsafe_protocol() {
        return true;
    }
    let store = Arc::clone(&core.store);
    let claims = claims.clone();
    !work(move || Ok(claims.valid(&store)))
        .await
        .unwrap_or(false)
}

async fn list_unsafe_pushes(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-read",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_READ_SCOPE_REQUIRED,
    )?;
    let Query(query) = Query::<UnsafePushListQuery>::try_from_uri(&uri)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, codes::INVALID_REQUEST.as_str()))?;
    let core = Arc::clone(&app.core);
    let response: UnsafePushListResponse =
        work(move || core.list_unsafe_pushes(&a, &query)).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

async fn get_unsafe_push(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-read",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_READ_SCOPE_REQUIRED,
    )?;
    let core = Arc::clone(&app.core);
    let response: UnsafePushDetailResponse = work(move || core.get_unsafe_push(&a, &id)).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

async fn ack_unsafe_push(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    body: axum::body::Body,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-read",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_READ_SCOPE_REQUIRED,
    )?;
    let raw_bytes = axum::body::to_bytes(body, MAX_ACK_HTTP_BODY_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                codes::INVALID_REQUEST.as_str(),
            )
        })?;
    let input: UnsafePushAckRequest = if raw_bytes.iter().all(u8::is_ascii_whitespace) {
        UnsafePushAckRequest::default()
    } else {
        serde_json::from_slice(&raw_bytes)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, codes::INVALID_REQUEST.as_str()))?
    };
    let core = Arc::clone(&app.core);
    let response: UnsafePushAckResponse =
        work(move || core.ack_unsafe_push(&a, &id, input.outcome)).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

async fn get_unsafe_message_raw(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-read",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_READ_SCOPE_REQUIRED,
    )?;
    let core = Arc::clone(&app.core);
    let response: UnsafeMessageRawResponse =
        work(move || core.read_unsafe_message_raw(&a, &id)).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

#[cfg(test)]
#[path = "unsafe_pushes_tests.rs"]
mod tests;
