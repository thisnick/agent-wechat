//! Logged-in account 24-hour personal text status: live icon catalog, live
//! active status readback, idempotent publish, and clear.
//!
//! Because official Linux WeChat does not store or sync personal statuses in
//! its profile databases, status reads and icon lookups query WeChat live and
//! keep no settled-state copy in the profile or sidecar. Only a short-lived
//! sealed idempotency receipt (`text-status-idempotency:<sha256>`, 7-day
//! retention) is written around publish calls so retries never duplicate a
//! visible status update.
use super::*;
use crate::text_status_types::{
    catalog_from_proto, check_audience_excludes_self, entry_to_own_status, sha256_hex,
    validate_idempotency_key, validate_set_input, NormalizedSetInput, OwnTextStatus,
    OwnTextStatusClearResult, OwnTextStatusView, SetOwnTextStatusInput, TextStatusIconCatalog,
    CUSTOM_TEXT_STATUS_ICON_ID,
};
use anyhow::ensure;
use wechat_protocol::text_status as proto;

const IDEMPOTENCY_PREFIX: &str = "text-status-idempotency:";

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum PublishReceipt {
    Submitting {
        request_hash: String,
    },
    Succeeded {
        request_hash: String,
        status: OwnTextStatus,
    },
}

fn idempotency_runtime_key(key: &str) -> String {
    format!("{IDEMPOTENCY_PREFIX}{}", sha256_hex(key.as_bytes()))
}

fn now_unix_secs() -> u32 {
    u32::try_from(chrono::Utc::now().timestamp().max(0)).unwrap_or(0)
}

fn refused(error: anyhow::Error) -> anyhow::Error {
    match wechat_protocol::ServiceRejected::find(&error) {
        Some(rejected)
            if rejected.service == wechat_protocol::Service::TextStatus
                && !wechat_protocol::is_session_rejected(&error) =>
        {
            error.context(codes::TEXT_STATUS_REJECTED)
        }
        _ => error,
    }
}

fn definite_not_published(error: &anyhow::Error) -> bool {
    super::favorites::not_sent(error)
        || wechat_protocol::ServiceRejected::find(error).is_some()
        || wechat_protocol::is_session_rejected(error)
}

fn note_unsaved(saved: Result<()>) {
    if let Err(error) = saved {
        eprintln!("[wechat-text-status] credentials after a change not saved: {error:#}");
    }
}

impl Core {
    /// Fetch the live catalog of active personal text-status icons from WeChat.
    pub async fn text_status_icons(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<TextStatusIconCatalog> {
        let now = now_unix_secs();
        let (catalog, saved) = self
            .text_status_request(account, true, move |upstream, state| {
                upstream.fetch_text_status_icons(state, Some(now))
            })
            .await?;
        saved?;
        Ok(catalog_from_proto(account, catalog))
    }

    /// Read the logged-in account's currently active 24-hour status live from WeChat.
    /// Returns `status: None` when no status is active or the latest status has expired.
    pub async fn own_text_status(self: &Arc<Self>, account: &str) -> Result<OwnTextStatusView> {
        let now = now_unix_secs();
        let (active, saved) = self
            .text_status_request(account, true, move |upstream, state| {
                let entries = upstream.fetch_text_status_histories(state, 1)?;
                let Some(entry) = entries.into_iter().find(|entry| entry.expire_time > now) else {
                    return Ok(None);
                };
                let fallback = if entry.icon_label.is_empty() || entry.icon_label == entry.icon_id {
                    upstream
                        .fetch_text_status_icons(state, Some(now))
                        .ok()
                        .and_then(|catalog| {
                            catalog
                                .groups
                                .into_iter()
                                .flat_map(|group| group.icons.into_iter())
                                .find(|icon| icon.id == entry.icon_id)
                                .map(|icon| icon.label)
                        })
                } else {
                    None
                };
                Ok(Some(entry_to_own_status(entry, fallback.as_deref())))
            })
            .await?;
        saved?;
        Ok(OwnTextStatusView {
            account_id: account.to_owned(),
            status: active,
        })
    }

    /// End the logged-in account's currently active 24-hour status, if any.
    /// Repeating this when no status is active is a harmless no-op.
    pub async fn clear_own_text_status(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<OwnTextStatusClearResult> {
        self.require_signed_in_for_status(account)?;
        let turn = self.lock_operation(account, "text_status").await?;
        let now = now_unix_secs();
        let (cleared_id, saved) = self
            .text_status_request(account, true, move |upstream, state| {
                let _turn = turn;
                let entries = upstream.fetch_text_status_histories(state, 1)?;
                let Some(active) = entries.into_iter().find(|entry| entry.expire_time > now) else {
                    return Ok(None);
                };
                upstream.clear_text_status(state, &active.status_id)?;
                Ok(Some(active.status_id))
            })
            .await?;
        note_unsaved(saved);
        Ok(OwnTextStatusClearResult {
            account_id: account.to_owned(),
            cleared: cleared_id.is_some(),
            cleared_status_id: cleared_id,
        })
    }

    /// Publish or replace the logged-in account's 24-hour personal text status.
    /// Protected by a sealed idempotency receipt so retrying with the same key
    /// never publishes twice and mismatches fail with `idempotency_conflict`.
    pub async fn set_own_text_status(
        self: &Arc<Self>,
        account: &str,
        idempotency_key: &str,
        input: &SetOwnTextStatusInput,
    ) -> Result<OwnTextStatus> {
        validate_idempotency_key(idempotency_key)?;
        let normalized = validate_set_input(input)?;
        self.require_signed_in_for_status(account)?;
        let turn = self.lock_operation(account, "text_status").await?;
        let runtime_key = idempotency_runtime_key(idempotency_key);
        let client_msg_id = format!("aw_{}", &sha256_hex(idempotency_key.as_bytes())[..24]);

        self.session_request(account, "text_status_publish", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let _turn = turn;
                core.execute_publish_locked(
                    guard,
                    &account,
                    &fence,
                    &runtime_key,
                    &client_msg_id,
                    normalized,
                )
            })
            .await
        })
        .await
    }

    fn require_signed_in_for_status(&self, account: &str) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        Ok(())
    }

    fn load_publish_receipt(
        &self,
        account: &str,
        runtime_key: &str,
    ) -> Result<Option<PublishReceipt>> {
        let Some(sealed) = self.store.runtime(account, runtime_key)? else {
            return Ok(None);
        };
        let plain = self.vault.open_record(account, runtime_key, &sealed)?;
        Ok(Some(serde_json::from_slice(&plain)?))
    }

    fn save_publish_receipt(
        &self,
        account: &str,
        runtime_key: &str,
        receipt: &PublishReceipt,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(receipt)?;
        let sealed = self.vault.seal(account, runtime_key, &bytes)?;
        self.store.put_runtime(account, runtime_key, &sealed)
    }

    fn check_publish_receipt(
        &self,
        account: &str,
        runtime_key: &str,
        expected_hash: &str,
    ) -> Result<Option<OwnTextStatus>> {
        let Some(existing) = self.load_publish_receipt(account, runtime_key)? else {
            return Ok(None);
        };
        match existing {
            PublishReceipt::Succeeded {
                request_hash,
                status,
            } => {
                ensure!(request_hash == expected_hash, codes::IDEMPOTENCY_CONFLICT);
                Ok(Some(status))
            }
            PublishReceipt::Submitting { request_hash } => {
                ensure!(request_hash == expected_hash, codes::IDEMPOTENCY_CONFLICT);
                bail!(codes::TEXT_STATUS_UNCERTAIN);
            }
        }
    }

    fn execute_publish_locked(
        self: &Arc<Self>,
        guard: tokio::sync::OwnedMutexGuard<()>,
        account: &str,
        fence: &SessionFence,
        runtime_key: &str,
        client_msg_id: &str,
        input: NormalizedSetInput,
    ) -> Result<OwnTextStatus> {
        let desired = self.store.runtime(account, "desired")?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        if let Some(status) =
            self.check_publish_receipt(account, runtime_key, &input.request_hash)?
        {
            return Ok(status);
        }

        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        let now = now_unix_secs();
        let (mut state, expected, _) = self.load_network_inputs(account, fence)?;
        check_audience_excludes_self(&input.visibility, &state.own_username)?;

        // Validate the icon ID against the live active icon catalog before
        // recording a submitting receipt or publishing to WeChat.
        let catalog = permit
            .transfer(self, account, || {
                self.account_upstream(account)?
                    .fetch_text_status_icons(&mut state, Some(now))
            })
            .map_err(|err| {
                self.interrupted_request_error(
                    account,
                    fence,
                    desired.as_deref(),
                    true,
                    refused(err),
                )
            })?;
        self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
        let catalog_icon = catalog
            .groups
            .iter()
            .flat_map(|group| group.icons.iter())
            .find(|icon| icon.id == input.icon_id)
            .ok_or_else(|| anyhow::anyhow!(codes::INVALID_TEXT_STATUS))?;
        let resolved_label = if input.icon_id == CUSTOM_TEXT_STATUS_ICON_ID {
            input
                .icon_label
                .clone()
                .ok_or_else(|| anyhow::anyhow!(codes::INVALID_TEXT_STATUS))?
        } else {
            input
                .icon_label
                .clone()
                .unwrap_or_else(|| catalog_icon.label.clone())
        };

        // Re-check the idempotency receipt after re-acquiring the account lock
        // from the icon catalog request so concurrent duplicate keys cannot race.
        if let Some(status) =
            self.check_publish_receipt(account, runtime_key, &input.request_hash)?
        {
            return Ok(status);
        }

        // Reload fresh session inputs after catalog fetch, then record
        // `Submitting` before sending so an interrupted publish never retries blindly.
        let (mut state, expected, _) = self.load_network_inputs(account, fence)?;
        self.save_publish_receipt(
            account,
            runtime_key,
            &PublishReceipt::Submitting {
                request_hash: input.request_hash.clone(),
            },
        )?;
        let publish_req = proto::PublishTextStatusInput {
            icon_id: input.icon_id.clone(),
            icon_label: resolved_label.clone(),
            text: input.text.clone(),
            visibility: (&input.visibility).into(),
            existing_id: None,
            background_id: None,
            now_unix: now,
            client_msg_id: Some(client_msg_id.to_owned()),
        };

        let published = permit.transfer(self, account, || {
            let upstream = self
                .account_upstream(account)
                .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
            upstream.publish_text_status(&mut state, &publish_req)
        });
        let entry = match published {
            Ok(entry) => entry,
            Err(err) => {
                let not_published = definite_not_published(&err);
                if not_published {
                    let _ = self.store.clear_runtime(account, runtime_key);
                }
                let mapped = self.interrupted_request_error(
                    account,
                    fence,
                    desired.as_deref(),
                    false,
                    refused(err),
                );
                return Err(if not_published {
                    mapped
                } else {
                    mapped.context(codes::TEXT_STATUS_UNCERTAIN)
                });
            }
        };

        let status = entry_to_own_status(entry, Some(&resolved_label));
        let _ = self.save_publish_receipt(
            account,
            runtime_key,
            &PublishReceipt::Succeeded {
                request_hash: input.request_hash,
                status: status.clone(),
            },
        );
        let saved = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        note_unsaved(saved);
        Ok(status)
    }

    async fn text_status_request<T>(
        self: &Arc<Self>,
        account: &str,
        repeatable: bool,
        send: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState) -> Result<T>
            + Send
            + 'static,
    ) -> Result<(T, Result<()>)>
    where
        T: Send + 'static,
    {
        self.require_signed_in_for_status(account)?;
        self.session_request(account, "text_status", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let desired = core.store.runtime(&account, "desired")?;
                if core.account_status(&account)?["authenticated"] != true {
                    bail!(codes::AUTH_REQUIRED);
                }
                let (mut state, expected, _) = core.load_network_inputs(&account, &fence)?;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let reply = permit
                    .transfer(&core, &account, || {
                        let upstream = core.account_upstream(&account).map_err(|err| {
                            err.context(wechat_protocol::NativeRequestNotSubmitted)
                        })?;
                        send(upstream.as_ref(), &mut state)
                    })
                    .map_err(|err| {
                        core.interrupted_request_error(
                            &account,
                            &fence,
                            desired.as_deref(),
                            repeatable,
                            refused(err),
                        )
                    })?;
                let saved = core.save_network_state(
                    &account,
                    &state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                );
                Ok((reply, saved))
            })
            .await
        })
        .await
    }
}

#[cfg(test)]
#[path = "text_status_tests.rs"]
mod tests;
