//! Raw authenticated short-link RPC request and reply types.
//!
//! Callers supply the numeric command ID, short-link path and payload bytes.
//! Request and reply bodies are zeroized on drop and redacted from `Debug`
//! output so payload bytes are never written to logs, traces, errors or panics.

use crate::{protobuf as p, wire, AccountState};
use anyhow::{ensure, Result};
use std::{fmt, time::Duration};
use zeroize::{Zeroize, Zeroizing};

/// Maximum decoded request body accepted for a raw authenticated RPC (512 KiB).
pub const MAX_RAW_RPC_REQUEST_BYTES: usize = 512 * 1024;
/// Default maximum decoded reply body returned for a raw authenticated RPC (4 MiB).
pub const MAX_RAW_RPC_REPLY_BYTES: usize = 4 * 1024 * 1024;
/// Maximum byte length of a raw authenticated RPC short-link path.
pub const MAX_RAW_RPC_PATH_BYTES: usize = 256;
/// Minimum per-request timeout accepted for a raw authenticated RPC.
pub const MIN_RAW_RPC_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum per-request timeout accepted for a raw authenticated RPC.
pub const MAX_RAW_RPC_TIMEOUT: Duration = Duration::from_secs(60);

/// Error returned when a raw authenticated RPC reply exceeds its configured byte cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawRpcReplyTooLarge;

impl fmt::Display for RawRpcReplyTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("raw RPC reply exceeded size limit")
    }
}

impl std::error::Error for RawRpcReplyTooLarge {}

/// Raw authenticated short-link request sent on an active account session.
pub struct RawRpcRequest {
    cgi: u16,
    path: String,
    body: Vec<u8>,
    prepend_base_request_scene: Option<u32>,
    timeout: Option<Duration>,
    max_reply_bytes: usize,
}

impl RawRpcRequest {
    /// Construct a raw authenticated short-link request with caller-owned payload bytes.
    pub fn new(cgi: u16, path: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            cgi,
            path: path.into(),
            body,
            prepend_base_request_scene: None,
            timeout: None,
            max_reply_bytes: MAX_RAW_RPC_REPLY_BYTES,
        }
    }

    /// Prepend protobuf field 1 (`BaseRequest`) built from the active session using `scene`.
    pub fn with_prepend_base_request_scene(mut self, scene: u32) -> Self {
        self.prepend_base_request_scene = Some(scene);
        self
    }

    /// Override the transport timeout for this request (must be within 1..=60 seconds).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Numeric command identifier for the authenticated short-link envelope.
    pub fn cgi(&self) -> u16 {
        self.cgi
    }

    /// Short-link request path (for example `/cgi-bin/micromsg-bin/...`).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Caller-supplied payload bytes (redacted from `Debug` and zeroized on drop).
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Optional scene used to prepend protobuf field 1 (`BaseRequest`) from the live session.
    pub fn prepend_base_request_scene(&self) -> Option<u32> {
        self.prepend_base_request_scene
    }

    /// Optional per-request transport timeout override.
    pub fn timeout(&self) -> Option<Duration> {
        self.timeout
    }

    /// Maximum reply payload length accepted for this request.
    pub fn max_reply_bytes(&self) -> usize {
        self.max_reply_bytes
    }

    /// Validate structural bounds (command ID, path syntax, body size and timeout)
    /// without inspecting or echoing payload bytes.
    pub fn validate(&self) -> Result<()> {
        ensure!(self.cgi != 0, "invalid raw RPC command identifier");
        validate_raw_rpc_path(&self.path)?;
        ensure!(
            self.body.len() <= MAX_RAW_RPC_REQUEST_BYTES,
            "raw RPC request body exceeds maximum length"
        );
        if let Some(timeout) = self.timeout {
            ensure!(
                (MIN_RAW_RPC_TIMEOUT..=MAX_RAW_RPC_TIMEOUT).contains(&timeout),
                "raw RPC timeout out of bounds"
            );
        }
        if self.prepend_base_request_scene.is_some() {
            validate_prepend_base_request_body(&self.body)?;
        }
        Ok(())
    }

    /// Encode the wire payload bytes for `state`, optionally prepending `BaseRequest` as field 1.
    pub(crate) fn encode_for_state(&self, state: &AccountState) -> Result<Zeroizing<Vec<u8>>> {
        self.validate()?;
        let Some(scene) = self.prepend_base_request_scene else {
            return Ok(Zeroizing::new(self.body.clone()));
        };
        let base = Zeroizing::new(wire::base_request(&state.device, state.uin, scene)?);
        let prefix = Zeroizing::new(p::message(&[p::bytes(1, &base)])?);
        ensure!(
            prefix.len().saturating_add(self.body.len()) <= MAX_RAW_RPC_REQUEST_BYTES + 1024,
            "raw RPC request body exceeds maximum length after prepending BaseRequest"
        );
        let mut combined = Zeroizing::new(Vec::with_capacity(prefix.len() + self.body.len()));
        combined.extend_from_slice(&prefix);
        combined.extend_from_slice(&self.body);
        Ok(combined)
    }
}

impl Clone for RawRpcRequest {
    fn clone(&self) -> Self {
        Self {
            cgi: self.cgi,
            path: self.path.clone(),
            body: self.body.clone(),
            prepend_base_request_scene: self.prepend_base_request_scene,
            timeout: self.timeout,
            max_reply_bytes: self.max_reply_bytes,
        }
    }
}

impl fmt::Debug for RawRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawRpcRequest")
            .field("cgi", &self.cgi)
            .field("path", &self.path)
            .field("body_bytes", &self.body.len())
            .field(
                "prepend_base_request_scene",
                &self.prepend_base_request_scene,
            )
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl Drop for RawRpcRequest {
    fn drop(&mut self) {
        self.body.zeroize();
    }
}

/// Verified raw reply returned from an authenticated short-link request.
pub struct RawRpcReply {
    body: Vec<u8>,
    cookie_updated: bool,
}

impl RawRpcReply {
    /// Construct a raw reply from verified decrypted bytes and whether the envelope carried a cookie.
    pub fn new(body: Vec<u8>, cookie_updated: bool) -> Self {
        Self {
            body,
            cookie_updated,
        }
    }

    /// Decrypted reply payload bytes (redacted from `Debug` and zeroized on drop).
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// True when the verified outer envelope carried a non-empty updated session cookie.
    pub fn cookie_updated(&self) -> bool {
        self.cookie_updated
    }
}

impl fmt::Debug for RawRpcReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawRpcReply")
            .field("body_bytes", &self.body.len())
            .field("cookie_updated", &self.cookie_updated)
            .finish()
    }
}

impl Drop for RawRpcReply {
    fn drop(&mut self) {
        self.body.zeroize();
    }
}

/// Validate a short-link RPC path: leading `/`, printable ASCII, no query/fragment/`..`, <= 256 bytes.
pub fn validate_raw_rpc_path(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty()
            && path.len() <= MAX_RAW_RPC_PATH_BYTES
            && path.starts_with('/')
            && path
                .bytes()
                .all(|b| (0x21..=0x7E).contains(&b) && b != b'?' && b != b'#' && b != b'\\')
            && !path.split('/').any(|segment| segment == ".."),
        "invalid raw RPC path"
    );
    Ok(())
}

/// Validate that a body meant to follow a prepended field-1 `BaseRequest` is valid protobuf wire
/// format and does not already contain a top-level field 1.
pub fn validate_prepend_base_request_body(body: &[u8]) -> Result<()> {
    let fields = p::decode(body).map_err(|_| anyhow::anyhow!("invalid raw RPC protobuf body"))?;
    ensure!(
        !fields.iter().any(|field| field.number == 1),
        "raw RPC body already contains protobuf field 1"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_request_and_reply_markers() {
        let marker = b"SECRET_BODY_MARKER_9911";
        let req = RawRpcRequest::new(222, "/cgi-bin/micromsg-bin/sendappmsg", marker.to_vec());
        let reply = RawRpcReply::new(marker.to_vec(), true);
        let req_debug = format!("{req:?}");
        let reply_debug = format!("{reply:?}");
        assert!(!req_debug.contains("SECRET_BODY_MARKER_9911"));
        assert!(!reply_debug.contains("SECRET_BODY_MARKER_9911"));
        assert!(req_debug.contains("body_bytes: 23"));
        assert!(reply_debug.contains("body_bytes: 23"));
    }

    #[test]
    fn path_validation_accepts_normal_paths_and_rejects_unsafe_syntax() {
        assert!(validate_raw_rpc_path("/cgi-bin/micromsg-bin/sendappmsg").is_ok());
        for bad in [
            "",
            "cgi-bin/no-leading-slash",
            "/cgi-bin/micromsg-bin/test?x=1",
            "/cgi-bin/micromsg-bin/test#frag",
            "/cgi-bin/../escape",
            "/cgi-bin/has space",
            "/cgi-bin/has\nnewline",
            "/cgi-bin/back\\slash",
        ] {
            assert!(validate_raw_rpc_path(bad).is_err(), "accepted {bad:?}");
        }
        assert!(validate_raw_rpc_path(&format!("/{}", "a".repeat(256))).is_err());
    }

    #[test]
    fn prepend_base_request_rejects_duplicate_field_1_and_invalid_protobuf() {
        let with_field_1 = p::message(&[p::uint(1, 7)]).unwrap();
        assert!(validate_prepend_base_request_body(&with_field_1).is_err());
        let with_field_2 = p::message(&[p::uint(2, 7)]).unwrap();
        assert!(validate_prepend_base_request_body(&with_field_2).is_ok());
        assert!(validate_prepend_base_request_body(&[]).is_ok());
        assert!(validate_prepend_base_request_body(&[0xff, 0xff, 0xff]).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod transport_tests {
        use super::*;
        use std::{
            collections::VecDeque,
            sync::{Arc, Mutex},
        };

        struct NoStreams;
        impl crate::transport::StreamTransport for NoStreams {
            fn connect<'a>(
                &'a self,
                _: &'a str,
                _: u16,
                _: std::time::Duration,
            ) -> crate::transport::TransportFuture<
                'a,
                Result<Box<dyn crate::transport::AsyncByteStream>>,
            > {
                Box::pin(async {
                    Err(anyhow::Error::new(
                        crate::transport::TransportError::Disconnected,
                    ))
                })
            }
        }

        struct FixedClock;
        impl crate::transport::Clock for FixedClock {
            fn monotonic_ms(&self) -> u64 {
                100
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000)
            }
        }

        struct CaptureHttp {
            session: crate::mmtls::ShortSession,
            replies: Mutex<VecDeque<Vec<u8>>>,
            paths: Mutex<Vec<String>>,
            packets: Mutex<Vec<Vec<u8>>>,
        }
        impl crate::transport::HttpTransport for CaptureHttp {
            fn send<'a>(
                &'a self,
                req: crate::transport::HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                let reply = self.replies.lock().unwrap().pop_front().unwrap();
                let outcome = crate::mmtls::tests::handle_mock_short_exchange(
                    &self.session,
                    &req.body,
                    &reply,
                )
                .map(|(path, _, packet, wire)| {
                    self.paths.lock().unwrap().push(path);
                    self.packets.lock().unwrap().push(packet);
                    crate::transport::HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: wire,
                    }
                });
                Box::pin(async move { outcome })
            }
        }

        fn mock_reply(state: &AccountState, cgi: u64, plain: &[u8], cookie: &[u8]) -> Vec<u8> {
            let cipher =
                crate::crypto::envelope_seal(plain, &state.response_key, b"", [0x33; 12]).unwrap();
            let mut tail = Vec::new();
            for value in [cgi, plain.len() as u64, plain.len() as u64, 0, 0] {
                tail.extend(p::varint(value));
            }
            let size = 10 + cookie.len() + tail.len();
            let flags = (13u16 << 12) | (2u16 << 8) | ((size as u16) << 2) | (cookie.len() as u16);
            let mut out = flags.to_le_bytes().to_vec();
            out.extend(0i32.to_be_bytes());
            out.extend(state.uin.to_be_bytes());
            out.extend(cookie);
            out.extend(tail);
            out.extend(cipher);
            out
        }

        fn test_account_and_session() -> (AccountState, crate::mmtls::ShortSession) {
            let account = AccountState {
                schema: 1,
                device: crate::DeviceProfile {
                    device_id: [b"A".as_slice(), &[1; 15]].concat(),
                    device_type: "UnifiedPCLinux x86_64".into(),
                    client_version: -227271398,
                },
                uin: 42,
                own_username: "synthetic_self".into(),
                cookie: vec![],
                session_key: vec![1; 16],
                request_key: vec![2; 24],
                response_key: vec![3; 24],
                auto_auth_key: vec![],
                key_info: vec![],
                database_password: vec![],
                auth_snapshot: Default::default(),
                long_host: "long.weixin.qq.com".into(),
                short_host: "short.weixin.qq.com".into(),
            };
            let session = crate::mmtls::ShortSession {
                access_psk: vec![0x42; 32],
                ticket: crate::mmtls::Ticket {
                    kind: 1,
                    lifetime: 3600,
                    reserved: 0,
                    nonce: vec![0x24; 12],
                    opaque: vec![0x17; 32],
                },
            };
            (account, session)
        }

        #[tokio::test]
        async fn raw_authenticated_rpc_guarded_prepends_base_request_adopts_cookie_and_enforces_guard(
        ) {
            let (initial, session) = test_account_and_session();
            let reply_plain = p::message(&[p::bytes(1, &p::int32(1, 0))]).unwrap();
            let http = Arc::new(CaptureHttp {
                session: session.clone(),
                replies: Mutex::new(VecDeque::from([mock_reply(
                    &initial,
                    222,
                    &reply_plain,
                    b"c2",
                )])),
                paths: Mutex::default(),
                packets: Mutex::default(),
            });
            let transport = crate::transport::ProtocolTransport::new(
                Arc::new(NoStreams),
                http.clone(),
                Arc::new(FixedClock),
            );
            let client = crate::NativeClient::from_account_with_transport(
                initial.clone(),
                crate::NativeOptions::default(),
                transport,
            )
            .unwrap();
            client.install_test_short_session("long.weixin.qq.com", session, 100);

            // 1. Pre-submit guard rejection aborts with NativeRequestNotSubmitted and sends 0 HTTP requests.
            let body = p::message(&[p::uint(2, 99)]).unwrap();
            let blocked = client
                .raw_authenticated_rpc_guarded(
                    RawRpcRequest::new(222, "/cgi-bin/micromsg-bin/sendappmsg", body.clone())
                        .with_prepend_base_request_scene(7),
                    || anyhow::bail!("revoked"),
                )
                .await
                .unwrap_err();
            assert!(blocked.is::<crate::NativeRequestNotSubmitted>());
            assert!(http.paths.lock().unwrap().is_empty());

            // 2. Normal guarded call prepends field-1 BaseRequest and adopts updated cookie.
            let reply = client
                .raw_authenticated_rpc_guarded(
                    RawRpcRequest::new(222, "/cgi-bin/micromsg-bin/sendappmsg", body)
                        .with_prepend_base_request_scene(7),
                    || Ok(()),
                )
                .await
                .unwrap();
            assert!(reply.cookie_updated());
            assert_eq!(reply.body(), reply_plain.as_slice());
            assert_eq!(client.export_account_state().unwrap().cookie, b"c2");

            let sent_packet = &http.packets.lock().unwrap()[0];
            let env = crate::business::split(sent_packet).unwrap();
            assert_eq!(env.cgi, 222);
            let sent_plain =
                crate::crypto::envelope_open(&env.payload, &initial.request_key, b"").unwrap();
            let fields = p::decode(&sent_plain).unwrap();
            let base_bytes = p::data(&fields, 1).unwrap();
            let base_fields = p::decode(base_bytes).unwrap();
            assert_eq!(p::scalar(&base_fields, 2).unwrap(), 42);
            assert_eq!(p::scalar(&base_fields, 6).unwrap(), 7);
            assert_eq!(p::scalar(&fields, 2).unwrap(), 99);
            assert_eq!(
                http.paths.lock().unwrap().as_slice(),
                ["/cgi-bin/micromsg-bin/sendappmsg"]
            );
        }

        #[tokio::test]
        async fn raw_authenticated_rpc_allows_non_micromsg_and_underscore_paths_and_detects_unchanged_cookie(
        ) {
            let (mut initial, session) = test_account_and_session();
            initial.cookie = b"c1".to_vec();
            let reply_plain = p::message(&[p::bytes(1, &p::int32(1, 0))]).unwrap();
            let http = Arc::new(CaptureHttp {
                session: session.clone(),
                replies: Mutex::new(VecDeque::from([
                    // Same cookie as initial ("c1") -> cookie_updated must be false.
                    mock_reply(&initial, 9001, &reply_plain, b"c1"),
                    mock_reply(&initial, 9002, &reply_plain, b"c3"),
                ])),
                paths: Mutex::default(),
                packets: Mutex::default(),
            });
            let transport = crate::transport::ProtocolTransport::new(
                Arc::new(NoStreams),
                http.clone(),
                Arc::new(FixedClock),
            );
            let client = crate::NativeClient::from_account_with_transport(
                initial,
                crate::NativeOptions::default(),
                transport,
            )
            .unwrap();
            client.install_test_short_session("long.weixin.qq.com", session, 100);

            let first = client
                .raw_authenticated_rpc_guarded(
                    RawRpcRequest::new(9001, "/cgi-bin/mmbiz-bin/custom_probe", vec![8, 1]),
                    || Ok(()),
                )
                .await
                .unwrap();
            assert!(!first.cookie_updated());
            assert_eq!(first.body(), reply_plain.as_slice());

            let second = client
                .raw_authenticated_rpc_guarded(
                    RawRpcRequest::new(9002, "/cgi-bin/micromsg-bin/custom_action", vec![8, 2]),
                    || Ok(()),
                )
                .await
                .unwrap();
            assert!(second.cookie_updated());
            assert_eq!(
                http.paths.lock().unwrap().as_slice(),
                [
                    "/cgi-bin/mmbiz-bin/custom_probe",
                    "/cgi-bin/micromsg-bin/custom_action"
                ]
            );
        }
    }
}
