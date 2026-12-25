//! Official Account custom menu reading, idempotent custom menu clicks
//! (`clickcommand`, CGI 359), and read-only subscribe-message settings
//! (`subscribemsg`, CGI 2920).

use crate::{
    account_network::AccountNetworkPermit,
    blocking,
    contact_requests::ContactMutation,
    official_account_types::{
        parse_menu_items, OfficialAccountMenuItem, OfficialAccountMenuItemKind,
    },
    official_accounts::validate_official_account_id,
    Core,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use ts_rs::TS;
use wechat_error::codes;
use wechat_protocol::{
    official_accounts::{
        click_official_account_menu_request, SubscribeMsgReadAction, SubscribeMsgReply,
    },
    AccountState, ContactRpc, ServiceRejected,
};
use wechat_store::Operation;

const MAX_MENU_KEY_BYTES: usize = 1024;

/// Parsed custom menu tree for one Official Account from the saved profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountMenu {
    /// WeChat username of the Official Account.
    pub account_id: String,
    /// Display name of the Official Account.
    pub display_name: String,
    /// True when the saved metadata advertises at least one custom menu button.
    pub has_menu: bool,
    /// Top-level custom menu buttons (and their nested child items).
    pub buttons: Vec<OfficialAccountMenuItem>,
    /// Last attribute sync version stored in `biz_info.sync_version`, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sync_version: Option<String>,
}

/// Request body for clicking a custom menu button on a followed Official Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialAccountMenuClickRequest {
    /// Server-assigned button identifier from `GET /official-accounts/{id}/menu`.
    pub button_id: u32,
    /// Event key of the `click` button from `GET /official-accounts/{id}/menu`.
    pub key: String,
}

/// One authorized subscribe-message template returned by WeChat (`subscribemsg`, CGI 2920).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountNoticeTemplate {
    /// Server-assigned template identifier.
    pub template_id: String,
    /// Human-readable template title.
    pub title: String,
    /// Raw setting status code reported by WeChat.
    pub setting_status: u32,
    /// True when notifications for this template are enabled.
    pub is_open: bool,
    /// True when this template is banned.
    pub is_ban: bool,
}

/// Read-only subscribe-message notification settings for one Official Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountNotices {
    /// WeChat username of the Official Account.
    pub account_id: String,
    /// Master subscribe-message open state reported by WeChat (`field 11 != 0`).
    pub is_open: bool,
    /// Localized wording returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wording: Option<String>,
    /// Official Account display name returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_name: Option<String>,
    /// Official Account icon URL returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_icon_url: Option<String>,
    /// Raw notify switch status code reported by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notify_switch_status: Option<u32>,
    /// Authorized subscribe-message templates for this account.
    pub items: Vec<OfficialAccountNoticeTemplate>,
}

fn validate_menu_key(key: &str) -> Result<String> {
    let trimmed = key.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= MAX_MENU_KEY_BYTES
            && !trimmed.chars().any(char::is_control),
        codes::INVALID_REQUEST
    );
    Ok(trimmed.to_owned())
}

fn menu_has_click_button(buttons: &[OfficialAccountMenuItem], button_id: u32, key: &str) -> bool {
    let matches_click =
        |kind: OfficialAccountMenuItemKind, id: Option<&str>, item_key: Option<&str>| {
            kind == OfficialAccountMenuItemKind::Click
                && id.and_then(|raw| raw.parse::<u32>().ok()) == Some(button_id)
                && item_key == Some(key)
        };
    buttons.iter().any(|button| {
        matches_click(button.kind, button.id.as_deref(), button.key.as_deref())
            || button
                .sub_items
                .iter()
                .any(|sub| matches_click(sub.kind, sub.id.as_deref(), sub.key.as_deref()))
    })
}

fn notices_from_reply(account_id: String, reply: SubscribeMsgReply) -> OfficialAccountNotices {
    OfficialAccountNotices {
        account_id,
        is_open: reply.is_open,
        wording: reply.wording,
        account_name: reply.account_name,
        account_icon_url: reply.account_icon_url,
        notify_switch_status: reply.notify_switch_status,
        items: reply
            .items
            .into_iter()
            .map(|item| OfficialAccountNoticeTemplate {
                template_id: item.template_id,
                title: item.title,
                setting_status: item.setting_status,
                is_open: item.is_open,
                is_ban: item.is_ban,
            })
            .collect(),
    }
}

impl Core {
    /// Return the parsed custom menu tree for one Official Account from the saved profile.
    pub fn official_account_menu(&self, account: &str, id: &str) -> Result<OfficialAccountMenu> {
        validate_official_account_id(id)?;
        let reader = self.profile_reader_owned(account)?;
        let row = reader
            .official_account(id)?
            .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
        let display_name = row
            .remark
            .clone()
            .or_else(|| row.nickname.clone())
            .or_else(|| row.alias.clone())
            .unwrap_or_else(|| row.username.clone());
        let buttons = parse_menu_items(row.external_info.as_deref());
        Ok(OfficialAccountMenu {
            account_id: row.username,
            display_name,
            has_menu: !buttons.is_empty(),
            buttons,
            sync_version: row.sync_version,
        })
    }

    /// Submit one custom menu click (`clickcommand`, CGI 359) to a followed Official Account
    /// through durable one-attempt idempotency custody.
    pub async fn click_official_account_menu(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        input: OfficialAccountMenuClickRequest,
        idempotency_key: &str,
    ) -> Result<Operation> {
        validate_official_account_id(id)?;
        let key = validate_menu_key(&input.key)?;
        let username = id.to_owned();
        self.mutate_contact(
            account,
            ContactMutation::ClickOfficialAccountMenu {
                username,
                button_id: input.button_id,
                key,
            },
            idempotency_key,
        )
        .await
    }

    /// Build the CGI 359 `clickcommand` RPC during contact-mutation admission.
    pub(crate) fn official_account_menu_click_rpc(
        &self,
        account: &str,
        username: &str,
        button_id: u32,
        key: &str,
        state: &AccountState,
    ) -> Result<ContactRpc> {
        validate_official_account_id(username)?;
        let key = validate_menu_key(key)?;
        let row = self
            .profile_reader_owned(account)?
            .official_account(username)?
            .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
        ensure!((row.flag & 1) != 0, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
        let buttons = parse_menu_items(row.external_info.as_deref());
        ensure!(
            menu_has_click_button(&buttons, button_id, &key),
            codes::INVALID_REQUEST
        );
        click_official_account_menu_request(state, username, button_id, &key)
    }

    /// Read live subscribe-message notification settings (`subscribemsg`, CGI 2920,
    /// read-only `actionType = 2`) for one saved Official Account.
    pub async fn official_account_notices(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<OfficialAccountNotices> {
        validate_official_account_id(id)?;
        let target = id.to_owned();
        self.session_request(account, "official_account_notices", |fence| {
            let target = target.clone();
            async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                blocking(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let exists = core
                        .profile_reader_owned(&account)?
                        .official_account(&target)?
                        .is_some();
                    ensure!(exists, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let reply = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?.official_account_notices(
                            &mut state,
                            &target,
                            SubscribeMsgReadAction::Settings,
                        )
                    });
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    let reply = reply.map_err(|error| {
                        if let Some(rejected) = ServiceRejected::find(&error) {
                            if rejected.is_session_rejected() {
                                error
                            } else {
                                error.context(codes::OFFICIAL_ACCOUNT_UPSTREAM_REJECTED)
                            }
                        } else if error.chain().any(|cause| {
                            cause.is::<wechat_protocol::official_accounts::BizReplyInvalid>()
                        }) {
                            error.context(codes::OFFICIAL_ACCOUNT_REPLY_INVALID)
                        } else {
                            error
                        }
                    })?;
                    Ok(notices_from_reply(target, reply))
                })
                .await
            }
        })
        .await
    }
}
