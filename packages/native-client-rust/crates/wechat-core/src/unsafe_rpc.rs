//! Opt-in raw authenticated WeChat RPC (`POST /v1/accounts/{a}/unsafe/rpc`).
//!
//! No CGI blocklist is applied. Request and reply bytes are never logged, stored in
//! the sidecar, attached to errors, or formatted in `Debug`. A body-free sealed
//! idempotency receipt (`unsafe-rpc:<sha256>`, 24-hour retention) prevents accidental
//! duplicate submission across retries and daemon restarts.

use super::*;
use crate::unsafe_rpc_types::{
    sha256_hex, validate_unsafe_idempotency_key, validate_unsafe_rpc_request,
    UnsafeRpcAlreadySubmitted, UnsafeRpcEnvelopeRejected, UnsafeRpcPriorState, UnsafeRpcRequest,
    UnsafeRpcResponse, ValidatedUnsafeRpc,
};
use anyhow::ensure;
use base64::Engine as _;
use wechat_protocol::raw_rpc::{RawRpcReplyTooLarge, RawRpcRequest, MAX_RAW_RPC_REPLY_BYTES};
use zeroize::Zeroizing;

const UNSAFE_RPC_RECEIPT_PREFIX: &str = "unsafe-rpc:";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsafeRpcReceipt {
    request_hash: String,
    cgi: u16,
    path: String,
    state: StoredReceiptState,
    recorded_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredReceiptState {
    Submitting,
    Completed,
    Uncertain,
}

impl StoredReceiptState {
    const fn prior_state(self) -> UnsafeRpcPriorState {
        match self {
            Self::Completed => UnsafeRpcPriorState::Completed,
            Self::Submitting | Self::Uncertain => UnsafeRpcPriorState::Uncertain,
        }
    }
}

fn receipt_runtime_key(idempotency_key: &str) -> String {
    format!(
        "{UNSAFE_RPC_RECEIPT_PREFIX}{}",
        sha256_hex(idempotency_key.as_bytes())
    )
}

fn is_pre_submit(error: &anyhow::Error) -> bool {
    error.is::<wechat_protocol::NativeRequestNotSubmitted>()
        || error.chain().any(|cause| {
            cause
                .downcast_ref::<wechat_protocol::NativeRequestNotSubmitted>()
                .is_some()
        })
}

impl Core {
    /// Enable or disable the opt-in `/unsafe/*` routes on this backend. Off by default.
    pub fn configure_allow_unsafe_protocol(&self, allow: bool) {
        self.allow_unsafe_protocol.store(allow, Ordering::Release);
    }

    /// True when the daemon's server configuration enabled `/unsafe/*` routes.
    pub fn allows_unsafe_protocol(&self) -> bool {
        self.allow_unsafe_protocol.load(Ordering::Acquire)
    }

    /// Execute one raw authenticated short-link request on `account`'s active session.
    ///
    /// Enforces `allowUnsafeProtocol`, body-free idempotency deduplication, account
    /// mutation guard, session fence, logout fence and credential-generation checks.
    /// Never retries automatically after submission and never logs or persists bodies.
    pub async fn execute_unsafe_rpc(
        self: &Arc<Self>,
        account: &str,
        idempotency_key: &str,
        input: &UnsafeRpcRequest,
    ) -> Result<UnsafeRpcResponse> {
        ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        let key = validate_unsafe_idempotency_key(idempotency_key)?;
        let validated = validate_unsafe_rpc_request(input)?;
        {
            let (core, acct) = (self.clone(), account.to_owned());
            blocking(move || core.require_connected_for_unsafe_rpc(&acct)).await?;
        }
        let turn = self.lock_operation(account, "unsafe_rpc").await?;
        let runtime_key = receipt_runtime_key(key);

        self.session_request(account, "unsafe_rpc", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let _turn = turn;
                core.execute_unsafe_rpc_locked(guard, &account, &fence, &runtime_key, validated)
            })
            .await
        })
        .await
    }

    fn require_connected_for_unsafe_rpc(&self, account: &str) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        let status = self.account_status(account)?;
        let desired = self.store.runtime(account, "desired")?;
        if status["authenticated"] != true || desired.as_deref() != Some(b"connected") {
            bail!(codes::AUTH_REQUIRED);
        }
        Ok(())
    }

    fn load_unsafe_rpc_receipt(
        &self,
        account: &str,
        runtime_key: &str,
    ) -> Result<Option<UnsafeRpcReceipt>> {
        let Some(sealed) = self.store.runtime(account, runtime_key)? else {
            return Ok(None);
        };
        let plain = Zeroizing::new(self.vault.open_record(account, runtime_key, &sealed)?);
        Ok(Some(serde_json::from_slice(&plain)?))
    }

    fn save_unsafe_rpc_receipt(
        &self,
        account: &str,
        runtime_key: &str,
        receipt: &UnsafeRpcReceipt,
    ) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(receipt)?);
        let sealed = self.vault.seal(account, runtime_key, &bytes)?;
        self.store.put_runtime(account, runtime_key, &sealed)
    }

    fn check_unsafe_rpc_receipt(
        &self,
        account: &str,
        runtime_key: &str,
        expected_hash: &str,
    ) -> Result<()> {
        let Some(existing) = self.load_unsafe_rpc_receipt(account, runtime_key)? else {
            return Ok(());
        };
        ensure!(
            existing.request_hash == expected_hash,
            codes::IDEMPOTENCY_CONFLICT
        );
        Err(anyhow::Error::new(UnsafeRpcAlreadySubmitted::new(
            existing.state.prior_state(),
        )))
    }

    fn make_unsafe_rpc_before_submit(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
    ) -> crate::upstream::TextSendGuard {
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        Box::new(move || {
            let check = crate::async_bridge::blocking_section(|| -> Result<()> {
                let current = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                core.session_state(&account, &fence)?;
                ensure!(
                    !core.stopping.load(Ordering::Acquire)
                        && core.store.runtime(&account, "desired")?.as_deref()
                            == Some(b"connected")
                        && core.store.saved_login_authorization_current(
                            &account,
                            &current,
                            fence.logout_epoch.as_deref(),
                        )?,
                    codes::SESSION_SUPERSEDED,
                );
                Ok(())
            });
            check.map_err(|error| error.context(wechat_protocol::NativeRequestNotSubmitted))
        })
    }

    fn execute_unsafe_rpc_locked(
        self: &Arc<Self>,
        guard: tokio::sync::OwnedMutexGuard<()>,
        account: &str,
        fence: &SessionFence,
        runtime_key: &str,
        validated: ValidatedUnsafeRpc,
    ) -> Result<UnsafeRpcResponse> {
        self.require_connected_for_unsafe_rpc(account)?;
        let desired = self.store.runtime(account, "desired")?;
        self.check_unsafe_rpc_receipt(account, runtime_key, &validated.request_hash)?;

        let (mut state, expected, _) = self.load_network_inputs(account, fence)?;
        let recorded_at = (self.clock)();
        let mut receipt = UnsafeRpcReceipt {
            request_hash: validated.request_hash.clone(),
            cgi: validated.cgi,
            path: validated.path.clone(),
            state: StoredReceiptState::Submitting,
            recorded_at,
        };
        self.save_unsafe_rpc_receipt(account, runtime_key, &receipt)?;

        let mut raw_request = RawRpcRequest::new(
            validated.cgi,
            validated.path.clone(),
            validated.body.to_vec(),
        )
        .with_timeout(validated.timeout);
        if let Some(scene) = validated.prepend_scene {
            raw_request = raw_request.with_prepend_base_request_scene(scene);
        }
        let before_submit = self.make_unsafe_rpc_before_submit(account, fence);
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };

        let outcome = permit.transfer(self, account, || {
            let upstream = self
                .account_upstream(account)
                .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
            upstream.raw_authenticated_rpc_guarded(&mut state, raw_request, before_submit)
        });

        let reply = match outcome {
            Ok(reply) => reply,
            Err(error) => {
                return Err(self.handle_unsafe_rpc_failure(
                    account,
                    fence,
                    desired.as_deref(),
                    runtime_key,
                    &mut receipt,
                    error,
                ));
            }
        };

        if reply.body().len() > MAX_RAW_RPC_REPLY_BYTES {
            receipt.state = StoredReceiptState::Completed;
            let _ = self.save_unsafe_rpc_receipt(account, runtime_key, &receipt);
            bail!(codes::UNSAFE_RPC_REPLY_TOO_LARGE);
        }

        receipt.state = StoredReceiptState::Completed;
        let _ = self.save_unsafe_rpc_receipt(account, runtime_key, &receipt);
        let saved = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        let cookie_updated = reply.cookie_updated() && saved.is_ok();
        let reply_bytes = reply.body().len();
        let reply_base64 = base64::engine::general_purpose::STANDARD.encode(reply.body());
        Ok(UnsafeRpcResponse {
            transport: validated.transport,
            cgi: validated.cgi,
            path: validated.path,
            reply_base64,
            reply_bytes,
            cookie_updated,
        })
    }

    fn handle_unsafe_rpc_failure(
        &self,
        account: &str,
        fence: &SessionFence,
        desired: Option<&[u8]>,
        runtime_key: &str,
        receipt: &mut UnsafeRpcReceipt,
        error: anyhow::Error,
    ) -> anyhow::Error {
        if is_pre_submit(&error) {
            let _ = self.store.clear_runtime(account, runtime_key);
            let mapped = self.interrupted_request_error(account, fence, desired, false, error);
            if wechat_error::ErrorCode::of(&mapped).is_none() {
                if let Some(code) = mapped
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<wechat_error::ErrorCode>().copied())
                {
                    return mapped.context(code);
                }
            }
            return mapped;
        }
        if error
            .chain()
            .any(|cause| cause.downcast_ref::<RawRpcReplyTooLarge>().is_some())
        {
            receipt.state = StoredReceiptState::Completed;
            let _ = self.save_unsafe_rpc_receipt(account, runtime_key, receipt);
            return anyhow::anyhow!(codes::UNSAFE_RPC_REPLY_TOO_LARGE);
        }
        if let Some(rejected) = wechat_protocol::ServiceRejected::find(&error) {
            if rejected.is_session_rejected() {
                // Outer -13 rejected the session before executing the CGI; clear the
                // receipt (matching `text_status.rs`) so a retry with the same key
                // works after `session_request` renews the session, while a failed
                // renewal signs the account out locally so retries fail with 409.
                let _ = self.store.clear_runtime(account, runtime_key);
                return anyhow::Error::new(*rejected);
            }
            receipt.state = StoredReceiptState::Completed;
            let _ = self.save_unsafe_rpc_receipt(account, runtime_key, receipt);
            return anyhow::Error::new(UnsafeRpcEnvelopeRejected::new(rejected.code));
        }
        // Any post-submit transport, timeout or decode failure leaves an uncertain outcome.
        // Never leak raw transport/decode error text that could contain bytes; never retry.
        receipt.state = StoredReceiptState::Uncertain;
        let _ = self.save_unsafe_rpc_receipt(account, runtime_key, receipt);
        anyhow::anyhow!(codes::UNSAFE_RPC_UNCERTAIN)
    }
}

#[cfg(test)]
#[path = "unsafe_rpc_tests.rs"]
mod tests;
