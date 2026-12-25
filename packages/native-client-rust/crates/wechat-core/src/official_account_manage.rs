//! Official Account discovery (exact-ID search), follow, unfollow, and star mutations.
//!
//! Search returns an account- and session-bound opaque `targetRef` sealing WeChat's
//! `v3_…@stranger` identity and `v4_…@stranger` ticket so private tickets never leave
//! the daemon. Follow accepts either that `targetRef` (`Scene = 3`) or a direct
//! Official Account username (`Scene = 33`) and requires an idempotency key.

use crate::account_network::AccountNetworkPermit;
use crate::contact_requests::ContactMutation;
use crate::official_account_types::{
    count_menu_items, parse_menu_items, service_type_from_external, verify_source_from_external,
    OfficialAccountKind,
};
use crate::official_accounts::validate_official_account_id;
use crate::{blocking, Core};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use ts_rs::TS;
use wechat_error::codes;
use wechat_protocol::official_accounts::{
    decode_official_account_search, follow_official_account_request,
    search_official_account_request, FollowOfficialAccountTarget,
};
use wechat_protocol::{
    AccountState, ContactMark, ContactRequestTarget, ContactRpc, ServiceRejected,
};
use wechat_store::Operation;

const SEAL_PURPOSE: &str = "official-account-target";
const TARGET_TTL_SECONDS: i64 = 600;

/// Request body for searching an Official Account by exact public WeChat ID / alias.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialAccountSearchRequest {
    /// Exact public WeChat ID / alias of the Official Account to look up.
    pub query: String,
}

/// Public profile and opaque follow handle returned by exact-ID Official Account search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountSearchResult {
    /// Submitted discovery query.
    pub query: String,
    /// Display name returned by WeChat (nickname, alias, or query).
    pub display_name: String,
    /// Account nickname when returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub nickname: Option<String>,
    /// Public WeChat alias when returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    /// Category of the Official Account (`subscription`, `service`, `other`).
    pub kind: OfficialAccountKind,
    /// True when WeChat's Official Account verification bit is set (`verify_flag & 8`).
    pub verified: bool,
    /// Verification authority or organization description when returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub verify_info: Option<String>,
    /// Account introduction / signature when returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signature: Option<String>,
    /// True when the account advertises custom menu buttons.
    pub has_menu: bool,
    /// Total count of advertised custom menu buttons.
    pub menu_item_count: u32,
    /// True when this Official Account already matches a followed account in the profile.
    pub followed: bool,
    /// Existing local Official Account username (`gh_…`) when `followed` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub existing_account_id: Option<String>,
    /// Account- and session-bound opaque token to pass to `POST /official-accounts` to follow.
    /// Omitted if WeChat did not issue a follow ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_ref: Option<String>,
    /// Unix timestamp in seconds when `targetRef` expires.
    #[ts(type = "number")]
    pub expires_at: i64,
}

/// Request body for following an Official Account by direct ID (`gh_…`) or search `targetRef`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FollowOfficialAccountRequest {
    /// Direct Official Account username (for example `gh_…`). Mutually exclusive with `targetRef`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Opaque `targetRef` returned by `POST /official-accounts/search`. Mutually exclusive with `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_ref: Option<String>,
}

/// Request body for starring or unstarring a followed Official Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialAccountStarRequest {
    /// True to star the Official Account; false to remove the star.
    pub starred: bool,
}

#[derive(Serialize, Deserialize)]
struct SealedOfficialAccountTarget {
    username: String,
    ticket: String,
    query: String,
    #[serde(default)]
    alias: Option<String>,
    session: String,
    epoch: Option<Vec<u8>>,
    expires: i64,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Core {
    /// Look up one Official Account by exact public WeChat ID / alias without modifying state.
    pub async fn search_official_account(
        self: &Arc<Self>,
        account: &str,
        query: &str,
    ) -> Result<OfficialAccountSearchResult> {
        let trimmed = query.trim();
        ensure!(
            !trimmed.is_empty() && trimmed.len() <= 512 && !trimmed.chars().any(char::is_control),
            codes::INVALID_REQUEST
        );
        let query = trimmed.to_owned();
        self.session_request(account, "official_account_search", |fence| {
            let query = query.clone();
            async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                blocking(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let rpc = search_official_account_request(&state, &query)?;
                    let raw = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .contact_rpc_raw(&mut state, &rpc)
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    let found = decode_official_account_search(&raw).map_err(|error| {
                        if let Some(rejected) = ServiceRejected::find(&error) {
                            if rejected.is_session_rejected() {
                                error
                            } else if matches!(rejected.code, -4 | -24) {
                                anyhow::anyhow!(codes::OFFICIAL_ACCOUNT_NOT_FOUND)
                            } else {
                                error.context(codes::OFFICIAL_ACCOUNT_UPSTREAM_REJECTED)
                            }
                        } else {
                            anyhow::anyhow!(codes::OFFICIAL_ACCOUNT_REPLY_INVALID)
                        }
                    })?;
                    ensure!(
                        (found.verify_flag & 8) != 0,
                        codes::OFFICIAL_ACCOUNT_NOT_FOUND
                    );
                    let menu = parse_menu_items(found.external_info.as_deref());
                    let menu_item_count = count_menu_items(&menu);
                    let service_type =
                        service_type_from_external(found.external_info.as_deref()).unwrap_or(0);
                    let verify_info = found
                        .verify_info
                        .clone()
                        .or_else(|| verify_source_from_external(found.external_info.as_deref()));
                    let display_name = found
                        .nickname
                        .clone()
                        .or_else(|| found.alias.clone())
                        .unwrap_or_else(|| query.clone());
                    let reader = core.profile_reader_owned(&account)?;
                    let existing = reader.official_accounts()?.into_iter().find(|row| {
                        row.username.eq_ignore_ascii_case(&query)
                            || row.username.eq_ignore_ascii_case(&found.username)
                            || row
                                .alias
                                .as_deref()
                                .is_some_and(|a| a.eq_ignore_ascii_case(&query))
                            || found.alias.as_deref().is_some_and(|fa| {
                                row.alias
                                    .as_deref()
                                    .is_some_and(|a| a.eq_ignore_ascii_case(fa))
                            })
                    });
                    let expires = wechat_store::unix_seconds() + TARGET_TTL_SECONDS;
                    let target_ref = if found.ticket.is_empty() {
                        None
                    } else {
                        let sealed_target = SealedOfficialAccountTarget {
                            username: found.username,
                            ticket: found.ticket,
                            query: query.clone(),
                            alias: found.alias.clone(),
                            session: sha256_hex(&state.session_key),
                            epoch: core.store.runtime(&account, "logout-epoch")?,
                            expires,
                        };
                        let cipher = core.vault.seal(
                            &account,
                            SEAL_PURPOSE,
                            &serde_json::to_vec(&sealed_target)?,
                        )?;
                        Some(URL_SAFE_NO_PAD.encode(cipher))
                    };
                    Ok(OfficialAccountSearchResult {
                        query,
                        display_name,
                        nickname: found.nickname,
                        alias: found.alias,
                        kind: OfficialAccountKind::from_service_type(service_type),
                        verified: (found.verify_flag & 8) != 0,
                        verify_info,
                        signature: found.signature,
                        has_menu: menu_item_count > 0,
                        menu_item_count,
                        followed: existing.is_some(),
                        existing_account_id: existing.map(|row| row.username),
                        target_ref,
                        expires_at: expires,
                    })
                })
                .await
            }
        })
        .await
    }

    /// Follow an Official Account using either a direct ID (`gh_…`) or a `targetRef` from search.
    pub async fn follow_official_account(
        self: &Arc<Self>,
        account: &str,
        input: FollowOfficialAccountRequest,
        idempotency_key: &str,
    ) -> Result<Operation> {
        let id = input
            .id
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let target_ref = input
            .target_ref
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        ensure!(id.is_some() ^ target_ref.is_some(), codes::INVALID_REQUEST);
        if let Some(ref direct) = id {
            validate_official_account_id(direct)?;
        }
        self.mutate_contact(
            account,
            ContactMutation::FollowOfficialAccount { id, target_ref },
            idempotency_key,
        )
        .await
    }

    /// Unfollow a saved Official Account via CGI 681 opcode 4 (`remove_contact_request`).
    pub async fn unfollow_official_account(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        key: &str,
    ) -> Result<Operation> {
        validate_official_account_id(id)?;
        let target = id.to_owned();
        let core_check = self.clone();
        let account_check = account.to_owned();
        let target_check = target.clone();
        blocking(move || {
            let exists = core_check
                .profile_reader_owned(&account_check)?
                .official_account(&target_check)?
                .is_some();
            ensure!(exists, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
            Ok(())
        })
        .await?;
        self.mutate_contact(
            account,
            ContactMutation::RemoveContact { username: target },
            key,
        )
        .await
    }

    /// Star or unstar a followed Official Account (`contact.flag` bit `0x40`).
    pub async fn set_official_account_starred(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        starred: bool,
        key: &str,
    ) -> Result<Operation> {
        validate_official_account_id(id)?;
        let target = id.to_owned();
        let core_check = self.clone();
        let account_check = account.to_owned();
        let target_check = target.clone();
        blocking(move || {
            let row = core_check
                .profile_reader_owned(&account_check)?
                .official_account(&target_check)?
                .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
            ensure!((row.flag & 1) != 0, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
            Ok(())
        })
        .await?;
        self.mutate_contact(
            account,
            ContactMutation::SetOfficialAccountStar {
                username: target,
                starred,
            },
            key,
        )
        .await
    }

    /// Prepare the `verifyuser` RPC for `ContactMutation::FollowOfficialAccount`.
    pub(crate) fn follow_official_account_rpc(
        &self,
        account: &str,
        id: Option<&str>,
        target_ref: Option<&str>,
        state: &AccountState,
    ) -> Result<(Option<ContactRpc>, Option<ContactRequestTarget>)> {
        match (id, target_ref) {
            (Some(direct), None) => {
                validate_official_account_id(direct)?;
                let existing = self
                    .profile_reader_owned(account)?
                    .official_account(direct)?;
                ensure!(
                    direct.strip_prefix("gh_").is_some_and(|s| !s.is_empty()) || existing.is_some(),
                    codes::INVALID_OFFICIAL_ACCOUNT
                );
                let target = ContactRequestTarget {
                    username: direct.to_owned(),
                    ticket: String::new(),
                    scene: 33,
                };
                if existing.is_some_and(|row| (row.flag & 1) != 0) {
                    return Ok((None, Some(target)));
                }
                let rpc = follow_official_account_request(
                    state,
                    &FollowOfficialAccountTarget::DirectId {
                        username: direct.to_owned(),
                    },
                )?;
                Ok((Some(rpc), Some(target)))
            }
            (None, Some(reference)) => {
                let opened = self.open_official_account_target(account, reference, state)?;
                let reader = self.profile_reader_owned(account)?;
                let existing_username = reader
                    .contact_for_request(&opened.username)?
                    .and_then(|c| reader.official_account(&c.username).ok().flatten())
                    .filter(|row| (row.flag & 1) != 0)
                    .map(|row| row.username)
                    .or_else(|| {
                        reader
                            .official_accounts()
                            .ok()?
                            .into_iter()
                            .find(|row| {
                                (row.flag & 1) != 0
                                    && (row.username.eq_ignore_ascii_case(&opened.username)
                                        || row.username.eq_ignore_ascii_case(&opened.query)
                                        || row.alias.as_deref().is_some_and(|a| {
                                            a.eq_ignore_ascii_case(&opened.query)
                                                || opened
                                                    .alias
                                                    .as_deref()
                                                    .is_some_and(|oa| a.eq_ignore_ascii_case(oa))
                                        }))
                            })
                            .map(|row| row.username)
                    });
                if let Some(canonical) = existing_username {
                    return Ok((
                        None,
                        Some(ContactRequestTarget {
                            username: canonical,
                            ticket: String::new(),
                            scene: 3,
                        }),
                    ));
                }
                let target = ContactRequestTarget {
                    username: opened.username.clone(),
                    ticket: opened.ticket.clone(),
                    scene: 3,
                };
                let rpc = follow_official_account_request(
                    state,
                    &FollowOfficialAccountTarget::SearchMatch {
                        username: opened.username,
                        ticket: opened.ticket,
                    },
                )?;
                Ok((Some(rpc), Some(target)))
            }
            _ => anyhow::bail!(codes::INVALID_REQUEST),
        }
    }

    /// Prepare the `oplog` opcode-2 Star RPC for a followed Official Account.
    pub(crate) fn official_account_star_rpc(
        &self,
        account: &str,
        username: &str,
        starred: bool,
    ) -> Result<Option<ContactRpc>> {
        validate_official_account_id(username)?;
        let row = self
            .profile_reader_owned(account)?
            .official_account(username)?
            .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
        ensure!((row.flag & 1) != 0, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
        self.ensure_no_active_contact_privacy(account, username, None)?;
        let record = self.current_wechat_record(account, username)?;
        wechat_protocol::contact_mark_request(&record, ContactMark::Star, starred)
    }

    fn open_official_account_target(
        &self,
        account: &str,
        reference: &str,
        state: &AccountState,
    ) -> Result<SealedOfficialAccountTarget> {
        ensure!(
            reference.len() <= 131072,
            codes::OFFICIAL_ACCOUNT_TARGET_INVALID
        );
        let decode = || -> Result<SealedOfficialAccountTarget> {
            Ok(serde_json::from_slice(&self.vault.open_record(
                account,
                SEAL_PURPOSE,
                &URL_SAFE_NO_PAD.decode(reference)?,
            )?)?)
        };
        let target =
            decode().map_err(|_| anyhow::anyhow!(codes::OFFICIAL_ACCOUNT_TARGET_INVALID))?;
        ensure!(
            target.expires >= wechat_store::unix_seconds()
                && target.session == sha256_hex(&state.session_key)
                && target.epoch == self.store.runtime(account, "logout-epoch")?,
            codes::OFFICIAL_ACCOUNT_TARGET_STALE
        );
        Ok(target)
    }
}
