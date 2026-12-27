//! Account-bound contact discovery, canonical request views and one-attempt mutations.
use super::*;
use crate::CatalogQuery;
use anyhow::ensure;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::collections::BTreeSet;
use wechat_profile::{ContactRequestMessage, ContactRequestProjection, StagedContactRequest};
use wechat_protocol::{AcceptContactRequest, ContactRequestTarget, ContactRpc, SendContactRequest};

#[path = "contact_clawbot.rs"]
mod clawbot;
#[cfg(test)]
#[path = "contact_mutation_tests.rs"]
mod contact_mutation_tests;
#[path = "contact_mutation_finish.rs"]
mod finish;
#[path = "contact_label_edits.rs"]
mod label_edits;
#[path = "contact_marks.rs"]
mod marks;
#[path = "contact_mutation.rs"]
mod mutation;
#[path = "contact_notes.rs"]
mod notes;
#[path = "contact_rechecks.rs"]
mod rechecks;
#[path = "contact_wecom.rs"]
mod wecom;
#[path = "contact_wecom_edits.rs"]
mod wecom_edits;
#[path = "contact_wecom_fold.rs"]
mod wecom_fold;
pub use mutation::ContactMutation;
pub use mutation::ContactUpdate;
use mutation::{Attempt, Receipts};
pub use notes::ContactRemarkImage;
pub(crate) use wecom::is_wecom;
pub(super) use wecom_edits::contact_chat_setting;
pub(crate) use wecom_edits::ContactFlag;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Filters and retained-page continuation for canonical request conversations.
pub struct ContactRequestQuery {
    /// Incoming or outgoing direction; absent includes both.
    pub direction: Option<String>,
    /// Filter current acceptance candidates when specified.
    pub actionable: Option<bool>,
    /// Local label, identity or greeting search.
    pub search: Option<String>,
    /// Page size from 1 through 200.
    pub limit: Option<usize>,
    /// Opaque continuation from the same account and filters.
    pub cursor: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Recipient {
    target: ContactRequestTarget,
    query: String,
    session: String,
    epoch: Option<Vec<u8>>,
    expires: i64,
}
fn digest(v: &[u8]) -> String {
    format!("{:x}", Sha256::digest(v))
}
fn purpose(id: &str, kind: &str) -> String {
    format!("contact-mutation:{id}:{kind}")
}
fn request_id(username: &str) -> String {
    format!("fr_{}", URL_SAFE_NO_PAD.encode(username))
}
fn request_username(id: &str) -> Result<String> {
    ensure!(id.len() <= 4096, codes::INVALID_CONTACT_REQUEST_ID);
    let value = String::from_utf8(
        URL_SAFE_NO_PAD.decode(
            id.strip_prefix("fr_")
                .context(codes::INVALID_CONTACT_REQUEST_ID)?,
        )?,
    )?;
    wechat_protocol::ordinary_identity(&value)?;
    Ok(value)
}
fn flag(contact: &wechat_profile::Contact) -> bool {
    matches!(contact.raw_fields.get("flag"),Some(wechat_profile::SqlValue::Integer(v)) if v.parse::<u64>().is_ok_and(|v|v&1!=0))
        && matches!(
            contact.raw_fields.get("delete_flag"),
            None | Some(wechat_profile::SqlValue::Null)
        )
        || matches!((contact.raw_fields.get("flag"),contact.raw_fields.get("delete_flag")),(Some(wechat_profile::SqlValue::Integer(v)),Some(wechat_profile::SqlValue::Integer(d))) if v.parse::<u64>().is_ok_and(|v|v&1!=0)&&d=="0")
}

/// Add a friend's `starred` and `blocked` from its saved flag bits (`0x40`
/// and `0x08`); anyone else gets neither.
pub(crate) fn add_contact_marks(row: &mut Value, contact: &wechat_profile::Contact) {
    if contact_relation(contact) != "friend" {
        return;
    }
    if let Ok(flag) = wecom_edits::saved_flag(contact) {
        row["starred"] = json!(flag & wecom_edits::ContactFlag::Star.bit() != 0);
        row["blocked"] = json!(flag & wecom_edits::ContactFlag::Block.bit() != 0);
    }
}

/// Relationship evidence from the retained canonical row, not presence in the contact table.
pub(crate) fn contact_relation(contact: &wechat_profile::Contact) -> &'static str {
    if flag(contact) {
        "friend"
    } else if matches!(contact.raw_fields.get("flag"), Some(wechat_profile::SqlValue::Integer(v)) if v.parse::<u32>().is_ok())
    {
        "non_contact"
    } else {
        "unknown"
    }
}

#[path = "contact_privacy.rs"]
mod privacy;
use privacy::{
    canonical_privacy, ordinary_privacy_contact, privacy_hold_code, ContactPrivacySnapshot,
};

impl Core {
    /// Read relationship privacy and an account-bound version from the official contact row.
    #[cfg(test)]
    pub(crate) fn contact_privacy(&self, account: &str, username: &str) -> Result<Value> {
        Ok(serde_json::to_value(
            self.current_contact_privacy(account, username, None)?,
        )?)
    }

    pub(crate) fn add_contact_privacy(
        &self,
        account: &str,
        own: Option<&str>,
        reader: &wechat_profile::ProfileReader,
        contacts: &mut [Value],
        saved: &BTreeMap<String, wechat_profile::Contact>,
    ) -> Result<()> {
        if !contacts
            .iter()
            .any(|contact| contact["relation"] == "friend")
        {
            return Ok(());
        }
        let overflow = self.store.contact_privacy_guard_overflow(account, None)?;
        let pending = self.pending_contact_privacy_targets(account, reader)?;
        let remark_pending = self.remark_refresh_pending_set(account)?;
        for item in contacts
            .iter_mut()
            .filter(|item| item["relation"] == "friend")
        {
            let id = item["id"]
                .as_str()
                .context("resource identity missing")?
                .to_owned();
            let id = id.as_str();
            if remark_pending.contains(&Self::remark_refresh_key(id)) {
                item["remarkPending"] = json!(true);
            }
            // When privacy can't be served, say why, with the same codes an edit
            // would fail with, so callers can tell a retryable state apart.
            let Some(own) = own else {
                item["privacyUnavailable"] = json!("profile_identity_unavailable");
                continue;
            };
            let contact = saved.get(id).context("contact row missing")?;
            if ordinary_privacy_contact(contact, own).is_err() {
                item["privacyUnavailable"] = json!("ordinary_contact_required");
                // A WeCom contact has no privacy settings, but its remark can
                // be edited against this version of its flags.
                if wecom::is_wecom(id) {
                    if let Ok(snapshot) = canonical_privacy(account, id, contact) {
                        item["privacyVersion"] = json!(snapshot.version);
                    }
                }
                continue;
            }
            if !self.contact_privacy_resolved(account, id)? {
                item["privacyUnavailable"] = json!("contact_privacy_unresolved");
                continue;
            }
            if overflow || pending.contains(id) {
                item["privacyPending"] = json!(true);
                continue;
            }
            match canonical_privacy(account, id, contact) {
                Ok(snapshot) => {
                    item["privacy"] = serde_json::to_value(snapshot.privacy)?;
                    item["privacyVersion"] = json!(snapshot.version);
                }
                Err(_) => item["privacyUnavailable"] = json!("contact_flags_unresolved"),
            }
        }
        Ok(())
    }

    fn current_contact_privacy(
        &self,
        account: &str,
        username: &str,
        expected_version: Option<&str>,
    ) -> Result<ContactPrivacySnapshot> {
        ensure!(
            self.contact_privacy_resolved(account, username)?,
            codes::CONTACT_PRIVACY_UNRESOLVED
        );
        self.ensure_no_pending_contact_privacy(account, username)?;
        let contact = self.profile_reader_owned(account)?.contact(username)?;
        let snapshot = canonical_privacy(account, username, &contact)?;
        ensure!(
            expected_version.is_none_or(|expected| expected == snapshot.version),
            codes::STALE_CONTACT_PRIVACY
        );
        let own = self
            .profile_username(account)?
            .context(codes::PROFILE_IDENTITY_UNAVAILABLE)?;
        ordinary_privacy_contact(&contact, &own)?;
        Ok(snapshot)
    }

    fn ensure_no_pending_contact_privacy(&self, account: &str, username: &str) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        let canonical = reader
            .contact_for_request(username)?
            .map(|contact| contact.username)
            .unwrap_or_else(|| username.into());
        ensure!(
            !self
                .pending_contact_privacy_targets(account, &reader)?
                .contains(&canonical),
            codes::CONTACT_PRIVACY_PENDING
        );
        Ok(())
    }

    fn pending_contact_privacy_targets(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
    ) -> Result<BTreeSet<String>> {
        let mut targets = BTreeSet::new();
        for record in self.store.pending_contact_relationships(account)? {
            if record.operation.state != "succeeded" {
                continue;
            }
            let (attempt, _) = self.load_contact_attempt(&record)?;
            let target = match &attempt.action {
                ContactMutation::UpdatePrivacy { username, .. } => Some(username.as_str()),
                ContactMutation::AcceptRequest {
                    privacy: Some(_), ..
                } => attempt
                    .target
                    .as_ref()
                    .map(|target| target.username.as_str()),
                _ => None,
            };
            if let Some(target) = target {
                let target = reader
                    .contact_for_request(target)?
                    .map(|contact| contact.username)
                    .unwrap_or_else(|| target.into());
                targets.insert(target);
            }
        }
        Ok(targets)
    }

    fn ensure_contact_privacy_guard_capacity(
        &self,
        account: &str,
        action: &ContactMutation,
        own_operation: Option<&str>,
    ) -> Result<()> {
        if matches!(
            action,
            ContactMutation::UpdatePrivacy { .. }
                | ContactMutation::UpdateRemark { .. }
                | ContactMutation::SendRequest {
                    privacy: Some(_),
                    ..
                }
                | ContactMutation::AcceptRequest {
                    privacy: Some(_),
                    ..
                }
        ) || matches!(
            // An ordinary star or block copies the whole flag word too.
            action,
            ContactMutation::SetContactFlag { username, .. }
                if !is_wecom(username) && !wechat_protocol::clawbot::is_clawbot_chat(username)
        ) || matches!(action, ContactMutation::SetOfficialAccountStar { .. })
        {
            ensure!(
                !self
                    .store
                    .contact_privacy_guard_overflow(account, own_operation)?,
                codes::CONTACT_PRIVACY_PENDING
            );
        }
        Ok(())
    }

    pub(crate) fn ensure_no_active_contact_privacy(
        &self,
        account: &str,
        username: &str,
        own_operation: Option<&str>,
    ) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        let canonical = reader
            .contact_for_request(username)?
            .map(|contact| contact.username)
            .unwrap_or_else(|| username.into());
        let active = self
            .store
            .active_contact_mutations(account, own_operation)?;
        for record in active {
            if own_operation == Some(record.operation.id.as_str()) {
                continue;
            }
            let (attempt, _) = self.load_contact_attempt(&record)?;
            let target = match &attempt.action {
                // A remark write carries the whole contact record, flags included,
                // so it and a privacy change must not overlap on one contact.
                ContactMutation::UpdatePrivacy { username, .. }
                | ContactMutation::UpdateRemark { username, .. } => Some(username.as_str()),
                // An ordinary star or block also copies the whole flag word.
                ContactMutation::SetContactFlag { username, .. }
                    if !is_wecom(username)
                        && !wechat_protocol::clawbot::is_clawbot_chat(username) =>
                {
                    Some(username.as_str())
                }
                ContactMutation::SetOfficialAccountStar { username, .. } => Some(username.as_str()),
                ContactMutation::SendRequest {
                    privacy: Some(_), ..
                }
                | ContactMutation::AcceptRequest {
                    privacy: Some(_), ..
                } => attempt
                    .target
                    .as_ref()
                    .map(|target| target.username.as_str()),
                _ => None,
            };
            if let Some(target) = target {
                let target = reader
                    .contact_for_request(target)?
                    .map(|contact| contact.username)
                    .unwrap_or_else(|| target.into());
                ensure!(target != canonical, codes::CONTACT_PRIVACY_PENDING);
            }
        }
        Ok(())
    }

    fn request_view(
        &self,
        account: &str,
        row: &wechat_profile::ContactRequestRecord,
    ) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let contact = reader.contact_for_request(&row.username)?;
        let is_contact = contact.as_ref().is_some_and(flag);
        let aged = row.aged == Some(true)
            || wechat_store::unix_seconds().saturating_sub(row.timestamp) > 259200;
        let actionable = !is_contact
            && !row.username.is_empty()
            && row.waiting == Some(false)
            && row.aged == Some(false)
            && !aged
            && !row.ticket.is_empty();
        let direction = if row.waiting == Some(true) || row.sender {
            "outgoing"
        } else {
            "incoming"
        };
        let display = contact
            .as_ref()
            .map(|c| c.label.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| (!row.remark.is_empty()).then(|| row.remark.clone()))
            .unwrap_or_else(|| row.username.clone());
        Ok(
            json!({"id":request_id(&row.username),"peerId":contact.as_ref().map(|c|c.username.as_str()).unwrap_or(&row.username),"displayName":display,"direction":direction,"message":row.content,"updatedAt":row.timestamp,"version":row.version,"isContact":is_contact,"actionable":actionable,"attention":row.attention==Some(true)&&actionable,"state":if is_contact {"contact"}else if direction=="outgoing" {"request_sent"}else {"request_received"},"history":row.history.iter().map(|m|json!({"serverId":m.server_id,"message":m.content,"createdAt":m.timestamp,"direction":if m.sender {"outgoing"}else{"incoming"}})).collect::<Vec<_>>()}),
        )
    }
    /// Read canonical per-peer request conversations with account-bound cursor validation.
    pub(crate) fn contact_requests(&self, account: &str, q: &ContactRequestQuery) -> Result<Value> {
        ensure!(
            q.direction
                .as_ref()
                .is_none_or(|d| matches!(d.as_str(), "incoming" | "outgoing"))
                && q.search.as_ref().is_none_or(|s| s.len() <= 512),
            codes::INVALID_REQUEST
        );
        let limit = q.limit.unwrap_or(50);
        ensure!((1..=200).contains(&limit), codes::INVALID_REQUEST);
        let rows = self.profile_reader_owned(account)?.contact_requests()?;
        let mut items = vec![];
        let mut pending = 0;
        for row in rows {
            let v = self.request_view(account, &row)?;
            if v["attention"] == true {
                pending += 1;
            }
            if q.direction
                .as_ref()
                .is_some_and(|d| v["direction"] != d.as_str())
                || q.actionable.is_some_and(|value| v["actionable"] != value)
            {
                continue;
            }
            if q.search.as_ref().is_some_and(|s| {
                let s = s.to_lowercase();
                !v["displayName"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&s)
                    && !row.username.to_lowercase().contains(&s)
                    && !row
                        .history
                        .iter()
                        .any(|h| h.content.to_lowercase().contains(&s))
            }) {
                continue;
            }
            items.push(v);
        }
        let query = digest(&serde_json::to_vec(&(
            "contact_requests",
            account,
            &q.direction,
            q.actionable,
            &q.search,
        ))?);
        let reader = self.profile_reader_owned(account)?;
        let metadata = json!({"sourceGeneration":reader.generation(),"coverage":reader.coverage(),"pendingIncomingCount":pending,"order":items.iter().map(|r|r["id"].clone()).collect::<Vec<_>>()});
        self.paginate_values(
            account,
            &query,
            &CatalogQuery {
                limit: Some(limit),
                cursor: q.cursor.clone(),
                ..Default::default()
            },
            items,
            metadata,
            &crate::catalog_search::SearchKeys::new(),
        )
    }

    /// Read one exact canonical conversation and its current mutation version.
    pub(crate) fn contact_request(&self, account: &str, id: &str) -> Result<Value> {
        let row = self
            .profile_reader_owned(account)?
            .contact_request(&request_username(id)?)?;
        self.request_view(account, &row)
    }
    /// Search remote discovery once; return an account/session-bound opaque recipient handle.
    /// A WeCom (`@openim`) query is looked up in `group`, or with its saved ticket.
    pub(crate) async fn search_contacts(
        self: &Arc<Self>,
        account: &str,
        query: &str,
        group: Option<&str>,
    ) -> Result<Value> {
        if is_wecom(query) {
            return self.search_wecom_contact(account, query, group).await;
        }
        ensure!(group.is_none(), codes::WECOM_CONTACT_REQUIRED);
        let query = query.to_owned();
        self.session_request(account,"contact_search",|fence|async move{
            let guard=self.lock_account(account).await?;let core=self.clone();let account=account.to_owned();blocking(move||{
                let mut permit=crate::account_network::AccountNetworkPermit {guard:Some(guard),runtime:tokio::runtime::Handle::current()};let mut state=core.session_state(&account,&fence)?;let expected=core.store.runtime(&account,"account-state")?.context(codes::AUTH_REQUIRED)?;let desired=core.store.runtime(&account,"desired")?;
                let rpc=wechat_protocol::contact_search_request(&state,&query)?;let raw=permit.transfer(&core,&account,||core.native_request(&account,&mut state,async |r| r.contact_rpc_raw(&rpc).await))?;
                core.store.put_runtime(&account,"contact-search-receipt",&core.vault.seal(&account,"contact-search-receipt",&raw)?)?;
                core.save_network_state(&account,&state,&expected,&fence,desired.as_deref())?;
                let found=wechat_protocol::decode_contact_search(&raw,&query).map_err(|error| {
                    if wechat_protocol::ServiceRejected::find(&error).is_some_and(|e| !e.is_session_rejected()) { anyhow::anyhow!(codes::CONTACT_DISCOVERY_REJECTED) } else { error }
                })?;let expires=wechat_store::unix_seconds()+600;
                let recipient=Recipient {target:found.target,query:query.clone(),session:digest(&state.session_key),epoch:core.store.runtime(&account,"logout-epoch")?,expires};
                let reader=core.profile_reader_owned(&account)?;
                let existing=match reader.contact_request(&recipient.target.username){Ok(row)=>Some(core.request_view(&account,&row)?),Err(wechat_profile::ProfileError::NotCached)=>None,Err(e)=>return Err(e.into())};
                let contact_id=reader.contact_for_request(&recipient.target.username)?.filter(flag).map(|c|c.username);
                let reference=if recipient.target.ticket.is_empty() { None } else { Some(URL_SAFE_NO_PAD.encode(core.vault.seal(&account,"contact-recipient",&serde_json::to_vec(&recipient)?)?)) };
                Ok(json!({"displayName":query,"recipientRef":reference,"expiresAt":expires,"source":"wechat","request":existing,"contactId":contact_id}))
            }).await
        }).await
    }
    /// Seal a received personal or WeCom card's server-issued target & ticket into the same
    /// session-bound `recipientRef` handle accepted by `POST /contact-requests`.
    pub(crate) fn seal_contact_card_recipient(
        &self,
        account: &str,
        username: &str,
        ticket: &str,
        display_name: &str,
    ) -> Result<Option<String>> {
        if username.is_empty() || ticket.is_empty() {
            return Ok(None);
        }
        let Ok(state) = self.account_state(account) else {
            return Ok(None);
        };
        if state.session_key.is_empty() {
            return Ok(None);
        }
        let expires = wechat_store::unix_seconds() + 600;
        let recipient = Recipient {
            target: ContactRequestTarget {
                username: username.to_owned(),
                ticket: ticket.to_owned(),
                scene: crate::contact_cards::CONTACT_CARD_FRIEND_REQUEST_SCENE,
            },
            query: if display_name.is_empty() {
                username.to_owned()
            } else {
                display_name.to_owned()
            },
            session: digest(&state.session_key),
            epoch: self.store.runtime(account, "logout-epoch")?,
            expires,
        };
        let sealed = self.vault.seal(
            account,
            "contact-recipient",
            &serde_json::to_vec(&recipient)?,
        )?;
        Ok(Some(URL_SAFE_NO_PAD.encode(sealed)))
    }
    #[cfg(test)]
    pub(crate) fn test_recipient_scene(&self, account: &str, reference: &str) -> Result<u32> {
        let state = self.account_state(account)?;
        Ok(self.recipient(account, reference, &state)?.target.scene)
    }
    fn recipient(&self, account: &str, reference: &str, state: &AccountState) -> Result<Recipient> {
        ensure!(
            reference.len() <= 131072,
            codes::INVALID_RECIPIENT_REFERENCE
        );
        let decode = || -> Result<Recipient> {
            Ok(serde_json::from_slice(&self.vault.open_record(
                account,
                "contact-recipient",
                &URL_SAFE_NO_PAD.decode(reference)?,
            )?)?)
        };
        let v = decode().map_err(|_| anyhow::anyhow!(codes::INVALID_RECIPIENT_REFERENCE))?;
        ensure!(
            v.expires >= wechat_store::unix_seconds()
                && v.session == digest(&state.session_key)
                && v.epoch == self.store.runtime(account, "logout-epoch")?,
            codes::STALE_RECIPIENT_REFERENCE
        );
        Ok(v)
    }
    /// Make sure the profile has a readable `general.db`.
    pub(crate) fn ensure_request_database(&self, account: &str, intent: &str) -> Result<()> {
        let (location, mut keys) = self.profile_location_keys(account)?;
        let rel = "general/general.db";
        if location.root().join("db_storage").join(rel).exists() && keys.databases.contains_key(rel)
        {
            return Ok(());
        }
        let options = self.write_options(account, intent)?;
        let state = self.account_state(account)?;
        if !location.root().join("db_storage").join(rel).exists() {
            let key = wechat_profile::apply_initialize_contact_requests(
                &location,
                &keys,
                &state.database_password,
                &options,
            )?;
            keys.databases.insert(rel.into(), key);
        } else {
            let mut derived = wechat_profile::keys_from_password(
                location,
                &state.database_password,
                wechat_profile::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )?;
            derived.image_dat = keys.image_dat;
            keys = derived;
        }
        let path = self
            .store
            .root
            .join("accounts")
            .join(account)
            .join("agent")
            .join(format!(
                "profile-keys-derived-{}.json",
                uuid::Uuid::new_v4()
            ));
        keys.write_new(&path)?;
        self.store.set_keys_file(account, &path)?;
        Ok(())
    }

    pub(super) fn apply_received_contact_removal(
        &self,
        account: &str,
        username: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<bool> {
        let own = self.account_state(account)?.own_username.clone();
        if username.ends_with("@chatroom") {
            return Ok(false);
        }
        if username == own || matches!(username, "filehelper" | "weixin") {
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(true);
        }
        let old = match self.profile_reader_owned(account)?.contact(username) {
            Ok(row) => Some(row),
            Err(wechat_profile::ProfileError::NotCached) => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(row) = old {
            let flag = match row.raw_fields.get("flag") {
                Some(wechat_profile::SqlValue::Integer(n)) => n.parse::<u32>()?,
                Some(wechat_profile::SqlValue::Null) => 0,
                _ => bail!(codes::CONTACT_FLAGS_UNRESOLVED),
            };
            let mut fields = wechat_profile::RawFields::new();
            fields.insert(
                "flag".into(),
                wechat_profile::SqlValue::Integer((flag & !1).to_string()),
            );
            fields.insert(
                "local_type".into(),
                wechat_profile::SqlValue::Integer(
                    super::contact_classification::deleted_contact_local_type(username).to_string(),
                ),
            );
            let (location, keys) = self.profile_location_keys(account)?;
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &wechat_profile::ContactProjection {
                    username: username.into(),
                    fields,
                },
                &self.write_options(account, receipt)?,
            )?;
        }
        self.settle_contact_relationship(account, username, false, receipt)?;
        self.store.append_event_once(
            account,
            &format!("contact-delete:{receipt}"),
            &crate::ContactUpdatedEvent {
                origin: Some(origin.to_owned()),
                relationship: Some("removed".into()),
                ..crate::ContactUpdatedEvent::of(username)
            },
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(true)
    }
    pub(super) fn apply_received_friend(
        &self,
        account: &str,
        message: &wechat_protocol::wire::AddMessage,
        receipt: &str,
    ) -> Result<bool> {
        let own = self.account_state(account)?.own_username.clone();
        let Some(friend) = wechat_protocol::decode_friend_message(message, &own)? else {
            return Ok(false);
        };
        // Linux looks up an incoming WeCom requester it doesn't have yet
        // (CGI 881 with the request's ticket) to save their non-friend row.
        let wecom_lookup = (!friend.sender && friend.target.username.ends_with("@openim"))
            .then(|| (friend.target.username.clone(), friend.target.ticket.clone()));
        self.ensure_request_database(account, receipt)?;
        let purpose = format!("friend-message-stage:{receipt}");
        let stage: StagedContactRequest = if let Some(raw) =
            self.store.runtime(account, &purpose)?
        {
            serde_json::from_slice(&self.vault.open_record(account, &purpose, &raw)?)?
        } else {
            let old = match self
                .profile_reader_owned(account)?
                .contact_request(&friend.row_username)
            {
                Ok(r) => Some(r),
                Err(wechat_profile::ProfileError::NotCached) => None,
                Err(e) => return Err(e.into()),
            };
            let waiting = match friend.operation {
                1 | 2 | 5 => friend.sender,
                3 | 4 | 6 => !friend.sender,
                _ => true,
            };
            let input = ContactRequestProjection {
                username: old
                    .as_ref()
                    .map(|r| r.username.clone())
                    .unwrap_or(friend.row_username),
                encrypted_username: friend.encrypted_username,
                message_type: friend.message_type.into(),
                message: ContactRequestMessage {
                    server_id: friend.server_id,
                    content: friend.content,
                    timestamp: friend.timestamp.into(),
                    sender: friend.sender,
                },
                ticket: friend.target.ticket,
                scene: friend.target.scene,
                attention: true,
                waiting,
                aged: wechat_store::unix_seconds().saturating_sub(friend.timestamp.into()) > 259200,
            };
            let stage = wechat_profile::stage_contact_request_projection(old.as_ref(), &input)?;
            self.store.put_runtime(
                account,
                &purpose,
                &self
                    .vault
                    .seal(account, &purpose, &serde_json::to_vec(&stage)?)?,
            )?;
            stage
        };
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_contact_request_projection(
            &location,
            &keys,
            &stage,
            &self.write_options(account, receipt)?,
        )?;
        self.store.append_event_once(
            account,
            &format!("friend-message-event:{receipt}"),
            &crate::FriendRequestUpdatedEvent {
                action: None,
                contact_id: None,
                operation_id: None,
                request_id: Some(request_id(&stage.row.username)),
                source: Some("remote_sync".into()),
            },
        )?;
        if let Some((username, ticket)) = wecom_lookup {
            if self
                .profile_reader_owned(account)?
                .contact(&username)
                .is_err()
            {
                let ticket = (!ticket.is_empty()).then_some(ticket.as_str());
                self.queue_openim_lookup(account, &username, ticket)?;
            }
        }
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "contact_privacy_tests.rs"]
mod tests;
