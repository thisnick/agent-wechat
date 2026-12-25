//! Request, response, validation and typed error contracts for `POST /v1/accounts/{a}/unsafe/rpc`.
//!
//! Request and reply payload strings are redacted from `Debug` output and decoded
//! buffers are wrapped in [`Zeroizing`] so raw bytes never appear in logs, errors,
//! traces, sidecar records or panics.

use anyhow::{bail, ensure, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fmt, time::Duration};
use wechat_error::codes;
use wechat_protocol::raw_rpc::{
    validate_prepend_base_request_body, validate_raw_rpc_path, MAX_RAW_RPC_REQUEST_BYTES,
    MAX_RAW_RPC_TIMEOUT, MIN_RAW_RPC_TIMEOUT,
};
use zeroize::Zeroizing;

/// Default per-request transport timeout in seconds when the caller omits `timeoutSeconds`.
pub const DEFAULT_UNSAFE_RPC_TIMEOUT_SECONDS: u32 = 30;
/// Maximum byte length of an `Idempotency-Key` header on `POST /unsafe/rpc`
/// (aligned with `wechat-api::idempotency_key`).
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;

/// Transport used to deliver a raw WeChat request.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum UnsafeRpcTransport {
    /// Authenticated short-link HTTP-over-MMTLS exchange (the only transport supported in v1).
    #[default]
    Short,
    /// Persistent long-link push socket (reserved for future use; currently rejected with `unsupported_transport`).
    Long,
}

/// Whether the caller supplies protobuf field 1 (`BaseRequest`) or asks the daemon to prepend it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum UnsafeRpcBaseRequestMode {
    /// Send the caller's decoded request bytes verbatim.
    #[default]
    Caller,
    /// Build protobuf field 1 (`BaseRequest`) from the active session's device and UIN and prepend it ahead of the caller's bytes.
    #[serde(rename = "prepend_field_1")]
    PrependField1,
}

/// Request body for `POST /v1/accounts/{a}/unsafe/rpc`.
///
/// UNSUPPORTED — ADVANCED USE ONLY. Sends raw bytes on the live signed-in WeChat session with
/// no blocklist. Messages, posts, setting changes and financial requests take effect immediately,
/// and sign-in, renewal or sign-out requests can desynchronize or break the daemon session.
#[derive(Clone, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsafeRpcRequest {
    /// Transport to use (`short` only; `long` returns `400 unsupported_transport`).
    #[serde(default)]
    #[ts(optional, as = "Option<UnsafeRpcTransport>")]
    pub transport: UnsafeRpcTransport,
    /// Non-zero WeChat command number for the authenticated short-link envelope.
    pub cgi: u16,
    /// Short-link path starting with `/` (ASCII printable, no query, fragment or `..`, max 256 bytes).
    pub path: String,
    /// Standard base64-encoded request payload bytes (max 512 KiB decoded). Never logged or stored.
    pub body_base64: String,
    /// Whether the caller provides protobuf field 1 (`caller`) or asks the daemon to prepend `BaseRequest` (`prepend_field_1`).
    #[serde(default)]
    #[ts(optional, as = "Option<UnsafeRpcBaseRequestMode>")]
    pub base_request: UnsafeRpcBaseRequestMode,
    /// Scene number placed inside the prepended `BaseRequest` when `baseRequest` is `prepend_field_1`. Defaults to `0`.
    #[serde(default)]
    #[ts(optional)]
    pub base_request_scene: Option<u32>,
    /// Per-request transport timeout in seconds (`1..=60`, default `30`).
    #[serde(default)]
    #[ts(optional)]
    pub timeout_seconds: Option<u32>,
}

impl fmt::Debug for UnsafeRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnsafeRpcRequest")
            .field("transport", &self.transport)
            .field("cgi", &self.cgi)
            .field("path", &self.path)
            .field("body_base64_len", &self.body_base64.len())
            .field("base_request", &self.base_request)
            .field("base_request_scene", &self.base_request_scene)
            .field("timeout_seconds", &self.timeout_seconds)
            .finish()
    }
}

/// Verified raw reply returned by `POST /v1/accounts/{a}/unsafe/rpc`.
#[derive(Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafeRpcResponse {
    /// Transport that carried the exchange.
    pub transport: UnsafeRpcTransport,
    /// Command number echoed from the request.
    pub cgi: u16,
    /// Short-link path echoed from the request.
    pub path: String,
    /// Standard base64-encoded decrypted reply payload bytes (max 4 MiB decoded). Never logged or stored.
    pub reply_base64: String,
    /// Byte length of the decoded reply payload.
    pub reply_bytes: usize,
    /// True when the verified outer envelope carried a non-empty updated session cookie that was saved.
    pub cookie_updated: bool,
}

impl fmt::Debug for UnsafeRpcResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnsafeRpcResponse")
            .field("transport", &self.transport)
            .field("cgi", &self.cgi)
            .field("path", &self.path)
            .field("reply_bytes", &self.reply_bytes)
            .field("cookie_updated", &self.cookie_updated)
            .finish()
    }
}

/// Recorded outcome of an earlier `POST /unsafe/rpc` call with the same `Idempotency-Key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsafeRpcPriorState {
    /// The earlier request received a reply from WeChat (raw reply bytes are never stored for replay).
    Completed,
    /// The earlier request was submitted or interrupted without a confirmed reply.
    Uncertain,
}

impl UnsafeRpcPriorState {
    /// Machine-readable reason string reported on `409 unsafe_rpc_already_submitted`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Uncertain => "uncertain",
        }
    }
}

/// Typed error returned when WeChat rejects the outer authenticated envelope with a non-zero code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsafeRpcEnvelopeRejected {
    service_code: i32,
}

impl UnsafeRpcEnvelopeRejected {
    /// Build a rejection carrying WeChat's integer envelope return code.
    pub const fn new(service_code: i32) -> Self {
        Self { service_code }
    }

    /// Integer envelope code returned by WeChat.
    pub const fn service_code(self) -> i32 {
        self.service_code
    }

    /// Find this typed error anywhere in an error chain.
    pub fn find(error: &anyhow::Error) -> Option<Self> {
        error
            .chain()
            .find_map(|cause| cause.downcast_ref::<Self>().copied())
    }
}

impl fmt::Display for UnsafeRpcEnvelopeRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(codes::UNSAFE_RPC_ENVELOPE_REJECTED.as_str())
    }
}

impl std::error::Error for UnsafeRpcEnvelopeRejected {}

/// Typed error returned when a caller repeats an `Idempotency-Key` whose request was already submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsafeRpcAlreadySubmitted {
    prior_state: UnsafeRpcPriorState,
}

impl UnsafeRpcAlreadySubmitted {
    /// Build an error reporting the prior recorded state of a repeated key.
    pub const fn new(prior_state: UnsafeRpcPriorState) -> Self {
        Self { prior_state }
    }

    /// Prior recorded state (`completed` or `uncertain`).
    pub const fn prior_state(self) -> UnsafeRpcPriorState {
        self.prior_state
    }

    /// Find this typed error anywhere in an error chain.
    pub fn find(error: &anyhow::Error) -> Option<Self> {
        error
            .chain()
            .find_map(|cause| cause.downcast_ref::<Self>().copied())
    }
}

impl fmt::Display for UnsafeRpcAlreadySubmitted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(codes::UNSAFE_RPC_ALREADY_SUBMITTED.as_str())
    }
}

impl std::error::Error for UnsafeRpcAlreadySubmitted {}

pub(crate) struct ValidatedUnsafeRpc {
    pub(crate) transport: UnsafeRpcTransport,
    pub(crate) cgi: u16,
    pub(crate) path: String,
    pub(crate) body: Zeroizing<Vec<u8>>,
    pub(crate) prepend_scene: Option<u32>,
    pub(crate) timeout: Duration,
    pub(crate) request_hash: String,
}

pub(crate) fn validate_unsafe_idempotency_key(key: &str) -> Result<&str> {
    ensure!(
        !key.is_empty()
            && key.len() <= MAX_IDEMPOTENCY_KEY_BYTES
            && key.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
        codes::INVALID_IDEMPOTENCY_KEY
    );
    Ok(key)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(crate) fn validate_unsafe_rpc_request(input: &UnsafeRpcRequest) -> Result<ValidatedUnsafeRpc> {
    if input.transport != UnsafeRpcTransport::Short {
        bail!(codes::UNSUPPORTED_TRANSPORT);
    }
    if input.cgi == 0 || validate_raw_rpc_path(&input.path).is_err() {
        bail!(codes::INVALID_RAW_RPC_REQUEST);
    }
    if input.base_request == UnsafeRpcBaseRequestMode::Caller && input.base_request_scene.is_some()
    {
        bail!(codes::INVALID_RAW_RPC_REQUEST);
    }
    let timeout_secs = input
        .timeout_seconds
        .unwrap_or(DEFAULT_UNSAFE_RPC_TIMEOUT_SECONDS);
    let timeout = Duration::from_secs(u64::from(timeout_secs));
    if !(MIN_RAW_RPC_TIMEOUT..=MAX_RAW_RPC_TIMEOUT).contains(&timeout) {
        bail!(codes::INVALID_RAW_RPC_REQUEST);
    }
    // Reject absurdly oversized base64 strings before decoding.
    let max_b64 = MAX_RAW_RPC_REQUEST_BYTES.div_ceil(3) * 4 + 4;
    if input.body_base64.len() > max_b64 {
        bail!(codes::INVALID_RAW_RPC_BODY);
    }
    let decoded = Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(input.body_base64.as_bytes())
            .map_err(|_| anyhow::anyhow!(codes::INVALID_RAW_RPC_BODY))?,
    );
    if decoded.len() > MAX_RAW_RPC_REQUEST_BYTES {
        bail!(codes::INVALID_RAW_RPC_BODY);
    }
    let prepend_scene = match input.base_request {
        UnsafeRpcBaseRequestMode::Caller => None,
        UnsafeRpcBaseRequestMode::PrependField1 => {
            let scene = input.base_request_scene.unwrap_or(0);
            if validate_prepend_base_request_body(&decoded).is_err() {
                bail!(codes::INVALID_RAW_RPC_BODY);
            }
            Some(scene)
        }
    };
    let request_hash = compute_request_hash(
        input.transport,
        input.cgi,
        &input.path,
        prepend_scene,
        &decoded,
    );
    Ok(ValidatedUnsafeRpc {
        transport: input.transport,
        cgi: input.cgi,
        path: input.path.clone(),
        body: decoded,
        prepend_scene,
        timeout,
        request_hash,
    })
}

fn compute_request_hash(
    transport: UnsafeRpcTransport,
    cgi: u16,
    path: &str,
    prepend_scene: Option<u32>,
    body: &[u8],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(match transport {
        UnsafeRpcTransport::Short => b"short\0".as_slice(),
        UnsafeRpcTransport::Long => b"long\0".as_slice(),
    });
    hasher.update(cgi.to_be_bytes());
    hasher.update((path.len() as u64).to_be_bytes());
    hasher.update(path.as_bytes());
    match prepend_scene {
        None => hasher.update([0u8]),
        Some(scene) => {
            hasher.update([1u8]);
            hasher.update(scene.to_be_bytes());
        }
    }
    hasher.update((body.len() as u64).to_be_bytes());
    hasher.update(body);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
