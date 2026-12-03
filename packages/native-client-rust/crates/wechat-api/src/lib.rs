//! Authenticated, account-scoped native daemon API.
mod actions;

mod calls;
#[cfg(test)]
mod calls_interface_tests;
mod contact_requests;
pub mod contracts;
mod forwards;
mod groups;
#[cfg(test)]
mod http_interface_tests;
#[cfg(test)]
mod http_route_table;
mod media;
#[cfg(test)]
mod schema_listing;
mod stickers;
use anyhow::{bail, Context, Result};
use axum::{
    extract::{DefaultBodyLimit, Extension, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive},
        IntoResponse, Response, Sse,
    },
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(all(unix, test))]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs::{self},
    io::{Read, Write},
    path::Path as FsPath,
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use wechat_core::{Core, LoginRequest};
use wechat_store::{AccessToken, Store};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    product: &'static str,
    backend: &'static str,
    version: &'static str,
    stage: &'static str,
    target: &'static str,
    api_version: u32,
    capabilities: Vec<&'static str>,
    native_login: bool,
    official_database_writes: bool,
}
/// Version of the HTTP API, reported by the status route and in the OpenAPI document.
pub const API_VERSION: u32 = 1;
pub fn version() -> Version {
    Version {
        product: "agent-wechat",
        backend: "native",
        version: env!("CARGO_PKG_VERSION"),
        stage: "supported-profile",
        target: env!("WX_TARGET"),
        api_version: API_VERSION,
        capabilities: vec![
            "serve",
            // `wx serve --exit-with-parent`, for hosts that start an owned daemon.
            "serve-exit-with-parent",
            "profile-attach",
            "profile-copy",
            "profile-read",
            "native-login",
            "official-profile-login",
            "native-sync",
            "native-push",
            "text-send",
            "quoted-text-send",
            "events",
            "scoped-tokens",
            "config",
        ]
        .into_iter()
        .filter(|capability| *capability != "official-profile-login" || cfg!(target_os = "linux"))
        .collect(),
        native_login: true,
        official_database_writes: true,
    }
}
#[derive(Clone)]
struct App {
    core: Arc<Core>,
    token_hash: [u8; 32],
    call_tickets: calls::CallSocketTickets,
}
#[derive(Clone)]
struct Claims {
    grant: Option<AccessToken>,
}
impl Claims {
    fn require(&self, account: Option<&str>, scope: &str) -> ApiResult<()> {
        if let Some(grant) = &self.grant {
            if !grant.scopes.iter().any(|s| s == scope || s == "admin")
                || account.is_some_and(|a| !grant.accounts.iter().any(|v| v == "*" || v == a))
            {
                return Err(ApiError(StatusCode::FORBIDDEN, "forbidden"));
            }
        }
        Ok(())
    }
    fn valid(&self, store: &Store) -> bool {
        match &self.grant {
            None => true,
            Some(g) => store.access_tokens().is_ok_and(|grants| {
                grants.iter().any(|t| {
                    t.id == g.id
                        && !t.revoked
                        && t.expires_at
                            .is_none_or(|e| e > wechat_store::unix_seconds())
                })
            }),
        }
    }
}
#[derive(Debug)]
struct ApiError(StatusCode, &'static str);
type ApiResult<T> = std::result::Result<T, ApiError>;
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":{"code":self.1}}))).into_response()
    }
}
impl From<anyhow::Error> for ApiError {
    #[expect(clippy::too_many_lines)]
    fn from(error: anyhow::Error) -> Self {
        let message = error.to_string();
        for (code, status) in [
            ("stale_contact_request", StatusCode::PRECONDITION_FAILED),
            ("stale_contact_privacy", StatusCode::PRECONDITION_FAILED),
            ("contact_privacy_unresolved", StatusCode::CONFLICT),
            ("contact_privacy_pending", StatusCode::CONFLICT),
            ("contact_flags_unresolved", StatusCode::CONFLICT),
            ("stale_recipient_reference", StatusCode::CONFLICT),
            ("contact_request_not_actionable", StatusCode::CONFLICT),
            ("invalid_contact_input", StatusCode::BAD_REQUEST),
            ("one_contact_change_per_request", StatusCode::BAD_REQUEST),
            ("no_contact_change", StatusCode::BAD_REQUEST),
            ("contact_snapshot_incomplete", StatusCode::CONFLICT),
            ("contact_identity_mismatch", StatusCode::CONFLICT),
            ("invalid_contact_snapshot", StatusCode::CONFLICT),
            ("contact_discovery_rejected", StatusCode::BAD_GATEWAY),
            ("invalid_recipient_reference", StatusCode::BAD_REQUEST),
            ("invalid_contact_request_id", StatusCode::BAD_REQUEST),
            ("invalid_contact_idempotency_key", StatusCode::BAD_REQUEST),
            ("invalid_contact_card_request", StatusCode::BAD_REQUEST),
            ("unsupported_contact_card_target", StatusCode::BAD_REQUEST),
            ("invalid_forward_request", StatusCode::BAD_REQUEST),
            ("forward_source_thread_mismatch", StatusCode::BAD_REQUEST),
            ("unsupported_forward_message_type", StatusCode::BAD_REQUEST),
            ("unsupported_combine_message_type", StatusCode::BAD_REQUEST),
            ("forward_disabled", StatusCode::FORBIDDEN),
            ("forbidden", StatusCode::FORBIDDEN),
            ("forward_media_unavailable", StatusCode::CONFLICT),
            ("forward_payload_too_large", StatusCode::PAYLOAD_TOO_LARGE),
            ("forward_not_found", StatusCode::NOT_FOUND),
            ("message_not_found", StatusCode::NOT_FOUND),
            ("contact_not_found", StatusCode::NOT_FOUND),
            ("contact_card_avatar_unavailable", StatusCode::NOT_FOUND),
            ("sticker_preparation_not_found", StatusCode::NOT_FOUND),
            ("custom_sticker_not_found", StatusCode::NOT_FOUND),
            ("sticker_revision_mismatch", StatusCode::PRECONDITION_FAILED),
            ("invalid_sticker_id", StatusCode::BAD_REQUEST),
            ("invalid_sticker_pack_id", StatusCode::BAD_REQUEST),
            ("invalid_language", StatusCode::BAD_REQUEST),
            ("invalid_sticker_placement", StatusCode::BAD_REQUEST),
            ("sticker_preparation_not_available", StatusCode::CONFLICT),
            ("sticker_source_message_mismatch", StatusCode::BAD_REQUEST),
            ("invalid_sticker_source", StatusCode::BAD_REQUEST),
            ("sticker_preparation_expired", StatusCode::GONE),
            ("sticker_source_size_limit", StatusCode::PAYLOAD_TOO_LARGE),
            ("source_size_limit", StatusCode::PAYLOAD_TOO_LARGE),
            ("upload_in_use", StatusCode::CONFLICT),
            ("sticker_trim_invalid", StatusCode::BAD_REQUEST),
            ("invalid_sticker_download", StatusCode::BAD_REQUEST),
            ("sticker_pack_not_added", StatusCode::CONFLICT),
            ("sticker_source_unavailable", StatusCode::CONFLICT),
            (
                "unsupported_sticker_send_format",
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ),
            ("sticker_pack_detail_rejected", StatusCode::BAD_GATEWAY),
        ] {
            if message == code {
                return Self(status, code);
            }
        }
        if message == "mention_all_forbidden" {
            return Self(StatusCode::FORBIDDEN, "mention_all_forbidden");
        }
        if message == "unsupported_simulator_operation" {
            return Self(
                StatusCode::NOT_IMPLEMENTED,
                "unsupported_simulator_operation",
            );
        }
        for code in [
            "invalid_auto_download_limit",
            "invalid_group_identity",
            "invalid_group_text",
            "invalid_group_members",
            "invalid_group_idempotency_key",
            "invalid_quote_reference",
            "invalid_quote_request",
            "invalid_mentions",
            "invalid_mention_text",
            "mentions_require_group",
            "unsupported_quote_type",
        ] {
            if message == code {
                return Self(StatusCode::BAD_REQUEST, code);
            }
        }
        for code in [
            "ordinary_group_required",
            "ordinary_contact_required",
            "ordinary_thread_required",
            "thread_session_unavailable",
            "thread_pinning_unavailable",
            "contact_snapshot_unavailable",
            "group_contact_unavailable",
            "group_state_incomplete",
            "quote_target_mismatch",
            "quote_target_ambiguous",
            "quote_content_unavailable",
            "quote_sender_unavailable",
            "mention_member_unavailable",
            "mention_group_membership_unavailable",
            "mention_all_permission_unavailable",
        ] {
            if message == code {
                return Self(StatusCode::CONFLICT, code);
            }
        }
        if message == "quote_target_unavailable" {
            return Self(StatusCode::NOT_FOUND, "quote_target_unavailable");
        }
        // Remote message metadata failures are media errors. Never diagnose
        // these as a local profile/schema mismatch through the broad fallback.
        for code in [
            "unsupported_application_media",
            "unsupported_attachment_encryption",
            "unsupported_attachment_transport",
            "media_metadata_invalid",
            "media_metadata_limit",
            "media_metadata_unavailable",
            "media_key_missing",
            "sticker_metadata_invalid",
            "sticker_source_not_allowed",
            "tp_media_source_not_allowed",
        ] {
            if error.chain().any(|cause| cause.to_string() == code) {
                return Self(StatusCode::CONFLICT, code);
            }
        }
        // Admission attaches a stable public code while retaining its typed
        // profile cause. Prefer that code over the general profile fallback.
        for code in [
            "account_database_password_mismatch",
            "profile_database_unavailable",
            "profile_changed_during_login",
            "profile_resource_limit",
            "profile_keys_unavailable",
        ] {
            if message == code {
                return Self(StatusCode::CONFLICT, code);
            }
        }
        for code in ["profile_cipher_unavailable", "profile_io_failed"] {
            if message == code {
                return Self(StatusCode::SERVICE_UNAVAILABLE, code);
            }
        }
        if let Some(profile) = error.downcast_ref::<wechat_profile::ProfileError>() {
            use wechat_profile::ProfileError::*;
            return match profile {
                NotCached => Self(StatusCode::NOT_FOUND, "media_not_cached"),
                CursorExpired => Self(StatusCode::CONFLICT, "cursor_expired"),
                ImageQualityUnavailable => Self(StatusCode::CONFLICT, "image_quality_unavailable"),
                InvalidQuery | InvalidCursor => Self(StatusCode::BAD_REQUEST, "invalid_request"),
                _ => Self(StatusCode::CONFLICT, "profile_unavailable"),
            };
        }
        for code in [
            "official_profile_not_found",
            "official_profile_ambiguous",
            "official_profile_in_use",
            "official_profile_overlaps_store",
            "official_profile_inventory_limit",
            "account_profile_mismatch",
            "profile_database_password_required",
        ] {
            if message == code {
                return Self(StatusCode::CONFLICT, code);
            }
        }
        if message == "official_profile_path_must_be_absolute" {
            return Self(
                StatusCode::BAD_REQUEST,
                "official_profile_path_must_be_absolute",
            );
        }
        for (needle, status, code) in [
            (
                "media_identity_unavailable",
                StatusCode::CONFLICT,
                "media_identity_unavailable",
            ),
            (
                "media_source_changed",
                StatusCode::CONFLICT,
                "media_source_changed",
            ),
            ("message_recalled", StatusCode::GONE, "message_recalled"),
            (
                "recall_identity_mismatch",
                StatusCode::CONFLICT,
                "recall_identity_mismatch",
            ),
            (
                "invalid_recall_server_id",
                StatusCode::BAD_REQUEST,
                "invalid_recall_server_id",
            ),
            (
                "operation_cannot_cancel",
                StatusCode::CONFLICT,
                "operation_cannot_cancel",
            ),
            (
                "recall_target_changed",
                StatusCode::CONFLICT,
                "recall_target_changed",
            ),
            (
                "recall_target_unavailable",
                StatusCode::CONFLICT,
                "recall_target_unavailable",
            ),
            (
                "invalid_recall_request",
                StatusCode::BAD_REQUEST,
                "invalid_recall_request",
            ),
            (
                "unsupported_media_variant",
                StatusCode::CONFLICT,
                "media_variant_unavailable",
            ),
            (
                "media_asset_not_found",
                StatusCode::NOT_FOUND,
                "media_asset_not_found",
            ),
            (
                "media_not_cached",
                StatusCode::NOT_FOUND,
                "media_not_cached",
            ),
            (
                "media_preview_unavailable",
                StatusCode::NOT_FOUND,
                "media_preview_unavailable",
            ),
            (
                "media_not_available",
                StatusCode::CONFLICT,
                "media_not_available",
            ),
            (
                "media_encoder_unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
                "media_encoder_unavailable",
            ),
            (
                "media_metadata_unavailable",
                StatusCode::CONFLICT,
                "media_metadata_unavailable",
            ),
            (
                "unsupported_media",
                StatusCode::CONFLICT,
                "unsupported_media",
            ),
            (
                "account_alias_conflict",
                StatusCode::CONFLICT,
                "account_alias_conflict",
            ),
            (
                "account_identity_mismatch",
                StatusCode::CONFLICT,
                "account_identity_mismatch",
            ),
            (
                "account_database_password_mismatch",
                StatusCode::CONFLICT,
                "account_database_password_mismatch",
            ),
            (
                "account_device_mismatch",
                StatusCode::CONFLICT,
                "account_device_mismatch",
            ),
            (
                "profile_identity_unavailable",
                StatusCode::CONFLICT,
                "profile_identity_unavailable",
            ),
            (
                "pagination_cursor_expired",
                StatusCode::CONFLICT,
                "pagination_cursor_expired",
            ),
            ("invalid_cursor", StatusCode::BAD_REQUEST, "invalid_cursor"),
            (
                "pagination_capacity_exceeded",
                StatusCode::SERVICE_UNAVAILABLE,
                "pagination_capacity_exceeded",
            ),
            (
                "account not found",
                StatusCode::NOT_FOUND,
                "account_not_found",
            ),
            ("no rows", StatusCode::NOT_FOUND, "not_found"),
            (
                "account_sign_out_required",
                StatusCode::CONFLICT,
                "account_sign_out_required",
            ),
            ("auth_required", StatusCode::CONFLICT, "auth_required"),
            (
                "profile_keys_missing",
                StatusCode::CONFLICT,
                "profile_keys_missing",
            ),
            (
                "idempotency_conflict",
                StatusCode::CONFLICT,
                "idempotency_conflict",
            ),
            (
                "idempotency_key_expired",
                StatusCode::CONFLICT,
                "idempotency_key_expired",
            ),
            ("operation_expired", StatusCode::GONE, "operation_expired"),
            (
                "read_state_conflict",
                StatusCode::CONFLICT,
                "read_state_conflict",
            ),
            (
                "event_cursor_expired",
                StatusCode::GONE,
                "event_cursor_expired",
            ),
            (
                "operation_in_progress",
                StatusCode::CONFLICT,
                "operation_in_progress",
            ),
            (
                "login_challenge_unavailable",
                StatusCode::NOT_FOUND,
                "login_challenge_unavailable",
            ),
            (
                "media_job_not_retryable",
                StatusCode::CONFLICT,
                "media_job_not_retryable",
            ),
            (
                "media_queue_full",
                StatusCode::SERVICE_UNAVAILABLE,
                "media_queue_full",
            ),
            ("voice_cancelled", StatusCode::GONE, "voice_cancelled"),
            ("media_cancelled", StatusCode::GONE, "media_cancelled"),
            ("unsupported", StatusCode::CONFLICT, "unsupported_profile"),
            ("not supported", StatusCode::CONFLICT, "unsupported_profile"),
            ("invalid", StatusCode::BAD_REQUEST, "invalid_request"),
        ] {
            if message.to_lowercase().contains(needle) {
                return Self(status, code);
            }
        }
        Self(StatusCode::INTERNAL_SERVER_ERROR, "operation_failed")
    }
}
fn parse_call_socket_ticket_route(
    method: &axum::http::Method,
    uri: &axum::http::Uri,
) -> Option<(
    String,
    wechat_core::call_types::CallTicketSocket,
    Option<String>,
    String,
)> {
    if method != axum::http::Method::GET {
        return None;
    }
    let rest = uri.path().strip_prefix("/v1/accounts/")?;
    let (account, tail) = rest.split_once('/')?;
    if account.is_empty() {
        return None;
    }
    let (socket, call_id) = if tail == "calls/socket" {
        (wechat_core::call_types::CallTicketSocket::Control, None)
    } else if let Some(mid) = tail
        .strip_prefix("calls/")
        .and_then(|s| s.strip_suffix("/media"))
    {
        if mid.is_empty()
            || mid.len() > 200
            || !mid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        {
            return None;
        }
        (
            wechat_core::call_types::CallTicketSocket::Media,
            Some(mid.to_owned()),
        )
    } else {
        return None;
    };
    let query = uri.query()?;
    let mut found = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "ticket" {
                if found.is_some() {
                    return None;
                }
                found = Some(v.to_owned());
            }
        }
    }
    let ticket = found?;
    Some((account.to_owned(), socket, call_id, ticket))
}

async fn authorize(State(app): State<App>, mut request: Request, next: Next) -> Response {
    if request.method() == axum::http::Method::GET && request.uri().path() == "/health" {
        return next.run(request).await;
    }
    let claims = if let Some(token) = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
    {
        if token.len() > 1024 {
            return ApiError(StatusCode::UNAUTHORIZED, "unauthorized").into_response();
        }
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        if bool::from(digest.ct_eq(&app.token_hash)) {
            Some(Claims { grant: None })
        } else {
            let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
            app.core
                .store
                .access_tokens()
                .ok()
                .and_then(|tokens| {
                    tokens.into_iter().find(|t| {
                        !t.revoked
                            && t.expires_at
                                .is_none_or(|e| e > wechat_store::unix_seconds())
                            && bool::from(t.digest.as_bytes().ct_eq(hash.as_bytes()))
                    })
                })
                .map(|grant| Claims { grant: Some(grant) })
        }
    } else if request.headers().get("authorization").is_none() {
        parse_call_socket_ticket_route(request.method(), request.uri()).and_then(
            |(account, socket, call_id, ticket)| {
                let canonical = app.core.store.resolve_account(&account).unwrap_or(account);
                let claims =
                    app.call_tickets
                        .consume(&ticket, &canonical, socket, call_id.as_deref())?;
                claims.valid(&app.core.store).then_some(claims)
            },
        )
    } else {
        None
    };
    let Some(claims) = claims else {
        return ApiError(StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    request.extensions_mut().insert(claims);
    if let Some(rest) = request.uri().path().strip_prefix("/v1/accounts/") {
        let (name, tail) = rest
            .split_once('/')
            .map(|(name, tail)| (name, format!("/{tail}")))
            .unwrap_or((rest, String::new()));
        if let Ok(canonical) = app.core.store.resolve_account(name) {
            if canonical != name {
                let query = request
                    .uri()
                    .query()
                    .map(|q| format!("?{q}"))
                    .unwrap_or_default();
                if let Ok(uri) = format!("/v1/accounts/{canonical}{tail}{query}").parse() {
                    *request.uri_mut() = uri;
                }
            }
        }
    }
    next.run(request).await
}
async fn work<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "worker_failed"))?
        .map_err(Into::into)
}
fn timed_response(response: impl IntoResponse, timing: wechat_core::ReadTimings) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        "server-timing",
        timing.server_timing().parse().expect("fixed timing header"),
    );
    response
}

fn checked<T: serde::de::DeserializeOwned>(value: Value) -> ApiResult<Json<Value>> {
    Ok(Json(contracts::checked::<T>(value).map_err(|_| {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "invalid_server_response")
    })?))
}
// Lifecycle requests require the owner token and bind to the current store generation.
async fn shutdown_daemon(
    State(app): State<App>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    if claims.grant.is_some() {
        return Err(ApiError(StatusCode::FORBIDDEN, "owner_token_required"));
    }
    if body["pid"].as_u64() != Some(std::process::id() as u64)
        || body["serverId"] != app.core.store.server_id
        || body["ownershipGeneration"] != app.core.ownership_generation
    {
        return Err(ApiError(StatusCode::CONFLICT, "daemon_ownership_mismatch"));
    }
    app.core.shutdown_gracefully().await;
    Ok(Json(json!({"state":"stopping","logout":false})))
}
async fn status(State(app): State<App>, Extension(c): Extension<Claims>) -> ApiResult<Json<Value>> {
    c.require(None, "read")?;
    let mut identity = version();
    if app.core.upstream_kind() == wechat_core::upstream::UpstreamKind::Simulator {
        identity.backend = "simulator";
        identity.native_login = false;
        identity.capabilities = vec![
            "serve",
            "simulator-login",
            "simulator-sync",
            "simulator-push",
            "text-send",
            "events",
            "scoped-tokens",
        ];
    }
    checked::<contracts::NativeStatus>(
        json!({"serverId":app.core.store.server_id,"dataDir":app.core.store.root,"pid":std::process::id(),"ownershipGeneration":app.core.ownership_generation,"version":identity,"state":"ready"}),
    )
}
async fn accounts(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    c.require(None, "read")?;
    let records = app.core.store.accounts()?;
    let mut items = vec![];
    for account in records {
        if c.require(Some(&account.id), "read").is_ok() {
            items.push(app.core.account_status(&account.id)?);
        }
    }
    Ok(Json(json!({"items":items})))
}
/// Request to register a new account.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateAccountRequest {
    /// Account ID. Omit it and the daemon generates one.
    id: Option<String>,
    /// A friendly name that can be used in place of the ID.
    alias: Option<String>,
}
async fn create_account(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Json(input): Json<CreateAccountRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(None, "admin")?;
    if c.grant
        .as_ref()
        .is_some_and(|g| !g.accounts.iter().any(|s| s == "*"))
    {
        return Err(ApiError(StatusCode::FORBIDDEN, "forbidden"));
    }
    let id = input
        .id
        .unwrap_or_else(|| format!("account-{}", rand::random::<u64>()));
    let account = app
        .core
        .create_account_with_alias(&id, input.alias.as_deref())?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(account).map_err(anyhow::Error::from)?),
    ))
}
async fn remove_account(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<contracts::NativeAccountRemovalRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    if input.confirm_account_id != a {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "account_confirmation_mismatch",
        ));
    }
    app.core.remove_account(&a).await?;
    checked::<contracts::NativeAccountRemoval>(
        json!({"accountId": a, "removed": true, "filesRetained": true}),
    )
}
async fn prepare_official_profile(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Json(input): Json<wechat_core::OfficialProfileRequest>,
) -> ApiResult<Json<wechat_core::OfficialProfileSelection>> {
    c.require(None, "admin")?;
    if c.grant
        .as_ref()
        .is_some_and(|g| !g.accounts.iter().any(|s| s == "*"))
    {
        return Err(ApiError(StatusCode::FORBIDDEN, "forbidden"));
    }
    Ok(Json(app.core.prepare_official_profile(input).await?))
}
async fn account(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.account_status(&a)?))
}
async fn login(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<LoginRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "login")?;
    let key = if headers.contains_key("idempotency-key") {
        Some(idempotency_key(&headers)?)
    } else {
        None
    };
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(app.core.login_keyed(&a, input, key).await?)
                .map_err(anyhow::Error::from)?,
        )?,
    ))
}
fn require_operation_scope(claims: &Claims, account: &str, kind: &str) -> ApiResult<()> {
    if kind == "message_forward" {
        claims.require(Some(account), "read")?;
        claims.require(Some(account), "send")?;
        return Ok(());
    }
    claims.require(
        Some(account),
        match kind {
            "login" | "logout" | "forget_credentials" => "login",
            "media-writeback" => "media",
            "message_recall" => "send",
            "sync" | "metadata" => "read",
            _ => "admin",
        },
    )
}
async fn operation(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")
        .or_else(|_| c.require(Some(&a), "login"))
        .or_else(|_| c.require(Some(&a), "media"))
        .or_else(|_| c.require(Some(&a), "send"))?;
    let op = app.core.store.operation(&a, &id)?;
    require_operation_scope(&c, &a, &op.kind)?;
    checked::<contracts::NativeOperation>(serde_json::to_value(op).map_err(anyhow::Error::from)?)
}
async fn cancel(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")
        .or_else(|_| c.require(Some(&a), "login"))
        .or_else(|_| c.require(Some(&a), "media"))
        .or_else(|_| c.require(Some(&a), "send"))?;
    let current = app.core.store.operation(&a, &id)?;
    require_operation_scope(&c, &a, &current.kind)?;
    checked::<contracts::NativeOperation>(
        serde_json::to_value(app.core.cancel_operation(&a, &id)?).map_err(anyhow::Error::from)?,
    )
}
async fn qr(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<QrQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "login")?;
    if q.generation.is_some_and(|expected| {
        app.core
            .store
            .operation(&a, &id)
            .ok()
            .and_then(|op| op.result["qrGeneration"].as_u64())
            .is_none_or(|current| current != expected)
    }) {
        return Err(ApiError(StatusCode::CONFLICT, "login_challenge_superseded"));
    }
    Ok((
        [("content-type", "image/png"), ("cache-control", "no-store")],
        app.core.qr(&a, &id)?,
    )
        .into_response())
}
/// Options for fetching a login QR code.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct QrQuery {
    /// Only return the QR code if it is still this generation. A newer code
    /// fails with `login_challenge_superseded`.
    generation: Option<u64>,
}
async fn disconnect(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "login")?;
    app.core.disconnect(&a)?;
    Ok(Json(json!({"state":"disconnected","trustRetained":true})))
}
async fn local_logout(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "login")?;
    app.core.logout_local(&a)?;
    Ok(Json(
        json!({"state":"logged_out","serverRevocation":"not_requested"}),
    ))
}
async fn sync(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "login")?;
    Ok(Json(
        serde_json::to_value(app.core.sync_operation(&a)?).map_err(anyhow::Error::from)?,
    ))
}
/// Paging and filter options for list routes.
#[derive(Clone, Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageQuery {
    /// Items per page, from 1 to 200.
    limit: Option<usize>,
    /// The `nextCursor` of the previous page, up to 8192 characters. Send it
    /// with the same query.
    cursor: Option<String>,
    /// Text to search for, up to 256 characters. The name `query` is accepted too.
    #[serde(alias = "query")]
    search: Option<String>,
    /// Only list chats of this kind: `direct`, `group` or `system`.
    kind: Option<String>,
    /// Contact lists only: friend (default), non_contact, unknown, or all cached people.
    relation: Option<String>,
}
impl PageQuery {
    fn catalog(&self) -> ApiResult<wechat_core::CatalogQuery> {
        self.profile()?;
        if self
            .kind
            .as_ref()
            .is_some_and(|k| !matches!(k.as_str(), "direct" | "group" | "system"))
        {
            return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_request"));
        }
        Ok(wechat_core::CatalogQuery {
            limit: self.limit,
            cursor: self.cursor.clone(),
            search: self.search.clone(),
            thread_kind: self.kind.clone(),
            relation: self.relation.clone(),
        })
    }
    fn profile(&self) -> ApiResult<wechat_profile::ListQuery> {
        if self.limit.is_some_and(|v| v == 0 || v > 200)
            || self.cursor.as_ref().is_some_and(|v| v.len() > 8192)
            || self.search.as_ref().is_some_and(|v| v.len() > 256)
        {
            return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_request"));
        }
        Ok(wechat_profile::ListQuery {
            limit: self.limit,
            cursor: self.cursor.clone(),
            search: self.search.clone(),
        })
    }
}
macro_rules! listing {
    ($name:ident,$method:ident) => {
        async fn $name(
            State(app): State<App>,
            Extension(c): Extension<Claims>,
            Path(a): Path<String>,
            Query(q): Query<PageQuery>,
        ) -> ApiResult<Response> {
            c.require(Some(&a), "read")?;
            let q = q.catalog()?;
            let (value, timing) = app
                .core
                .read_timed(&a.clone(), move |core| {
                    core.catalog_page(&a, stringify!($method), None, &q)
                })
                .await
                .map_err(ApiError::from)?;
            let value = match stringify!($method) {
                "threads" => checked::<contracts::NativePage<contracts::NativeThread>>(value),
                "contacts" => checked::<contracts::NativePage<contracts::NativeContact>>(value),
                "groups" => checked::<contracts::NativePage<contracts::NativeGroup>>(value),
                _ => Err(ApiError(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "invalid_server_response",
                )),
            }?;
            Ok(timed_response(value, timing))
        }
    };
}
listing!(threads, threads);
listing!(contacts, contacts);
listing!(groups, groups);
async fn schema(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(
        app.core
            .read(&a.clone(), move |core| core.profile_schema(&a))
            .await
            .map_err(ApiError::from)?,
    ))
}
async fn members(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, room)): Path<(String, String)>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    Ok(Json(contracts::checked::<
        contracts::NativePage<contracts::NativeGroupMember>,
    >(
        app.core
            .read(&a.clone(), move |core| {
                core.catalog_page(&a, "members", Some(&room), &q)
            })
            .await
            .map_err(ApiError::from)?,
    )?))
}
async fn messages(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, thread)): Path<(String, String)>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    let (value, timing) = app
        .core
        .read_timed(&a.clone(), move |core| {
            core.catalog_page(&a, "messages", Some(&thread), &q)
        })
        .await
        .map_err(ApiError::from)?;
    Ok(timed_response(
        checked::<contracts::NativePage<contracts::NativeMessage>>(value)?,
        timing,
    ))
}
async fn archive_messages(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    checked::<contracts::NativePage<contracts::NativeMessage>>(
        app.core
            .read(&a.clone(), move |core| {
                core.catalog_page(&a, "messages", None, &q)
            })
            .await
            .map_err(ApiError::from)?,
    )
}
async fn message(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    checked::<contracts::NativeMessage>(
        app.core
            .read(&a.clone(), move |core| core.message(&a, &id))
            .await
            .map_err(ApiError::from)?,
    )
}
async fn avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let media = app
        .core
        .read(&a.clone(), move |core| core.avatar(&a, &id))
        .await
        .map_err(ApiError::from)?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-store".into()),
        ],
        media.bytes,
    )
        .into_response())
}
/// Options for fetching a saved image.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MediaQuery {
    /// `best` (the default), `original`, `standard` or `thumbnail`.
    quality: Option<String>,
}
async fn image(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let quality = match q.quality.as_deref().unwrap_or("best") {
        "best" => wechat_profile::ImageQuality::Best,
        "original" => wechat_profile::ImageQuality::Original,
        "standard" => wechat_profile::ImageQuality::Standard,
        "thumbnail" => wechat_profile::ImageQuality::Thumbnail,
        _ => return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_quality")),
    };
    let media = app
        .core
        .read(&a.clone(), move |core| core.image(&a, &id, quality))
        .await
        .map_err(ApiError::from)?;
    Ok((
        [
            ("content-type", media.media.media_type),
            ("cache-control", "private, no-store".into()),
            (
                "x-wechat-image-quality",
                serde_json::to_value(media.quality)
                    .map_err(anyhow::Error::from)?
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
            ),
        ],
        media.media.bytes,
    )
        .into_response())
}
async fn card_avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let media = app
        .core
        .message_card_avatar(&a, &id)
        .await
        .map_err(ApiError::from)?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-store".into()),
        ],
        media.bytes,
    )
        .into_response())
}
/// Request to look up one or two contacts live on WeChat.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ContactLookupRequest {
    /// One or two distinct contact IDs to look up.
    ids: Vec<String>,
}
async fn lookup_contacts(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<ContactLookupRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.lookup_contacts(&a, input.ids).await?))
}
/// Options for looking up one group.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RoomQuery {
    /// The member-list version you already know. Defaults to 0.
    #[serde(default)]
    version: u32,
}
async fn lookup_room(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, room)): Path<(String, String)>,
    Query(q): Query<RoomQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.lookup_room(&a, &room, q.version).await?))
}
async fn recover_projection(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    // Core serializes recovery with background replay of the same journal.
    Ok(Json(app.core.recover_projection_online(&a).await?))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TextSend {
    thread_id: String,
    text: String,
    #[serde(default)]
    quote: Option<wechat_core::QuoteSendReference>,
    #[serde(default)]
    mentions: Option<wechat_core::TextMentions>,
}
fn idempotency_key(headers: &HeaderMap) -> ApiResult<&str> {
    let key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or(ApiError(
            StatusCode::BAD_REQUEST,
            "idempotency_key_required",
        ))?;
    if key.is_empty() || key.len() > 200 || !key.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
    {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_idempotency_key"));
    }
    Ok(key)
}
async fn send_status(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "send")?;
    let value = match app.core.store.send(&a, &id) {
        Ok(send) => serde_json::to_value(send),
        Err(_) => serde_json::to_value(app.core.media_job(&a, &id)?),
    };
    Ok(Json(value.map_err(anyhow::Error::from)?))
}

async fn read_state(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, thread)): Path<(String, String)>,
    Json(input): Json<contracts::NativeReadRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read-state")?;
    let result = app
        .core
        .mark_thread_read(&a, &thread, &input.expected_version)
        .await?;
    Ok(Json(result))
}
/// Options for reading the event log or stream.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EventQuery {
    /// Return events after this cursor, a decimal string. Defaults to 0, which returns
    /// `event_cursor_expired` once older events have been dropped; use `newest` to start at the end.
    #[serde(default)]
    after: Option<String>,
    /// Events per JSON page. Defaults to 100. The stream ignores it.
    limit: Option<usize>,
    /// True to start at the end of the log instead of a cursor: a JSON page holds the most recent
    /// events, oldest first, and its `nextCursor` is the newest event's cursor; the stream sends
    /// only events added after it connects, unless a `Last-Event-ID` header resumes it. Cannot be
    /// combined with `after`.
    #[serde(default)]
    newest: bool,
}
impl EventQuery {
    fn checked(&self) -> ApiResult<()> {
        if self.newest && self.after.is_some() {
            return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_request"));
        }
        Ok(())
    }
}
fn decimal(value: Option<&str>) -> ApiResult<i64> {
    let v = value.unwrap_or("0");
    if v.is_empty() || v.len() > 19 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_cursor"));
    }
    v.parse()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_cursor"))
}
async fn events(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Query(q): Query<EventQuery>,
) -> ApiResult<Response> {
    if headers
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|part| part.trim().split(';').next() == Some("text/event-stream"))
        })
    {
        return stream(State(app), Extension(c), Path(a), headers, Query(q)).await;
    }
    c.require(Some(&a), "read")?;
    q.checked()?;
    let after = decimal(q.after.as_deref())?;
    let limit = q.limit.unwrap_or(100);
    let items = if q.newest {
        app.core.store.newest_events(&a, limit)?
    } else {
        app.core.store.events(&a, after, limit)?
    };
    Ok(Json(
        json!({"items":items,"nextCursor":items.last().map(|v|v.cursor.clone()).unwrap_or_else(||after.to_string())}),
    ).into_response())
}
async fn stream(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Query(q): Query<EventQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "read")?;
    q.checked()?;
    let last = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    // A reconnecting EventSource sends Last-Event-ID, which outranks `newest`.
    let mut after = match q.after.as_deref().or(last) {
        None if q.newest => app
            .core
            .store
            .event_boundary(&a)?
            .parse()
            .context("event boundary unreadable")?,
        cursor => decimal(cursor)?,
    };
    app.core.store.events(&a, after, 1)?;
    let events = async_stream::stream! {
        yield Ok::<_,std::convert::Infallible>(Event::default().comment("connected"));
        loop {
        if app.core.stopping.load(std::sync::atomic::Ordering::SeqCst)||!c.valid(&app.core.store){break;}
        match app.core.store.events(&a,after,100){Ok(items)=>for item in items {after=item.cursor.parse().unwrap_or(after);yield Ok::<_,std::convert::Infallible>(Event::default().id(&item.cursor).json_data(&item).expect("serializable event"));},Err(_)=>{yield Ok(Event::default().event("error").data("{\"error\":{\"code\":\"event_cursor_expired\"}}"));break;}}
        tokio::time::sleep(Duration::from_millis(500)).await;
    }};
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}
/// Request to record how far a consumer has read the events.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EventAckRequest {
    /// The cursor of the last event the consumer has handled, a decimal string.
    cursor: String,
}
async fn ack(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, consumer)): Path<(String, String)>,
    Json(input): Json<EventAckRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    app.core
        .store
        .acknowledge(&a, &consumer, decimal(Some(&input.cursor))?)?;
    Ok(Json(
        json!({"cursor":input.cursor,"messageReadStateChanged":false}),
    ))
}
/// Request to issue an API token.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TokenRequest {
    /// A label for the token.
    name: String,
    /// Account IDs the token can use, or `*` for every account.
    accounts: Vec<String>,
    /// Scopes the token grants: `read`, `send`, `media`, `login`, `calls`, `admin` and so on.
    scopes: Vec<String>,
    /// Unix time in seconds when the token stops working. Omit it for no expiry.
    expires_at: Option<i64>,
}
async fn issue_token(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Json(input): Json<TokenRequest>,
) -> ApiResult<Json<Value>> {
    if c.grant.is_some() {
        return Err(ApiError(StatusCode::FORBIDDEN, "owner_token_required"));
    }
    use rand::RngCore;
    let mut bytes = [0; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
    let grant = app.core.store.issue_token(
        &input.name,
        &hash,
        &input.accounts,
        &input.scopes,
        input.expires_at,
    )?;
    Ok(Json(json!({"token":token,"grant":grant})))
}
async fn tokens(State(app): State<App>, Extension(c): Extension<Claims>) -> ApiResult<Json<Value>> {
    if c.grant.is_some() {
        return Err(ApiError(StatusCode::FORBIDDEN, "owner_token_required"));
    }
    Ok(Json(json!({"items":app.core.store.access_tokens()?})))
}
async fn revoke_token(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if c.grant.is_some() {
        return Err(ApiError(StatusCode::FORBIDDEN, "owner_token_required"));
    }
    Ok(Json(json!({"revoked":app.core.store.revoke_token(&id)?})))
}
/// Registers a route. Test builds also record its path, so a test can prove the
/// route table behind `interfaces/http/routes.txt` lists every route.
trait ApiRoute {
    fn api_route(self, path: &'static str, methods: axum::routing::MethodRouter<App>) -> Self;
}
impl ApiRoute for Router<App> {
    fn api_route(self, path: &'static str, methods: axum::routing::MethodRouter<App>) -> Self {
        #[cfg(test)]
        recorded_routes::record(path);
        self.route(path, methods)
    }
}
#[cfg(test)]
mod recorded_routes {
    use std::cell::RefCell;
    thread_local! {
        static PATHS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    pub(crate) fn record(path: &'static str) {
        PATHS.with(|paths| paths.borrow_mut().push(path));
    }
    /// Builds with a clean record and returns the paths registered meanwhile.
    pub(crate) fn capture<T>(build: impl FnOnce() -> T) -> (T, Vec<&'static str>) {
        PATHS.with(|paths| paths.borrow_mut().clear());
        let built = build();
        (
            built,
            PATHS.with(|paths| std::mem::take(&mut *paths.borrow_mut())),
        )
    }
}
fn call_routes() -> Router<App> {
    calls::routes()
}
pub fn router(core: Arc<Core>, token: &str) -> Router {
    let app = App {
        core,
        token_hash: Sha256::digest(token.as_bytes()).into(),
        call_tickets: calls::CallSocketTickets::default(),
    };
    let routes = Router::new()
        .api_route("/health", get(|| async { Json(json!({"status":"ok"})) }))
        .api_route("/v1/status", get(status))
        .api_route("/v1/daemon/shutdown", post(shutdown_daemon))
        .api_route("/v1/tokens", get(tokens).post(issue_token))
        .api_route("/v1/access-tokens", get(tokens).post(issue_token))
        .api_route("/v1/tokens/{id}", axum::routing::delete(revoke_token))
        .api_route(
            "/v1/access-tokens/{id}",
            axum::routing::delete(revoke_token),
        )
        .api_route("/v1/accounts", get(accounts).post(create_account))
        .api_route("/v1/profiles/official", post(prepare_official_profile))
        .api_route(
            "/v1/accounts/{a}",
            get(account)
                .patch(actions::update_account)
                .delete(remove_account),
        )
        .api_route("/v1/accounts/{a}/schema", get(schema))
        .api_route(
            "/v1/accounts/{a}/projection/recover",
            post(recover_projection),
        )
        .api_route("/v1/accounts/{a}/contacts/lookup", post(lookup_contacts))
        .api_route("/v1/accounts/{a}/groups/{room}/lookup", get(lookup_room))
        .api_route("/v1/accounts/{a}/auth/login", post(login))
        .api_route("/v1/accounts/{a}/auth/disconnect", post(disconnect))
        .api_route("/v1/accounts/{a}/auth/logout-local", post(local_logout))
        .api_route(
            "/v1/accounts/{a}/operations/{id}",
            get(operation).delete(cancel),
        )
        .api_route("/v1/accounts/{a}/operations/{id}/qr", get(qr))
        .api_route("/v1/accounts/{a}/sync", post(sync))
        .api_route("/v1/accounts/{a}/threads", get(threads))
        .api_route("/v1/accounts/{a}/contacts", get(contacts))
        .api_route("/v1/accounts/{a}/groups", get(groups))
        .api_route("/v1/accounts/{a}/groups/{room}/members", get(members))
        .api_route("/v1/accounts/{a}/threads/{thread}/messages", get(messages))
        .api_route("/v1/accounts/{a}/messages", get(archive_messages))
        .api_route("/v1/accounts/{a}/messages/{id}", get(message))
        .api_route("/v1/accounts/{a}/avatars/{id}", get(avatar))
        .api_route("/v1/accounts/{a}/messages/{id}/image", get(image))
        .api_route(
            "/v1/accounts/{a}/messages/{id}/card-avatar",
            get(card_avatar),
        )
        .api_route("/v1/accounts/{a}/sends", post(media::send))
        .api_route("/v1/accounts/{a}/sends/{id}", get(send_status))
        .api_route(
            "/v1/accounts/{a}/threads/{thread}/read-state",
            post(read_state),
        )
        .api_route("/v1/accounts/{a}/events", get(events))
        .api_route("/v1/accounts/{a}/event-log", get(events))
        .api_route("/v1/accounts/{a}/events/stream", get(stream))
        .api_route("/v1/accounts/{a}/consumers/{consumer}/ack", post(ack))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .merge(media::routes())
        .merge(stickers::routes())
        .merge(actions::routes())
        .merge(forwards::routes())
        .merge(groups::routes())
        .merge(contact_requests::routes())
        .merge(call_routes())
        .with_state(app.clone());
    // Resolve aliases before route matching so scope checks and vault AAD always
    // use the canonical account identifier.
    Router::new()
        .fallback_service(routes)
        .layer(middleware::from_fn_with_state(app, authorize))
}
pub fn read_token(path: &FsPath) -> Result<String> {
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)
        .context("cannot open API token file")?;
    let meta = file.metadata().context("cannot read API token metadata")?;
    if !meta.is_file() || !wechat_platform::private_file(&file)? || meta.len() > 1024 {
        bail!("API token must be an owner-only regular file of at most 1024 bytes");
    }
    let mut token = String::new();
    file.take(1025)
        .read_to_string(&mut token)
        .context("cannot read API token file")?;
    if token.len() > 1024 {
        bail!("API token file is too large");
    }
    let token = token.trim();
    if token.len() < 32 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        bail!("invalid API token file");
    }
    Ok(token.into())
}
pub fn provision_token(path: &FsPath, allow_create: bool) -> Result<String> {
    if fs::symlink_metadata(path).is_ok() {
        return read_token(path);
    }
    if !allow_create {
        bail!("explicit API token file is missing");
    }
    let parent = path.parent().context("token file needs a parent")?;
    wechat_store::private_dir(parent)?;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    match wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(mut file) => {
            writeln!(file, "{token}")?;
            file.sync_all()?;
            wechat_platform::sync_dir(parent)?;
            Ok(token)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_token(path),
        Err(e) => Err(e).context("cannot provision API token"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    #[test]
    fn admission_codes_survive_typed_profile_error_context() {
        for (cause, code, expected) in [
            (
                wechat_profile::ProfileError::KeyMismatch("contact.db".into()),
                "account_database_password_mismatch",
                StatusCode::CONFLICT,
            ),
            (
                wechat_profile::ProfileError::DatabaseOpen("contact.db".into()),
                "profile_database_unavailable",
                StatusCode::CONFLICT,
            ),
            (
                wechat_profile::ProfileError::SourceChanged,
                "profile_changed_during_login",
                StatusCode::CONFLICT,
            ),
            (
                wechat_profile::ProfileError::SqlcipherUnavailable,
                "profile_cipher_unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ] {
            let ApiError(status, actual) = ApiError::from(anyhow::Error::new(cause).context(code));
            assert_eq!(status, expected);
            assert_eq!(actual, code);
        }
    }
    #[tokio::test]
    async fn shutdown_requires_owner_and_matching_process_store_generation() {
        let (_temp, core, app) = setup();
        let body = json!({"pid":std::process::id(),"serverId":core.store.server_id,"ownershipGeneration":core.ownership_generation});
        let scoped = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        core.store
            .issue_token(
                "scoped-admin",
                &format!("{:x}", Sha256::digest(scoped.as_bytes())),
                &["*".into()],
                &["admin".into()],
                None,
            )
            .unwrap();
        for (token, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(scoped), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    "/v1/daemon/shutdown",
                    token,
                    Some(body.clone())
                )
                .await
                .0,
                expected
            );
            assert!(!core.stopping.load(std::sync::atomic::Ordering::SeqCst));
        }
        let mut wrong = body.clone();
        wrong["ownershipGeneration"] = json!("stale");
        assert_eq!(
            call(
                app.clone(),
                "POST",
                "/v1/daemon/shutdown",
                Some(OWNER),
                Some(wrong)
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        assert!(!core.stopping.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            call(app, "POST", "/v1/daemon/shutdown", Some(OWNER), Some(body))
                .await
                .0,
            StatusCode::OK
        );
        assert!(core.stopping.load(std::sync::atomic::Ordering::SeqCst));
    }
    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    #[test]
    fn attachment_discovery_errors_keep_exact_media_codes() {
        for code in [
            "unsupported_application_media",
            "unsupported_attachment_encryption",
            "unsupported_attachment_transport",
            "media_metadata_invalid",
            "media_metadata_limit",
            "media_metadata_unavailable",
            "media_key_missing",
            "sticker_metadata_invalid",
            "sticker_source_not_allowed",
            "tp_media_source_not_allowed",
        ] {
            let ApiError(status, actual) =
                ApiError::from(anyhow::anyhow!("{code}").context("bounded media discovery"));
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(actual, code);
        }
        let ApiError(_, actual) = ApiError::from(anyhow::anyhow!(
            "unsupported_attachment_transport https://private.invalid/file"
        ));
        assert_eq!(actual, "unsupported_profile");
    }
    #[test]
    fn all_mention_errors_are_definite_permission_rejections() {
        for (code, expected) in [
            ("mention_all_forbidden", StatusCode::FORBIDDEN),
            ("mention_all_permission_unavailable", StatusCode::CONFLICT),
        ] {
            let ApiError(status, actual) = ApiError::from(anyhow::anyhow!(code));
            assert_eq!(status, expected);
            assert_eq!(actual, code);
        }
        let group: contracts::NativeGroup = serde_json::from_value(json!({
            "id":"room@chatroom", "roomId":"room@chatroom", "displayName":null,
            "ownerId":null,"announcement":null,
        }))
        .unwrap();
        let serialized = serde_json::to_value(group).unwrap();
        // New servers never omit the unknown capability: omission means legacy
        // behavior to a backwards-compatible frontend.
        assert_eq!(serialized.get("canMentionAll"), Some(&Value::Null));
    }
    #[test]
    fn quote_errors_keep_stable_public_codes() {
        for (code, expected) in [
            ("invalid_quote_reference", StatusCode::BAD_REQUEST),
            ("invalid_quote_request", StatusCode::BAD_REQUEST),
            ("unsupported_quote_type", StatusCode::BAD_REQUEST),
            ("quote_target_unavailable", StatusCode::NOT_FOUND),
            ("quote_target_mismatch", StatusCode::CONFLICT),
            ("quote_target_ambiguous", StatusCode::CONFLICT),
            ("quote_content_unavailable", StatusCode::CONFLICT),
            ("quote_sender_unavailable", StatusCode::CONFLICT),
            ("message_recalled", StatusCode::GONE),
        ] {
            let ApiError(status, actual) = ApiError::from(anyhow::anyhow!(code));
            assert_eq!(status, expected);
            assert_eq!(actual, code);
        }
    }
    fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
        let t = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&t.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        let app = router(core.clone(), OWNER);
        (t, core, app)
    }
    #[tokio::test]
    async fn quiet_event_stream_sends_an_immediate_heartbeat_without_advancing_the_cursor() {
        let (_temp, core, app) = setup();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/accounts/one/events/stream?after=0")
                    .header("authorization", format!("Bearer {OWNER}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body();
        let frame = tokio::time::timeout(Duration::from_secs(1), body.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.into_data().unwrap().as_ref(), b": connected\n\n");
        assert!(core.store.events("one", 0, 10).unwrap().is_empty());
    }
    #[tokio::test]
    async fn newest_events_start_at_the_end_of_the_log() {
        let (_temp, core, app) = setup();
        let get = |path: &'static str| call(app.clone(), "GET", path, Some(OWNER), None);
        let empty = get("/v1/accounts/one/events?newest=true&limit=1").await;
        assert_eq!(empty.0, StatusCode::OK);
        assert_eq!(empty.1, json!({"items":[],"nextCursor":"0"}));
        for n in 1..=3 {
            core.store
                .append_event("one", "account.push", &json!({"n":n}))
                .unwrap();
        }
        let (status, page) = get("/v1/accounts/one/events?newest=true&limit=2").await;
        assert_eq!(status, StatusCode::OK);
        let cursors: Vec<_> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["cursor"].as_str().unwrap())
            .collect();
        assert_eq!(cursors, ["2", "3"]);
        assert_eq!(page["nextCursor"], "3");
        for path in [
            "/v1/accounts/one/events?newest=true&after=0",
            "/v1/accounts/one/events/stream?newest=true&after=0",
        ] {
            assert_eq!(get(path).await.0, StatusCode::BAD_REQUEST, "{path}");
        }
        // The stream skips events that existed when it connected.
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/accounts/one/events/stream?newest=true")
                    .header("authorization", format!("Bearer {OWNER}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        core.store
            .append_event("one", "account.push", &json!({"n":4}))
            .unwrap();
        let mut body = response.into_body();
        let mut text = String::new();
        while !(text.contains("id: ") && text.ends_with("\n\n")) {
            let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            text.push_str(std::str::from_utf8(&frame.into_data().unwrap()).unwrap());
        }
        assert!(text.contains("id: 4\n"), "{text}");
        assert!(!text.contains("id: 3\n"), "{text}");
    }
    #[tokio::test]
    async fn media_lookup_batch_requires_media_scope_and_rejects_unbounded_inputs() {
        let (_temp, core, app) = setup();
        let token = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        core.store
            .issue_token(
                "read-only",
                &format!("{:x}", Sha256::digest(token.as_bytes())),
                &["one".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        assert_eq!(
            call(
                app.clone(),
                "POST",
                "/v1/accounts/one/media/lookup",
                Some(token),
                Some(json!({"messageIds":["opaque"]}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        for ids in [vec![], vec!["opaque"; 41], vec![""]] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    "/v1/accounts/one/media/lookup",
                    Some(OWNER),
                    Some(json!({"messageIds":ids}))
                )
                .await
                .0,
                StatusCode::BAD_REQUEST
            );
        }
    }
    #[tokio::test]
    async fn profile_removal_requires_confirmation_scope_signout_and_idle_workers() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let manage = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (manage, "admin")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        let body = Some(json!({"confirmAccountId":"one"}));
        for (token, target, expected) in [
            (None, "one", StatusCode::UNAUTHORIZED),
            (Some(read), "one", StatusCode::FORBIDDEN),
            (Some(manage), "two", StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "DELETE",
                    &format!("/v1/accounts/{target}"),
                    token,
                    body.clone()
                )
                .await
                .0,
                expected
            );
        }
        assert_eq!(
            call(
                app.clone(),
                "DELETE",
                "/v1/accounts/one",
                Some(OWNER),
                Some(json!({"confirmAccountId":"two"}))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        core.store
            .put_runtime("one", "account-state", b"retained state")
            .unwrap();
        let (status, error) = call(
            app.clone(),
            "DELETE",
            "/v1/accounts/one",
            Some(OWNER),
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["error"]["code"], "account_sign_out_required");
        core.store.put_runtime("one", "logged-out", b"1").unwrap();
        let guard = core.lock_account("one").await.unwrap();
        assert_eq!(
            call(
                app.clone(),
                "DELETE",
                "/v1/accounts/one",
                Some(OWNER),
                body.clone()
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        drop(guard);
        let path = core.store.account("one").unwrap().profile_path;
        assert!(wechat_store::profile_lease(&path).is_err());
        let (status, result) = call(
            app.clone(),
            "DELETE",
            "/v1/accounts/one",
            Some(manage),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            result,
            json!({"accountId":"one","removed":true,"filesRetained":true})
        );
        assert!(path.is_dir());
        assert!(wechat_store::profile_lease(&path).is_ok());
        assert!(core.store.account("one").is_err());
        assert!(core.store.account("two").is_ok());
        assert_eq!(
            call(app, "GET", "/v1/accounts/one", Some(OWNER), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    #[tokio::test]
    async fn recall_requires_account_send_scope_and_an_exact_string_server_id() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let send = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (send, "send")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        for (account, token, expected) in [
            ("one", None, StatusCode::UNAUTHORIZED),
            ("one", Some(read), StatusCode::FORBIDDEN),
            ("two", Some(send), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    &format!("/v1/accounts/{account}/messages/opaque/recall"),
                    token,
                    Some(json!({"serverId":"18446744073709551615"}))
                )
                .await
                .0,
                expected
            );
        }
        let missing_key = call(
            app.clone(),
            "POST",
            "/v1/accounts/one/messages/opaque/recall",
            Some(send),
            Some(json!({"serverId":"18446744073709551615"})),
        )
        .await;
        assert_eq!(missing_key.0, StatusCode::BAD_REQUEST);
        for value in [
            "0",
            "-1",
            "01",
            "18446744073709551616",
            " 23",
            "23 ",
            "2.3",
            "",
        ] {
            let request = Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/messages/opaque/recall")
                .header("authorization", format!("Bearer {send}"))
                .header("content-type", "application/json")
                .header("idempotency-key", "synthetic-recall")
                .body(Body::from(
                    serde_json::to_vec(&json!({"serverId":value})).unwrap(),
                ))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{value:?}");
            let body: Value =
                serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(body["error"]["code"], "invalid_recall_server_id");
        }
        for body in [
            json!({}),
            json!({"serverId":9007199254740993u64}),
            json!({"serverId":"23", "threadId":"caller-selected"}),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    "/v1/accounts/one/messages/opaque/recall",
                    Some(send),
                    Some(body)
                )
                .await
                .0,
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
    }
    #[tokio::test]
    async fn recall_operation_inspection_requires_send_scope_in_the_same_account() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let send = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (send, "send")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        core.store
            .save_operation(&wechat_store::Operation {
                id: "recall-fixture".into(),
                account_id: "one".into(),
                kind: "message_recall".into(),
                state: "needs_review".into(),
                result: json!({"status":"needs_review"}),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            })
            .unwrap();
        for (account, token, expected) in [
            ("one", Some(read), StatusCode::FORBIDDEN),
            ("two", Some(send), StatusCode::FORBIDDEN),
            ("one", Some(send), StatusCode::OK),
            ("one", Some(OWNER), StatusCode::OK),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "GET",
                    &format!("/v1/accounts/{account}/operations/recall-fixture"),
                    token,
                    None
                )
                .await
                .0,
                expected
            );
        }
        let cancelled = call(
            app.clone(),
            "DELETE",
            "/v1/accounts/one/operations/recall-fixture",
            Some(send),
            None,
        )
        .await;
        assert_eq!(cancelled.0, StatusCode::CONFLICT);
        assert_eq!(cancelled.1["error"]["code"], "operation_cannot_cancel");
        assert_eq!(
            core.store.operation("one", "recall-fixture").unwrap().state,
            "needs_review"
        );
    }
    #[test]
    fn recalled_media_has_a_terminal_public_error() {
        let ApiError(status, code) = ApiError::from(anyhow::anyhow!("message_recalled"));
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(code, "message_recalled");
        for expected in ["media_identity_unavailable", "media_source_changed"] {
            let ApiError(status, code) = ApiError::from(anyhow::anyhow!(expected));
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(code, expected);
        }
    }
    #[tokio::test]
    async fn account_message_search_requires_account_read_scope_and_bounded_query() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let media = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (media, "media")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        for (account, token, expected) in [
            ("one", None, StatusCode::UNAUTHORIZED),
            ("one", Some(media), StatusCode::FORBIDDEN),
            ("two", Some(read), StatusCode::FORBIDDEN),
            ("one", Some(read), StatusCode::BAD_REQUEST),
            ("one", Some(OWNER), StatusCode::BAD_REQUEST),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "GET",
                    &format!("/v1/accounts/{account}/messages?query=match&limit=0"),
                    token,
                    None
                )
                .await
                .0,
                expected
            );
        }
    }
    #[tokio::test]
    async fn contact_card_send_and_avatar_validate_scopes_and_inputs() {
        let (_temp, core, app) = setup();
        let send_only = "cccccccccccccccccccccccccccccccc";
        let read_only = "dddddddddddddddddddddddddddddddd";
        for (token, scope) in [(send_only, "send"), (read_only, "read")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        // Read-only token cannot send a contact card.
        let card = json!({"kind":"contact_card","threadId":"peer","contactId":"self"});
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/accounts/one/sends")
                    .header("authorization", format!("Bearer {read_only}"))
                    .header("idempotency-key", "card-scope-key")
                    .header("content-type", "application/json")
                    .body(Body::from(card.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // Invalid contact_card payloads (missing contactId, unknown field, chatroom target) return 400.
        for bad in [
            json!({"kind":"contact_card","threadId":"peer"}),
            json!({"kind":"contact_card","threadId":"peer","sourceMessageId":"msg-1"}),
            json!({"kind":"contact_card","threadId":"peer","contactId":"room@chatroom"}),
            json!({"kind":"contact_card","threadId":"peer","contactId":"self","extra":true}),
        ] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/accounts/one/sends")
                        .header("authorization", format!("Bearer {OWNER}"))
                        .header("idempotency-key", "bad-card-key")
                        .header("content-type", "application/json")
                        .body(Body::from(bad.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        }

        // Card avatar route requires media scope.
        assert_eq!(
            call(
                app.clone(),
                "GET",
                "/v1/accounts/one/messages/opaque-msg-id/card-avatar",
                None,
                None
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(
                app.clone(),
                "GET",
                "/v1/accounts/one/messages/opaque-msg-id/card-avatar",
                Some(read_only),
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn forward_routes_validate_scopes_inputs_and_capabilities() {
        let (_temp, core, app) = setup();
        let read_only = "dddddddddddddddddddddddddddddddd";
        let send_only = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let read_and_send = "ffffffffffffffffffffffffffffffff";
        for (token, name, scopes) in [
            (read_only, "read", vec!["read".into()]),
            (send_only, "send", vec!["send".into()]),
            (
                read_and_send,
                "read-send",
                vec!["read".into(), "send".into()],
            ),
        ] {
            core.store
                .issue_token(
                    name,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &scopes,
                    None,
                )
                .unwrap();
        }

        // Capabilities advertises messageForward: true.
        let (status, caps) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/capabilities",
            Some(read_only),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(caps["messageForward"], true);

        let valid = json!({
            "destination": "wxid_dest",
            "messageIds": ["msg_one"],
            "mode": "separate"
        });
        // Both read and send scopes are required for POST /forwards and GET /forwards/by-idempotency-key.
        for token in [read_only, send_only] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/accounts/one/forwards")
                        .header("authorization", format!("Bearer {token}"))
                        .header("idempotency-key", "fwd-scope-key")
                        .header("content-type", "application/json")
                        .body(Body::from(valid.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
            let (status, _) = call(
                app.clone(),
                "GET",
                "/v1/accounts/one/forwards/by-idempotency-key?key=fwd-scope-key",
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }

        // Token with both read and send passes scope check and gets 404 for unknown key.
        let (status, body) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/forwards/by-idempotency-key?key=missing-key",
            Some(read_and_send),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "forward_not_found");

        // Invalid forward payloads (empty messageIds, title on separate, unknown field, duplicates) fail with 400/422.
        for bad in [
            json!({"destination":"wxid_dest","messageIds":[],"mode":"separate"}),
            json!({"destination":"wxid_dest","messageIds":["msg_1"],"mode":"separate","title":"Bad"}),
            json!({"destination":"wxid_dest","messageIds":["msg_1","msg_1"],"mode":"combine"}),
            json!({"destination":"wxid_dest","messageIds":["msg_1"],"mode":"separate","extra":true}),
        ] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/accounts/one/forwards")
                        .header("authorization", format!("Bearer {read_and_send}"))
                        .header("idempotency-key", "fwd-bad-key")
                        .header("content-type", "application/json")
                        .body(Body::from(bad.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    res.status(),
                    StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
                ),
                "unexpected status {} for {bad}",
                res.status()
            );
        }

        // Verify GET /operations/{id} and DELETE /operations/{id} enforce BOTH read + send for message_forward.
        let op = wechat_store::Operation {
            id: "fwd-scope-op".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: json!({"destination":"wxid_dest","sourceThreadId":null,"mode":"separate","messageIds":["msg_1"],"partial":false,"remoteOutcome":"not_attempted","profileProjection":"pending","items":[{"index":0,"kind":"message","sourceMessageIds":["msg_1"],"state":"queued","clientId":"1","serverId":null,"localMessageId":null,"errorCode":null}]}),
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
        };
        core.store
            .create_message_forward(&op, "fwd-op-scope-key", &"a".repeat(64), b"req", b"rec")
            .unwrap();
        for token in [read_only, send_only] {
            assert_eq!(
                call(
                    app.clone(),
                    "GET",
                    "/v1/accounts/one/operations/fwd-scope-op",
                    Some(token),
                    None
                )
                .await
                .0,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                call(
                    app.clone(),
                    "DELETE",
                    "/v1/accounts/one/operations/fwd-scope-op",
                    Some(token),
                    None
                )
                .await
                .0,
                StatusCode::FORBIDDEN
            );
        }
        let (status, got) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/operations/fwd-scope-op",
            Some(read_and_send),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got["kind"], "message_forward");
        let (status, cancelled) = call(
            app.clone(),
            "DELETE",
            "/v1/accounts/one/operations/fwd-scope-op",
            Some(read_and_send),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cancelled["state"], "cancelled");
    }

    #[tokio::test]
    async fn share_send_validates_scope_and_metadata_before_account_or_network_access() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        core.store
            .issue_token(
                "read",
                &format!("{:x}", Sha256::digest(read.as_bytes())),
                &["one".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        let share = json!({"kind":"share","threadId":"peer","title":"Shared title","url":"https://example.invalid/article"});
        for (token, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(read), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    "/v1/accounts/one/sends",
                    token,
                    Some(share.clone())
                )
                .await
                .0,
                expected
            );
        }
        for update in [
            json!({"title":""}),
            json!({"url":"file:///private"}),
            json!({"thumbnailUrl":"http://127.0.0.1/private"}),
            json!({"sourceId":"must-not-be-a-file"}),
            json!({"description":12}),
        ] {
            let mut body = share.clone();
            body.as_object_mut()
                .unwrap()
                .extend(update.as_object().unwrap().clone());
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/accounts/one/sends")
                        .header("authorization", format!("Bearer {OWNER}"))
                        .header("content-type", "application/json")
                        .header("idempotency-key", "share-fixture")
                        .body(Body::from(serde_json::to_vec(&body).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        assert!(core.store.queued_sends("one").unwrap().is_empty());
    }
    #[tokio::test]
    async fn message_read_scope_is_enforced_and_retired_quote_route_is_absent() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let media = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (media, "media")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        for (account, token, expected) in [
            ("one", None, StatusCode::UNAUTHORIZED),
            ("one", Some(media), StatusCode::FORBIDDEN),
            ("two", Some(read), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                call(
                    app.clone(),
                    "GET",
                    &format!("/v1/accounts/{account}/messages/parent"),
                    token,
                    None
                )
                .await
                .0,
                expected
            );
        }
        assert_eq!(
            call(
                app,
                "GET",
                "/v1/accounts/one/messages/parent/quote",
                Some(OWNER),
                None
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    #[tokio::test]
    async fn quoted_text_requires_both_scopes_and_rejects_quote_on_other_send_kinds() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let send = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let both = "cccccccccccccccccccccccccccccccc";
        for (token, scopes) in [
            (read, vec!["read".into()]),
            (send, vec!["send".into()]),
            (both, vec!["read".into(), "send".into()]),
        ] {
            core.store
                .issue_token(
                    token,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &scopes,
                    None,
                )
                .unwrap();
        }
        let source = wechat_core::message_id(&wechat_profile::SourceMessageId {
            database: "message/message_0.db".into(),
            table: "Msg_synthetic".into(),
            local_id: "1".into(),
        })
        .unwrap();
        let quote = json!({"messageId":source,"serverId":"18446744073709551615"});
        let quoted = json!({"kind":"text","threadId":"peer","text":"Reply","quote":quote});
        let send_request = |account: &str, token: &str, body: Value| {
            Request::builder()
                .method("POST")
                .uri(format!("/v1/accounts/{account}/sends"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", "synthetic-quoted-send")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap()
        };
        for (account, token) in [("one", read), ("one", send), ("two", both)] {
            let response = app
                .clone()
                .oneshot(send_request(account, token, quoted.clone()))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        for body in [quoted.clone(), json!({"threadId":"peer","text":"Plain"})] {
            let response = app
                .clone()
                .oneshot(send_request("one", both, body))
                .await
                .unwrap();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["error"]["code"],
                "auth_required"
            );
        }
        let response = app
            .clone()
            .oneshot(send_request(
                "one",
                send,
                json!({"threadId":"peer","text":"Plain"}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        for kind in ["share", "image", "file", "video", "voice"] {
            let body = json!({"kind":kind,"threadId":"peer","text":"Reply","quote":quote});
            let response = app
                .clone()
                .oneshot(send_request("one", both, body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{kind}");
        }
        for invalid in [
            json!({"messageId":"source","serverId":42}),
            json!({"messageId":"source","serverId":"42","content":"untrusted"}),
            json!({"messageId":"source"}),
        ] {
            let mut body = quoted.clone();
            body["quote"] = invalid;
            let response = app
                .clone()
                .oneshot(send_request("one", both, body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        let mut invalid = quoted;
        invalid["quote"]["serverId"] = json!("0");
        let response = app
            .clone()
            .oneshot(send_request("one", both, invalid))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"]["code"],
            "invalid_quote_reference"
        );
        assert!(core.store.queued_sends("one").unwrap().is_empty());
    }
    #[tokio::test]
    async fn official_profile_preparation_requires_global_admin_before_reading_files() {
        let (_temp, core, app) = setup();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let admin = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(read, "read"), (admin, "admin")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        for token in [None, Some(read), Some(admin)] {
            let expected = if token.is_none() {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::FORBIDDEN
            };
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    "/v1/profiles/official",
                    token,
                    Some(json!({"path":"relative","accountId":null}))
                )
                .await
                .0,
                expected
            );
        }
        let (status, error) = call(
            app.clone(),
            "POST",
            "/v1/profiles/official",
            Some(OWNER),
            Some(json!({"path":"relative","accountId":null})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            error["error"]["code"],
            "official_profile_path_must_be_absolute"
        );
        assert_eq!(core.store.accounts().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn cached_media_writeback_repair_is_bounded_durable_and_media_scoped() {
        let (_temp, core, app) = setup();
        let media = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let read = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (token, scope) in [(media, "media"), (read, "read")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        let path = "/v1/accounts/one/media-writeback/repair";
        for limit in [0, 101] {
            assert_eq!(
                call(
                    app.clone(),
                    "POST",
                    path,
                    Some(media),
                    Some(json!({"limit":limit}))
                )
                .await
                .0,
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            call(
                app.clone(),
                "POST",
                path,
                Some(read),
                Some(json!({"limit":25}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        let (status, operation) = call(
            app.clone(),
            "POST",
            path,
            Some(media),
            Some(json!({"limit":25})),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(operation["kind"], "media-writeback");
        let lookup = format!(
            "/v1/accounts/one/operations/{}",
            operation["id"].as_str().unwrap()
        );
        assert_eq!(
            call(app.clone(), "GET", &lookup, Some(media), None).await.0,
            StatusCode::OK
        );
        assert_eq!(
            call(app.clone(), "GET", &lookup, Some(read), None).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                app,
                "POST",
                "/v1/accounts/two/media-writeback/repair",
                Some(media),
                Some(json!({"limit":25}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert!(core.store.queued_sends("one").unwrap().is_empty());
    }
    #[tokio::test]
    async fn aliases_resolve_before_account_grant_checks() {
        let (_temp, core, app) = setup();
        core.store.set_account_alias("one", "personal").unwrap();
        let (_, account) = call(
            app.clone(),
            "GET",
            "/v1/accounts/personal",
            Some(OWNER),
            None,
        )
        .await;
        assert_eq!(account["id"], "one");
        let token = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        core.store
            .issue_token(
                "other-account",
                &format!("{:x}", Sha256::digest(token.as_bytes())),
                &["two".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        assert_eq!(
            call(app, "GET", "/v1/accounts/personal", Some(token), None)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    #[tokio::test]
    async fn multipart_uploads_are_owned_bounded_and_never_return_original_bytes() {
        let (_temp, _core, app) = setup();
        let content = "private synthetic file";
        let body=format!("--test-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"test.txt\"\r\nContent-Type: text/plain\r\n\r\n{content}\r\n--test-boundary--\r\n");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/accounts/one/uploads")
                    .header("authorization", format!("Bearer {OWNER}"))
                    .header(
                        "content-type",
                        "multipart/form-data; boundary=test-boundary",
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(source["byteLength"], content.len());
        assert_eq!(
            source["sha256"],
            format!("{:x}", Sha256::digest(content.as_bytes()))
        );
        assert!(!String::from_utf8_lossy(&body).contains(content));
        // A second part is rejected before either source is published.
        let body="--test-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"first\"\r\n\r\na\r\n--test-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"second\"\r\n\r\nb\r\n--test-boundary--\r\n";
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/accounts/one/uploads")
                    .header("authorization", format!("Bearer {OWNER}"))
                    .header(
                        "content-type",
                        "multipart/form-data; boundary=test-boundary",
                    )
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    #[tokio::test]
    async fn unauthenticated_logout_still_has_a_durable_receipt_and_fence() {
        let (_temp, core, app) = setup();
        let request = || {
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/logout")
                .header("authorization", format!("Bearer {OWNER}"))
                .header("idempotency-key", "logout-test")
                .body(Body::empty())
                .unwrap()
        };
        let response = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let first: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
        assert!(core.store.runtime("two", "logged-out").unwrap().is_none());
        let response = app.oneshot(request()).await.unwrap();
        let repeat: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(first["id"], repeat["id"]);
    }
    #[tokio::test]
    async fn saved_only_login_retries_return_one_operation_without_a_network_login() {
        let (_temp, core, app) = setup();
        let body = json!({"strategy":"saved-device","allowQr":false});
        let request = |body: &Value| {
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/login-attempts")
                .header("authorization", format!("Bearer {OWNER}"))
                .header("idempotency-key", "login-retry-test")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(body).unwrap()))
                .unwrap()
        };
        let first = app.clone().oneshot(request(&body)).await.unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        let first: Value =
            serde_json::from_slice(&first.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let repeated = app.clone().oneshot(request(&body)).await.unwrap();
        assert_eq!(repeated.status(), StatusCode::ACCEPTED);
        let repeated: Value =
            serde_json::from_slice(&repeated.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(first["id"], repeated["id"]);
        let mut different = body;
        different["computerName"] = json!("other-name");
        assert_eq!(
            app.oneshot(request(&different)).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        for _ in 0..20 {
            if core
                .store
                .operation("one", first["id"].as_str().unwrap())
                .unwrap()
                .state
                == "needs_login"
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("saved-only empty account did not reach needs_login");
    }
    #[tokio::test]
    async fn saved_item_get_indexes_owned_metadata_without_starting_an_acquisition() {
        let (_temp, core, app) = setup();
        let account = core.store.account("one").unwrap();
        let (location, keys, _) =
            wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
        let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
        keys.write_new(&keyfile).unwrap();
        core.store.set_keys_file("one", &keyfile).unwrap();
        let id = "00000000000000000000000000000000";
        wechat_profile::apply_saved_stickers(
            &location,
            &keys,
            &wechat_profile::SavedStickerProjection {
                order: vec![id.into()],
                removed_metadata: vec![],
                records: vec![wechat_profile::SavedStickerRecord {
                    id: id.into(),
                    cdn_url: "https://wxapp.tc.qq.com/synthetic-unfetched".into(),
                    ..Default::default()
                }],
            },
            &wechat_profile::WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: false,
                durable_intent_id: "http-sticker-fixture".into(),
            },
        )
        .unwrap();
        let (status, list) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/custom-stickers",
            Some(OWNER),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        let (status, item) = call(
            app.clone(),
            "GET",
            &format!("/v1/accounts/one/custom-stickers/{id}"),
            Some(OWNER),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(item["id"], id);
        assert!(item.get("cdnUrl").is_none());
        assert_eq!(item["original"]["contentUrl"], Value::Null);
        assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
        for method in ["PATCH", "DELETE"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(format!("/v1/accounts/one/custom-stickers/{id}"))
                        .header("authorization", format!("Bearer {OWNER}"))
                        .header("content-type", "application/json")
                        .header("idempotency-key", "needs-precondition")
                        .body(Body::from(if method == "PATCH" {
                            r#"{"position":{"afterId":null}}"#
                        } else {
                            ""
                        }))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::PRECONDITION_REQUIRED);
        }
    }
    #[tokio::test]
    async fn saved_mutation_jobs_need_send_scope_for_read_cancel_and_retry() {
        let (_temp, core, app) = setup();
        let token = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        core.store
            .issue_token(
                "media-only",
                &format!("{:x}", Sha256::digest(token.as_bytes())),
                &["one".into()],
                &["media".into()],
                None,
            )
            .unwrap();
        core.store
            .create_media_job(
                "one",
                "saved-mutation",
                "saved:key",
                &"0".repeat(64),
                "sticker_saved",
                &json!({}),
                b"sealed-placeholder",
            )
            .unwrap();
        for (method, suffix) in [("GET", ""), ("POST", "/cancel"), ("POST", "/retry")] {
            assert_eq!(
                call(
                    app.clone(),
                    method,
                    &format!("/v1/accounts/one/jobs/saved-mutation{suffix}"),
                    Some(token),
                    None
                )
                .await
                .0,
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            core.store.media_job("one", "saved-mutation").unwrap().state,
            "queued"
        );
    }
    #[tokio::test]
    async fn sticker_preparation_is_scoped_idempotent_and_returns_real_media() {
        let (_temp, core, app) = setup();
        let gif = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
        let source = core
            .upload_source("one", "test.gif", "image/gif", gif)
            .unwrap();
        let body = json!({"sourceId":source.id,"fit":false});
        assert_eq!(
            call(
                app.clone(),
                "POST",
                "/v1/accounts/one/sticker-preparations",
                None,
                Some(body.clone())
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/sticker-preparations")
                .header("authorization", format!("Bearer {OWNER}"))
                .header("content-type", "application/json")
                .header("idempotency-key", "one-preparation")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap()
        };
        let first = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        let location = first.headers()["location"].to_str().unwrap().to_owned();
        let first: Value =
            serde_json::from_slice(&first.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(
            location,
            format!(
                "/v1/accounts/one/sticker-preparations/{}",
                first["id"].as_str().unwrap()
            )
        );
        let second = app.clone().oneshot(request()).await.unwrap();
        let second: Value =
            serde_json::from_slice(&second.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(first["id"], second["id"]);
        let completed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let (status, job) = call(app.clone(), "GET", &location, Some(OWNER), None).await;
                assert_eq!(status, StatusCode::OK);
                if job["state"] == "available" {
                    break job;
                }
                assert!(
                    matches!(job["state"].as_str(), Some("queued" | "running")),
                    "{job}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(completed["result"]["warnings"], json!([]));
        let url = completed["result"]["preview"]["contentUrl"]
            .as_str()
            .unwrap();
        let image = app
            .oneshot(
                Request::builder()
                    .uri(url)
                    .header("authorization", format!("Bearer {OWNER}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(image.status(), StatusCode::OK);
        assert_eq!(image.headers()["content-type"], "image/png");
        let bytes = image.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.starts_with(b"\x89PNG"));
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            completed["result"]["preview"]["sha256"].as_str().unwrap()
        );
    }
    async fn call(
        app: Router,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let response = app
            .oneshot(
                request
                    .body(
                        body.map(|v| Body::from(serde_json::to_vec(&v).unwrap()))
                            .unwrap_or_else(Body::empty),
                    )
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    #[tokio::test]
    async fn download_settings_require_account_scope_and_validate_without_touching_a_profile() {
        let (_temp, core, app) = setup();
        let read = "synthetic-read-policy-token-123456";
        let media = "synthetic-media-policy-token-123456";
        for (token, scope) in [(read, "read"), (media, "media")] {
            core.store
                .issue_token(
                    scope,
                    &format!("{:x}", Sha256::digest(token)),
                    &["one".into()],
                    &[scope.into()],
                    None,
                )
                .unwrap();
        }
        let path = "/v1/accounts/one/settings";
        let (status, settings) = call(app.clone(), "GET", path, Some(read), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(settings["autoDownloadMaxBytes"], 52_428_800);
        assert_eq!(
            call(
                app.clone(),
                "GET",
                "/v1/accounts/two/settings",
                Some(read),
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                app.clone(),
                "PATCH",
                path,
                Some(read),
                Some(json!({"autoDownloadMaxBytes":0}))
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        let (status, settings) = call(
            app.clone(),
            "PATCH",
            path,
            Some(media),
            Some(json!({"autoDownloadMaxBytes":0})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(settings["autoDownloadMaxBytes"], 0);
        assert_eq!(
            core.store
                .account_settings("two")
                .unwrap()
                .auto_download_max_bytes,
            52_428_800
        );
        for value in [json!(-1), json!(536_870_913), json!(1.5), json!("50")] {
            let status = call(
                app.clone(),
                "PATCH",
                path,
                Some(media),
                Some(json!({"autoDownloadMaxBytes":value})),
            )
            .await
            .0;
            assert!(status.is_client_error());
        }
        assert_eq!(
            core.store
                .account_settings("one")
                .unwrap()
                .auto_download_max_bytes,
            0
        );
        assert!(core
            .store
            .events("one", 0, 100)
            .unwrap()
            .iter()
            .any(|event| event.kind == "account.settings_updated"));
    }
    #[tokio::test]
    async fn authorization_is_required_and_status_identifies_owned_process() {
        let (_t, core, app) = setup();
        for token in [None, Some("wrong")] {
            assert_eq!(
                call(app.clone(), "GET", "/v1/status", token, None).await.0,
                StatusCode::UNAUTHORIZED
            );
        }
        let (status, v) = call(app, "GET", "/v1/status", Some(OWNER), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["pid"], std::process::id());
        assert_eq!(v["ownershipGeneration"], core.ownership_generation);
        assert_eq!(v["version"]["backend"], "native");
        assert!(v["dataDir"].as_str().unwrap().ends_with("/data"));
    }
    #[tokio::test]
    async fn grants_are_scoped_before_profile_io_and_revocation_is_immediate() {
        let (_t, core, app) = setup();
        let token = "another-long-synthetic-token-123456";
        let hash = format!("{:x}", Sha256::digest(token));
        let grant = core
            .store
            .issue_token("read one", &hash, &["one".into()], &["read".into()], None)
            .unwrap();
        let (status, v) = call(app.clone(), "GET", "/v1/accounts", Some(token), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
        assert_eq!(v["items"][0]["id"], "one");
        for (method, path, body) in [
            ("GET", "/v1/accounts/two/threads", None),
            (
                "POST",
                "/v1/accounts/one/sends",
                Some(json!({"threadId":"filehelper","text":"synthetic"})),
            ),
            ("POST", "/v1/accounts/one/auth/login", Some(json!({}))),
        ] {
            assert_eq!(
                call(app.clone(), method, path, Some(token), body).await.0,
                StatusCode::FORBIDDEN
            );
        }
        core.store.revoke_token(&grant.id).unwrap();
        assert_eq!(
            call(app, "GET", "/v1/status", Some(token), None).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    #[tokio::test]
    async fn event_ack_does_not_read_messages_or_change_read_generation() {
        let (_t, core, app) = setup();
        core.store
            .append_event("one", "sync.received", &json!({"projection":"pending"}))
            .unwrap();
        let (_, page) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/events?after=0",
            Some(OWNER),
            None,
        )
        .await;
        assert_eq!(page["items"][0]["cursor"], "1");
        let (status, ack) = call(
            app.clone(),
            "POST",
            "/v1/accounts/one/consumers/test/ack",
            Some(OWNER),
            Some(json!({"cursor":"1"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ack["messageReadStateChanged"], false);
        assert_eq!(core.store.read_version("one", "filehelper").unwrap(), "0");
        assert_eq!(
            call(
                app,
                "GET",
                "/v1/accounts/one/events?after=1e3",
                Some(OWNER),
                None
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    #[tokio::test]
    async fn public_errors_do_not_return_keys_or_filesystem_paths() {
        let (_t, _core, app) = setup();
        let (status, v) = call(app, "GET", "/v1/accounts/one/threads", Some(OWNER), None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(v, json!({"error":{"code":"profile_keys_missing"}}));
    }
    #[test]
    fn token_file_is_private_persistent_and_never_replaced_on_failure() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("private/token");
        let first = provision_token(&p, true).unwrap();
        assert_eq!(first, provision_token(&p, true).unwrap());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(provision_token(&p, true).is_err());
        assert_eq!(fs::read_to_string(p).unwrap().trim(), first);
    }
    #[test]
    fn media_retry_errors_map_to_expected_http_statuses() {
        let not_retryable = ApiError::from(anyhow::anyhow!("media_job_not_retryable"));
        assert_eq!(not_retryable.0, StatusCode::CONFLICT);
        assert_eq!(not_retryable.1, "media_job_not_retryable");
        let queue_full = ApiError::from(anyhow::anyhow!("media_queue_full"));
        assert_eq!(queue_full.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(queue_full.1, "media_queue_full");
    }
    #[tokio::test]
    async fn account_storage_route_reports_usage_and_enforces_read_scope() {
        let (_t, core, app) = setup();
        let (status, usage) = call(
            app.clone(),
            "GET",
            "/v1/accounts/one/storage",
            Some(OWNER),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(usage["fileBytes"].as_i64().unwrap() > 0);
        assert_eq!(usage["unresolved"]["syncBatchesBlocked"], 0);
        assert_eq!(usage["unresolved"]["sendsNeedReview"], 0);

        let token = "send-only-token-0123456789abcdef01234567";
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        core.store
            .issue_token("send only", &hash, &["one".into()], &["send".into()], None)
            .unwrap();
        assert_eq!(
            call(app, "GET", "/v1/accounts/one/storage", Some(token), None)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
}
