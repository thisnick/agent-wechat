//! Durable remote metadata refresh with sparse official-file projection.
use super::contact_record::RecordPath;
use super::*;
use anyhow::ensure;
use wechat_error::codes;
use wechat_profile::{ContactProjection, RawFields, SqlValue};
use wechat_protocol::{
    ContactLookup, ContactRecord, GroupMetadataPage, InitContactPage, MetadataReply, RoomRoster,
};
#[derive(Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MetadataAction {
    Contact {
        contact_id: String,
    },
    Group {
        group_id: String,
    },
    Members {
        group_id: String,
        version: u32,
    },
    ContactSync {
        max_pages: u32,
    },
    GroupSync {
        max_pages: u32,
    },
    Avatar {
        contact_id: String,
        /// Known group containing an OpenIM member, when lookup needs context.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        room_id: Option<String>,
    },
    /// Fetch the account's contact labels and rewrite the profile's list.
    ContactLabels {},
}
#[derive(Serialize, Deserialize)]
enum ReceiptBody {
    Contacts {
        requested: Vec<String>,
        reply: MetadataReply<ContactLookup>,
    },
    Roster {
        reply: MetadataReply<RoomRoster>,
        complete: bool,
        #[serde(default)]
        profile_revision: Option<Vec<u8>>,
    },
    ContactCatalog(MetadataReply<InitContactPage>),
    GroupCatalog(GroupMetadataPage),
    GroupDetail {
        group_id: String,
        raw: Vec<u8>,
        #[serde(default)]
        profile_revision: Option<Vec<u8>>,
    },
    Avatar {
        username: String,
        source_url: String,
        bytes: Vec<u8>,
    },
}
#[derive(Serialize, Deserialize)]
struct MetadataReceipt {
    body: ReceiptBody,
    #[serde(default)]
    received_at: Option<u32>,
}
#[derive(Serialize, Deserialize)]
struct ContactWireReceipt {
    requested: Vec<String>,
    raw: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
struct PinInvalidation {
    previous_revision: Option<Vec<u8>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogRejection {
    username: String,
    service_code: i32,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogHydration {
    schema: u32,
    settled: Vec<String>,
    rejections: Vec<CatalogRejection>,
}
/// What an exact lookup of known contacts answered.
pub(super) struct ContactHydration {
    applied: usize,
    failed: usize,
    unresolved: usize,
    /// Contacts the service answered for: saved, refused, or a record that
    /// couldn't be read.
    pub(super) settled: Vec<String>,
    rejections: Vec<CatalogRejection>,
    /// Of `settled`, the contacts whose record couldn't be read, so nothing
    /// was saved for them.
    pub(super) unreadable: Vec<String>,
}
/// What applying a staged reply saved.
#[derive(Debug)]
struct AppliedReceipt {
    /// Records, or roster members, saved.
    count: usize,
    /// Contacts whose record couldn't be read, so nothing was saved for them.
    unreadable: Vec<String>,
}
fn contact_hydration(
    requested: &[String],
    reply: &ContactLookup,
    applied: usize,
) -> ContactHydration {
    let mut out = ContactHydration {
        applied,
        failed: 0,
        unresolved: 0,
        settled: vec![],
        rejections: vec![],
        unreadable: vec![],
    };
    for (index, username) in requested.iter().enumerate() {
        let present = reply
            .contacts
            .iter()
            .any(|record| &record.username == username);
        match reply.results.get(index).copied() {
            Some(0) | None if present => out.settled.push(username.clone()),
            Some(1) => {
                out.failed += 1;
                out.settled.push(username.clone());
                out.rejections.push(CatalogRejection {
                    username: username.clone(),
                    service_code: 1,
                });
            }
            _ => {
                out.failed += 1;
                out.unresolved += 1;
            }
        }
    }
    out
}
fn catalog_hydration(bytes: Option<&[u8]>, catalog: &[String]) -> Result<CatalogHydration> {
    let mut out = match bytes {
        Some(bytes) => match serde_json::from_slice::<Vec<String>>(bytes) {
            Ok(settled) => CatalogHydration {
                schema: 1,
                settled,
                rejections: vec![],
            },
            Err(_) => serde_json::from_slice(bytes)?,
        },
        None => CatalogHydration {
            schema: 1,
            ..Default::default()
        },
    };
    ensure!(
        out.schema == 1 && out.settled.len() <= catalog.len(),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    let mut settled = std::collections::HashSet::new();
    ensure!(
        out.settled
            .iter()
            .all(|name| catalog.contains(name) && settled.insert(name.clone())),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    let mut rejected = std::collections::HashSet::new();
    ensure!(
        out.rejections.iter().all(|r| r.service_code == 1
            && settled.contains(&r.username)
            && rejected.insert(r.username.clone())),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    // Keep stable serialization and the existing catalog order on replay.
    out.settled
        .sort_by_key(|name| catalog.iter().position(|candidate| candidate == name));
    Ok(out)
}
fn valid_name(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        bail!(codes::INVALID_METADATA_IDENTITY)
    };
    Ok(())
}
fn contact_catalog_result(
    count: usize,
    pages: u32,
    catalog_complete: bool,
    unavailable: usize,
) -> Value {
    json!({"recordCount":count,"failedItems":unavailable,"pages":pages,"complete":catalog_complete&&unavailable==0,"catalogComplete":catalog_complete,"unavailableCount":unavailable,"reason":if !catalog_complete{json!("page_bound")}else if unavailable>0{json!("contact_lookup_unavailable")}else{Value::Null},"resumeAvailable":!catalog_complete||unavailable>0,"coverage":"contact_inventory","profileProjection":if unavailable==0{"complete"}else{"partial"}})
}
fn bounded_catalog_result(count: usize, pages: u32, coverage: &str) -> Value {
    json!({"recordCount":count,"pages":pages,"complete":false,"reason":"time_bound","coverage":coverage,"resumeAvailable":true,"profileProjection":"pending"})
}
impl Core {
    /// These keys describe unapplied receipts, never a second saved pin state.
    pub(super) fn invalidate_contact_pinning(
        &self,
        account: &str,
        record: &ContactRecord,
        receipt: &str,
    ) -> Result<()> {
        valid_name(&record.username)?;
        let phase = format!("contact-pinning:{receipt}:{}", record.username);
        let current = self.group_revision(account, &record.username)?;
        let invalidation = if let Some(bytes) = self.store.runtime(account, &phase)? {
            serde_json::from_slice::<PinInvalidation>(&bytes)?
        } else {
            let invalidation = PinInvalidation {
                previous_revision: current.clone(),
            };
            // Journal the prior revision before either invalidation write. An
            // interrupted old receipt cannot reset a later revision or marker.
            self.store
                .put_runtime(account, &phase, &serde_json::to_vec(&invalidation)?)?;
            invalidation
        };
        if current != invalidation.previous_revision
            && current.as_deref() != Some(receipt.as_bytes())
        {
            return Ok(());
        }
        self.mark_group_revision(account, &record.username, receipt)?;
        self.store.put_runtime(
            account,
            &format!("contact-pinning-unresolved:{}", record.username),
            receipt.as_bytes(),
        )
    }
    pub(super) fn contact_pin_superseded(
        &self,
        account: &str,
        record: &ContactRecord,
        receipt: &str,
    ) -> Result<bool> {
        Ok(self.group_revision(account, &record.username)?.as_deref() != Some(receipt.as_bytes()))
    }
    pub(super) fn contact_pin_time(
        &self,
        account: &str,
        receipt: &str,
        received_at: Option<u32>,
    ) -> Result<u32> {
        let key = format!("contact-pinning-time:{receipt}");
        if let Some(bytes) = self.store.runtime(account, &key)? {
            return Ok(serde_json::from_slice(&bytes)?);
        }
        // Older journals lack a received time. Freeze this fallback before the
        // first saved-file write so interrupted replay cannot advance ordering.
        let value = match received_at {
            Some(value) => value,
            None => wechat_protocol::wire::unix_time()?,
        };
        self.store
            .put_runtime(account, &key, &serde_json::to_vec(&value)?)?;
        Ok(value)
    }
    /// Every record replaces the flag column, which holds the pin bit, or
    /// keeps the saved one: either way the saved row is current once written.
    /// Returns whether the mark was cleared.
    pub(super) fn settle_contact_pinning(
        &self,
        account: &str,
        username: &str,
        receipt: &str,
    ) -> Result<bool> {
        let key = format!("contact-pinning-unresolved:{username}");
        if self.store.runtime(account, &key)?.as_deref() != Some(receipt.as_bytes()) {
            return Ok(false);
        }
        self.store.clear_runtime(account, &key)?;
        Ok(true)
    }
    /// This is an unresolved-work marker, never a second stored preference.
    /// Receipt phases keep an old retained update from invalidating a newer read.
    /// Every record replaces the flag column (a direct chat's mute bit) and
    /// `chat_room_notify` (a group's), so every record marks it.
    pub(super) fn invalidate_contact_notifications(
        &self,
        account: &str,
        record: &ContactRecord,
        receipt: &str,
    ) -> Result<()> {
        valid_name(&record.username)?;
        let phase = format!("contact-notifications:{receipt}:{}", record.username);
        if self.store.runtime(account, &phase)?.is_some() {
            return Ok(());
        }
        self.mark_group_revision(account, &record.username, receipt)?;
        self.store.put_runtime(
            account,
            &format!("contact-notifications-unresolved:{}", record.username),
            receipt.as_bytes(),
        )?;
        self.store.put_runtime(account, &phase, b"1")?;
        Ok(())
    }
    /// Returns whether the mark was cleared.
    pub(super) fn settle_contact_notifications(
        &self,
        account: &str,
        username: &str,
        receipt: &str,
    ) -> Result<bool> {
        let key = format!("contact-notifications-unresolved:{username}");
        // Do not clear uncertainty introduced by a later contact receipt.
        if self.store.runtime(account, &key)?.as_deref() != Some(receipt.as_bytes()) {
            return Ok(false);
        }
        self.store.clear_runtime(account, &key)?;
        Ok(true)
    }
    pub(crate) fn start_metadata(
        self: &Arc<Self>,
        account: &str,
        action: MetadataAction,
    ) -> Result<Operation> {
        match &action {
            MetadataAction::Contact { contact_id } => valid_name(contact_id)?,
            MetadataAction::Avatar {
                contact_id,
                room_id,
            } => {
                valid_name(contact_id)?;
                if let Some(room) = room_id {
                    valid_name(room)?;
                    ensure!(
                        room.ends_with("@chatroom") || room.ends_with("@im.chatroom"),
                        codes::INVALID_AVATAR_ROOM_CONTEXT
                    );
                }
            }
            MetadataAction::Group { group_id } | MetadataAction::Members { group_id, .. } => {
                valid_name(group_id)?;
                if !group_id.ends_with("@chatroom") {
                    bail!(codes::INVALID_GROUP_IDENTITY)
                }
            }
            MetadataAction::ContactSync { max_pages } | MetadataAction::GroupSync { max_pages } => {
                if !(1..=50).contains(max_pages) {
                    bail!(codes::METADATA_PAGE_LIMIT)
                }
            }
            MetadataAction::ContactLabels {} => {}
        }
        self.account_state(account)?;
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let op = self.start_operation(account, "metadata", move |core, account| async move {
            let operation = rx.await.context(codes::METADATA_OPERATION_INTERRUPTED)?;
            let _guard = core.lock_account(&account).await?;
            blocking(move || core.run_metadata(&account, &operation, action)).await
        })?;
        let _ = tx.send(op.id.clone());
        Ok(op)
    }
    fn metadata_check(&self, account: &str, operation: &str, deadline: Instant) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) || Instant::now() >= deadline {
            bail!(codes::METADATA_TIME_BOUND)
        }
        if self
            .cancels
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
            .get(operation)
            .is_some_and(|f| f.load(Ordering::Acquire))
        {
            bail!(codes::METADATA_CANCELLED)
        };
        self.account_state(account)?;
        Ok(())
    }
    fn stage_metadata_body(&self, account: &str, body: ReceiptBody) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let bytes = serde_json::to_vec(&MetadataReceipt {
            body,
            received_at: Some(wechat_protocol::wire::unix_time()?),
        })?;
        self.store.stage_metadata(
            account,
            &id,
            &self
                .vault
                .seal(account, &format!("metadata:{id}"), &bytes)?,
        )?;
        Ok(id)
    }
    fn metadata_receipt(&self, account: &str, id: &str) -> Result<MetadataReceipt> {
        let rows = self.store.pending_metadata(account)?;
        let (_, sealed) = rows
            .into_iter()
            .find(|(key, _)| key == id)
            .context(codes::METADATA_RECEIPT_MISSING)?;
        Ok(serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("metadata:{id}"),
            &sealed,
        )?)?)
    }
    #[expect(clippy::too_many_lines)]
    fn apply_metadata_receipt(
        &self,
        account: &str,
        id: &str,
        finish_catalog: bool,
    ) -> Result<AppliedReceipt> {
        let receipt = self.metadata_receipt(account, id)?;
        if !finish_catalog && matches!(receipt.body, ReceiptBody::ContactCatalog(_)) {
            return Ok(AppliedReceipt {
                count: 0,
                unreadable: vec![],
            });
        }
        let options = self.write_options(account, id)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let mut cursor: Option<(&str, Vec<u8>)> = None;
        let mut count = 0;
        let mut rejected_slots = 0;
        let mut unreadable = Vec::new();
        let mut apply = |record: &ContactRecord, path: RecordPath| -> Result<()> {
            // Read the record before marking anything uncertain. One the
            // official parser couldn't read either is reported and left
            // out, the contact's state untouched; the rest of the reply is
            // still saved.
            let target = (&location, &keys, &options);
            let projection = match self.contact_record_projection(account, target, record, path) {
                Ok(projection) => projection,
                Err(error) if codes::INVALID_CONTACT_RECORD.is_in(&error) => {
                    self.store.append_event_once(
                        account,
                        &format!("contact-record-unreadable:{id}:{}", record.username),
                        "account.control_observed",
                        &json!({"classification":"contact_record_unreadable","contactId":record.username}),
                    )?;
                    unreadable.push(record.username.clone());
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            self.invalidate_contact_pinning(account, record, id)?;
            if self.contact_pin_superseded(account, record, id)? {
                self.store.discard_metadata(account, id)?;
                bail!(codes::CONTACT_PIN_PROJECTION_SUPERSEDED);
            }
            self.invalidate_contact_privacy(account, record, id)?;
            self.invalidate_contact_notifications(account, record, id)?;
            let pin =
                super::contact_record::written_flag(&projection).map(|flag| flag & 0x800 != 0);
            // Inspect the previous flag and update ordering before the row's
            // replacement can erase evidence that pin state transitioned.
            let pin_projection = if let Some(pinned) = pin {
                wechat_profile::apply_contact_pin_patch(
                    &location,
                    &keys,
                    &record.username,
                    pinned,
                    false,
                    self.contact_pin_time(account, id, receipt.received_at)?,
                    &options,
                )?
            } else {
                None
            };
            self.save_contact_record(account, target, record, &projection)?;
            self.settle_contact_privacy_projection(account, &record.username, id)?;
            self.settle_contact_notifications(account, &record.username, id)?;
            self.settle_contact_pinning(account, &record.username, id)?;
            if pin_projection.is_some_and(|projection| projection.changed) {
                self.store.append_event_once(
                    account,
                    &format!("contact-pin:{id}:{}", record.username),
                    "thread.updated",
                    &json!({"threadId":record.username,"pinned":pin,"source":"metadata_refresh"}),
                )?;
            }
            if record.username.ends_with("@chatroom") {
                self.mark_group_revision(account, &record.username, id)?;
                // Explicit native group metadata supplies catalog identity.
                // Unknown membership/owner/opaque ext fields stay SQL NULL on
                // new rows and unchanged on existing rows; no thread is made.
                wechat_profile::apply_group_patch(
                    &location,
                    &keys,
                    &wechat_profile::GroupProjection {
                        username: record.username.clone(),
                        fields: RawFields::new(),
                        detail_fields: None,
                        members: vec![],
                        complete_roster: false,
                    },
                    &options,
                )?;
            }
            count += 1;
            Ok(())
        };
        let kind = match receipt.body {
            ReceiptBody::Contacts { requested, reply } => {
                for record in &reply.value.contacts {
                    let Some(index) = requested.iter().position(|name| name == &record.username)
                    else {
                        self.store.discard_metadata(account, id)?;
                        bail!(codes::UNREQUESTED_METADATA_IDENTITY);
                    };
                    if reply.value.results.is_empty() || reply.value.results.get(index) == Some(&0)
                    {
                        apply(record, RecordPath::Contacts)?;
                    }
                }
                "contacts"
            }
            ReceiptBody::GroupCatalog(page) => {
                for record in &page.contacts {
                    apply(record, RecordPath::GroupMetadata)?;
                }
                if let Some(next) = page.next_cursor {
                    cursor = Some((
                        "metadata-groups-cursor",
                        self.vault.seal(account, "metadata-groups-cursor", &next)?,
                    ));
                }
                "group_catalog"
            }
            ReceiptBody::ContactCatalog(reply) => {
                let hydration_key = format!("metadata-hydrated:{id}");
                if let Some(sealed) = self.store.runtime(account, &hydration_key)? {
                    let plain = self.vault.open_record(account, &hydration_key, &sealed)?;
                    let progress = catalog_hydration(Some(&plain), &reply.value.usernames)?;
                    rejected_slots = progress.rejections.len();
                    if rejected_slots > 0 {
                        let key = format!("metadata-unavailable:{id}");
                        self.store.put_runtime(
                            account,
                            &key,
                            &self.vault.seal(
                                account,
                                &key,
                                &serde_json::to_vec(&progress.rejections)?,
                            )?,
                        )?;
                    }
                }
                cursor = Some((
                    "metadata-contacts-cursor",
                    self.vault.seal(
                        account,
                        "metadata-contacts-cursor",
                        &serde_json::to_vec(&(
                            reply.value.contact_sequence,
                            reply.value.room_sequence,
                        ))?,
                    )?,
                ));
                "contact_catalog"
            }
            ReceiptBody::Roster {
                reply,
                complete,
                profile_revision,
            } => {
                let current = self.group_revision(account, &reply.value.room_id)?;
                if current != profile_revision && current.as_deref() != Some(id.as_bytes()) {
                    self.store.discard_metadata(account, id)?;
                    bail!(codes::GROUP_PROJECTION_SUPERSEDED);
                }
                self.project_metadata_roster(&location, &keys, &reply, &options, complete)?;
                self.mark_group_revision(account, &reply.value.room_id, id)?;
                self.store.append_event_once(account,&format!("group-members:{id}"),"group.updated",&json!({"groupId":reply.value.room_id,"source":"metadata_refresh","membersRefreshed":true,"profileProjection":"partial"}))?;
                count = reply.value.members.len();
                "members"
            }
            ReceiptBody::GroupDetail {
                group_id,
                raw,
                profile_revision,
            } => {
                let current = self.group_revision(account, &group_id)?;
                if current != profile_revision && current.as_deref() != Some(id.as_bytes()) {
                    self.store.discard_metadata(account, id)?;
                    bail!(codes::GROUP_PROJECTION_SUPERSEDED);
                }
                self.project_group_detail(account, &group_id, &raw, 0, id)?;
                self.mark_group_revision(account, &group_id, id)?;
                self.store.append_event_once(account,&format!("group-detail:{id}"),"group.updated",&json!({"groupId":group_id,"source":"metadata_refresh","profileProjection":"partial"}))?;
                count = 1;
                "group_detail"
            }
            ReceiptBody::Avatar {
                username,
                source_url,
                bytes,
            } => {
                wechat_protocol::media::inspect_image(&bytes)?;
                wechat_profile::apply_avatar_projection(
                    &location,
                    &keys,
                    &wechat_profile::AvatarProjection {
                        username: &username,
                        source_url_md5: &wechat_protocol::crypto::md5(source_url.as_bytes())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>(),
                        bytes: &bytes,
                        update_time: wechat_protocol::wire::unix_time()? as i64,
                    },
                    &options,
                )?;
                count = 1;
                "avatar"
            }
        };
        self.store.finish_metadata(
            account,
            id,
            cursor.as_ref().map(|(k, v)| (*k, v.as_slice())),
            &json!({"receiptId":id,"kind":kind,"recordCount":count,"failedItems":rejected_slots,"profileProjection":if rejected_slots==0{"complete"}else{"partial"}}),
        )?;
        Ok(AppliedReceipt { count, unreadable })
    }
    pub fn recover_metadata(&self, account: &str) -> Result<usize> {
        let recovered_stickers = self.recover_saved_sticker_projections(account)?
            + self.recover_sticker_pack_projections(account)?;
        let pending = self.store.pending_metadata(account)?;
        if pending.is_empty() {
            return Ok(recovered_stickers);
        }
        if self.account_state(account).is_err()
            || self.write_options(account, "metadata-recovery").is_err()
        {
            return Ok(0);
        };
        let mut n = recovered_stickers;
        for (id, _) in pending {
            let Ok(receipt) = self.metadata_receipt(account, &id) else {
                continue;
            };
            if matches!(receipt.body, ReceiptBody::ContactCatalog(_)) {
                continue;
            }
            if self.apply_metadata_receipt(account, &id, false).is_ok() {
                n += 1;
            }
        }
        Ok(n)
    }
    fn retain_contact_wire(&self, account: &str, ids: &[String], raw: &[u8]) -> Result<String> {
        let key = format!("metadata-wire:{}", uuid::Uuid::new_v4());
        let body = ContactWireReceipt {
            requested: ids.to_vec(),
            raw: raw.to_vec(),
        };
        let sealed = self
            .vault
            .seal(account, &key, &serde_json::to_vec(&body)?)?;
        self.store.put_runtime(account, &key, &sealed)?;
        Ok(key)
    }
    pub(super) fn metadata_contact_reply(
        &self,
        account: &str,
        ids: &[String],
    ) -> Result<MetadataReply<ContactLookup>> {
        let mut state = self.account_state(account)?;
        let capture =
            |state: &mut wechat_protocol::AccountState| -> Result<MetadataReply<ContactLookup>> {
                let raw = self
                    .account_upstream(account)?
                    .lookup_contacts_raw(state, ids)?;
                // Persist the verified body before any schema/identity decoding. A
                // decoder failure can be investigated offline without repeating RPC.
                self.retain_contact_wire(account, ids, &raw)?;
                let value = wechat_protocol::wire::decode_contacts(&raw, ids)?;
                self.save_state(account, state)?;
                Ok(MetadataReply { value, raw })
            };
        match capture(&mut state) {
            Ok(reply) => Ok(reply),
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, "agent-wechat metadata")?;
                capture(&mut state)
            }
            Err(error) => Err(error),
        }
    }
    fn metadata_openim_avatar_source(
        &self,
        account: &str,
        username: &str,
        room: Option<&str>,
    ) -> Result<String> {
        let mut state = self.account_state(account)?;
        let capture = |state: &mut AccountState| -> Result<String> {
            let raw = self
                .account_upstream(account)?
                .lookup_openim_contact_raw(state, username, room, None)?;
            self.retain_contact_wire(account, &[username.to_owned()], &raw)?;
            let contact = wechat_protocol::openim::decode_response(&raw, username)?;
            self.save_state(account, state)?;
            contact
                .small_avatar_url
                .filter(|value| !value.is_empty())
                .context(codes::AVATAR_NOT_ADVERTISED)
        };
        match capture(&mut state) {
            Ok(source) => Ok(source),
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, "agent-wechat OpenIM avatar")?;
                capture(&mut state)
            }
            Err(error) => Err(error),
        }
    }
    fn contact_unavailable(&self, account: &str) -> Result<Vec<CatalogRejection>> {
        const KEY: &str = "metadata-contacts-unavailable";
        let values = match self.store.runtime(account, KEY)? {
            Some(sealed) => serde_json::from_slice::<Vec<CatalogRejection>>(
                &self.vault.open_record(account, KEY, &sealed)?,
            )?,
            None => vec![],
        };
        let mut seen = std::collections::HashSet::new();
        ensure!(
            values.len() <= 10000
                && values.iter().all(|v| v.service_code == 1
                    && valid_name(&v.username).is_ok()
                    && seen.insert(v.username.clone())),
            codes::INVALID_CONTACT_UNAVAILABLE_LEDGER
        );
        Ok(values)
    }
    fn record_contact_hydration(&self, account: &str, outcome: &ContactHydration) -> Result<usize> {
        const KEY: &str = "metadata-contacts-unavailable";
        let mut ledger = self.contact_unavailable(account)?;
        // A successful explicit refresh clears an earlier rejection. Still
        // unavailable entries rotate behind other entries for the next pass.
        ledger.retain(|r| !outcome.settled.contains(&r.username));
        ledger.extend(outcome.rejections.clone());
        ensure!(
            ledger.len() <= 10000,
            codes::CONTACT_UNAVAILABLE_LEDGER_LIMIT
        );
        self.store.put_runtime(
            account,
            KEY,
            &self
                .vault
                .seal(account, KEY, &serde_json::to_vec(&ledger)?)?,
        )?;
        Ok(ledger.len())
    }
    fn metadata_contact_lookup(&self, account: &str, ids: &[String]) -> Result<ContactHydration> {
        let reply = self.metadata_contact_reply(account, ids)?;
        let mut hydration = contact_hydration(ids, &reply.value, 0);
        let id = self.stage_metadata_body(
            account,
            ReceiptBody::Contacts {
                requested: ids.to_vec(),
                reply,
            },
        )?;
        let applied = self.apply_metadata_receipt(account, &id, false)?;
        hydration.applied = applied.count;
        hydration.unreadable = applied.unreadable;
        self.record_contact_hydration(account, &hydration)?;
        Ok(hydration)
    }
    /// Exact lookup of known contacts for a queued refresh: which ones the
    /// service answered for, and which of those answers couldn't be read.
    pub(super) fn refresh_contact_snapshot(
        &self,
        account: &str,
        usernames: &[String],
    ) -> Result<ContactHydration> {
        for username in usernames {
            valid_name(username)?;
        }
        self.metadata_contact_lookup(account, usernames)
    }
    fn run_metadata(
        &self,
        account: &str,
        operation: &str,
        action: MetadataAction,
    ) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(120);
        self.metadata_check(account, operation, deadline)?;
        self.recover_metadata(account)?;
        match action {
            MetadataAction::Contact { contact_id } => {
                let outcome = self.metadata_contact_lookup(account, &[contact_id])?;
                Ok(
                    json!({"recordCount":outcome.applied,"failedItems":outcome.failed,"profileProjection":if outcome.failed==0{"complete"}else{"partial"},"coverage":"known_identity"}),
                )
            }
            MetadataAction::Group { group_id } => {
                let outcome =
                    self.metadata_contact_lookup(account, std::slice::from_ref(&group_id))?;
                let profile_revision = self.group_revision(account, &group_id)?;
                let epoch = self.store.runtime(account, "logout-epoch")?;
                let raw = self.group_read(account, epoch.as_deref(), |state| {
                    self.account_upstream(account)?
                        .group_detail_raw(state, &group_id)
                })?;
                let id = self.stage_metadata_body(
                    account,
                    ReceiptBody::GroupDetail {
                        group_id,
                        raw,
                        profile_revision,
                    },
                )?;
                self.apply_metadata_receipt(account, &id, false)?;
                Ok(
                    json!({"recordCount":outcome.applied+1,"failedItems":outcome.failed,"profileProjection":"partial","coverage":"group_metadata"}),
                )
            }
            MetadataAction::Members { group_id, version } => {
                self.metadata_contact_lookup(account, std::slice::from_ref(&group_id))?;
                let mut state = self.account_state(account)?;
                let profile_revision = self.group_revision(account, &group_id)?;
                let reply = self
                    .account_upstream(account)?
                    .lookup_room_receipt(&mut state, &group_id, version)?;
                self.save_state(account, &state)?;
                let complete = reply.value.full_member_ids.is_some();
                let id = self.stage_metadata_body(
                    account,
                    ReceiptBody::Roster {
                        reply,
                        complete,
                        profile_revision,
                    },
                )?;
                let count = self.apply_metadata_receipt(account, &id, false)?.count;
                Ok(
                    json!({"memberCount":count,"profileProjection":"complete","completeRoster":complete}),
                )
            }
            MetadataAction::Avatar {
                contact_id,
                room_id,
            } => {
                let source = if contact_id.ends_with("@openim") {
                    self.metadata_openim_avatar_source(account, &contact_id, room_id.as_deref())?
                } else {
                    let reply =
                        self.metadata_contact_reply(account, std::slice::from_ref(&contact_id))?;
                    let source = reply
                        .value
                        .contacts
                        .iter()
                        .find(|r| r.username == contact_id)
                        .and_then(|r| r.small_avatar_url.clone())
                        .filter(|s| !s.is_empty())
                        .context(codes::AVATAR_NOT_ADVERTISED)?;
                    let id = self.stage_metadata_body(
                        account,
                        ReceiptBody::Contacts {
                            requested: vec![contact_id.clone()],
                            reply,
                        },
                    )?;
                    self.apply_metadata_receipt(account, &id, false)?;
                    source
                };
                self.metadata_check(account, operation, deadline)?;
                let mut state = self.account_state(account)?;
                let bytes = self.upstream.download_avatar(&mut state, &source)?;
                self.save_state(account, &state)?;
                let id = self.stage_metadata_body(
                    account,
                    ReceiptBody::Avatar {
                        username: contact_id,
                        source_url: source,
                        bytes,
                    },
                )?;
                self.apply_metadata_receipt(account, &id, false)?;
                Ok(
                    json!({"recordCount":1,"profileProjection":"complete","representation":"advertised_small"}),
                )
            }
            MetadataAction::ContactSync { max_pages } => {
                self.sync_metadata_contacts(account, operation, max_pages, deadline)
            }
            MetadataAction::GroupSync { max_pages } => {
                self.sync_metadata_groups(account, operation, max_pages, deadline)
            }
            MetadataAction::ContactLabels {} => {
                let fetched = self.fetch_contact_labels(account, None)?;
                Ok(json!({"labelCount":fetched.len(),"profileProjection":"complete"}))
            }
        }
    }
    fn sync_metadata_contacts(
        &self,
        account: &str,
        operation: &str,
        max_pages: u32,
        deadline: Instant,
    ) -> Result<Value> {
        let mut sequences = match self.store.runtime(account, "metadata-contacts-cursor")? {
            Some(v) => serde_json::from_slice::<(u32, u32)>(&self.vault.open_record(
                account,
                "metadata-contacts-cursor",
                &v,
            )?)?,
            None => (0, 0),
        };
        let mut count = 0;
        // Explicit catalog passes retry at most one batch of earlier code1
        // rejections, then continue inventory. No permanent/deletion inference.
        let retry = self
            .contact_unavailable(account)?
            .into_iter()
            .take(2)
            .map(|r| r.username)
            .collect::<Vec<_>>();
        if !retry.is_empty() {
            self.metadata_check(account, operation, deadline)?;
            let outcome = self.metadata_contact_lookup(account, &retry)?;
            count += outcome.applied;
            if outcome.unresolved > 0 {
                return Ok(
                    json!({"recordCount":count,"failedItems":outcome.failed,"complete":false,"catalogComplete":false,"unavailableCount":self.contact_unavailable(account)?.len(),"reason":"unresolved_contact_results","resumeAvailable":true,"profileProjection":"partial"}),
                );
            }
        }
        let mut rejected_count = self.contact_unavailable(account)?.len();
        for page_index in 0..max_pages {
            if Instant::now() >= deadline {
                let mut result = bounded_catalog_result(count, page_index, "contact_inventory");
                result["failedItems"] = rejected_count.into();
                result["unavailableCount"] = rejected_count.into();
                result["catalogComplete"] = false.into();
                return Ok(result);
            }
            self.metadata_check(account, operation, deadline)?;
            let mut pending = None;
            for (id, _) in self.store.pending_metadata(account)? {
                if let ReceiptBody::ContactCatalog(reply) =
                    self.metadata_receipt(account, &id)?.body
                {
                    pending = Some((id, reply));
                    break;
                }
            }
            let (id, reply) = if let Some(pending) = pending {
                pending
            } else {
                let mut state = self.account_state(account)?;
                let reply = self.native_request(account, &mut state, async |request| {
                    request
                        .init_contacts_receipt(sequences.0, sequences.1)
                        .await
                })?;
                self.save_state(account, &state)?;
                let id =
                    self.stage_metadata_body(account, ReceiptBody::ContactCatalog(reply.clone()))?;
                (id, reply)
            };
            let checkpoint_key = format!("metadata-hydrated:{id}");
            let sealed_progress = self.store.runtime(account, &checkpoint_key)?;
            let plain_progress = sealed_progress
                .map(|sealed| self.vault.open_record(account, &checkpoint_key, &sealed))
                .transpose()?;
            let mut progress = catalog_hydration(
                plain_progress.as_deref().map(|v| v.as_slice()),
                &reply.value.usernames,
            )?;
            rejected_count = self.contact_unavailable(account)?.len();
            let remaining = reply
                .value
                .usernames
                .iter()
                .filter(|name| !progress.settled.contains(name))
                .cloned()
                .collect::<Vec<_>>();
            for names in remaining.chunks(2) {
                if Instant::now() >= deadline {
                    let mut result =
                        bounded_catalog_result(count, page_index + 1, "contact_inventory");
                    result["failedItems"] = rejected_count.into();
                    result["unavailableCount"] = rejected_count.into();
                    result["catalogComplete"] = false.into();
                    return Ok(result);
                }
                self.metadata_check(account, operation, deadline)?;
                let outcome = self.metadata_contact_lookup(account, names)?;
                count += outcome.applied;
                rejected_count = self.contact_unavailable(account)?.len();
                progress.settled.extend(outcome.settled);
                progress.rejections.extend(outcome.rejections);
                self.store.put_runtime(
                    account,
                    &checkpoint_key,
                    &self
                        .vault
                        .seal(account, &checkpoint_key, &serde_json::to_vec(&progress)?)?,
                )?;
                if outcome.unresolved > 0 {
                    return Ok(
                        json!({"recordCount":count,"failedItems":rejected_count+outcome.unresolved,"pages":page_index+1,"complete":false,"reason":"unresolved_contact_results","catalogComplete":false,"unavailableCount":rejected_count,"resumeAvailable":true,"profileProjection":"partial"}),
                    );
                }
            }
            self.apply_metadata_receipt(account, &id, true)?;
            self.store.clear_runtime(account, &checkpoint_key)?;
            sequences = (reply.value.contact_sequence, reply.value.room_sequence);
            if !reply.value.more {
                return Ok(contact_catalog_result(
                    count,
                    page_index + 1,
                    true,
                    rejected_count,
                ));
            }
        }
        Ok(contact_catalog_result(
            count,
            max_pages,
            false,
            rejected_count,
        ))
    }
    fn sync_metadata_groups(
        &self,
        account: &str,
        operation: &str,
        max_pages: u32,
        deadline: Instant,
    ) -> Result<Value> {
        let mut cursor = match self.store.runtime(account, "metadata-groups-cursor")? {
            Some(v) => self
                .vault
                .open_record(account, "metadata-groups-cursor", &v)?
                .to_vec(),
            None => vec![0],
        };
        let mut count = 0;
        for index in 0..max_pages {
            if Instant::now() >= deadline {
                return Ok(bounded_catalog_result(
                    count,
                    index,
                    "group_metadata_partial",
                ));
            }
            self.metadata_check(account, operation, deadline)?;
            let mut state = self.account_state(account)?;
            let page = self.native_request(account, &mut state, async |request| {
                request.group_inventory(&cursor).await
            })?;
            self.save_state(account, &state)?;
            let more = page.more;
            let wait = page.wait_seconds;
            let next = page.next_cursor.clone();
            let id = self.stage_metadata_body(account, ReceiptBody::GroupCatalog(page))?;
            count += self.apply_metadata_receipt(account, &id, false)?.count;
            if !more {
                return Ok(
                    json!({"recordCount":count,"pages":index+1,"complete":true,"coverage":"group_metadata_partial","profileProjection":"complete","absentGroupsRemoved":false}),
                );
            }
            cursor = next.context(codes::GROUP_CURSOR_MISSING)?;
            if wait > 10 {
                return Ok(
                    json!({"recordCount":count,"pages":index+1,"complete":false,"reason":"server_wait_bound","waitSeconds":wait,"profileProjection":"complete"}),
                );
            }
            for _ in 0..wait * 10 {
                if Instant::now() >= deadline {
                    return Ok(bounded_catalog_result(
                        count,
                        index + 1,
                        "group_metadata_partial",
                    ));
                }
                self.metadata_check(account, operation, deadline)?;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Ok(
            json!({"recordCount":count,"pages":max_pages,"complete":false,"reason":"page_bound","profileProjection":"complete"}),
        )
    }
    #[expect(clippy::too_many_lines)]
    pub(super) fn project_metadata_roster(
        &self,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        reply: &MetadataReply<RoomRoster>,
        options: &wechat_profile::WriteOptions,
        _complete: bool,
    ) -> Result<()> {
        let decoded = wechat_protocol::wire::decode_room(&reply.raw, &reply.value.room_id)?;
        let value = &decoded;
        wechat_profile::apply_contact_patch(
            location,
            keys,
            &ContactProjection {
                username: value.room_id.clone(),
                fields: RawFields::new(),
            },
            options,
        )?;
        let existing_nicknames: BTreeMap<String, Option<String>> = if value.members.is_empty() {
            BTreeMap::new()
        } else if let Ok(reader) = wechat_profile::ProfileReader::open(
            location.clone(),
            keys.clone(),
            wechat_profile::ReadOptions {
                stopped_or_consistent_snapshot: true,
                allow_plaintext: options.allow_plaintext,
                ..Default::default()
            },
        ) {
            if value.members.len() <= 16 {
                value
                    .members
                    .iter()
                    .filter_map(|member| {
                        reader
                            .contact(&member.username)
                            .ok()
                            .map(|contact| (member.username.clone(), contact.nickname))
                    })
                    .collect()
            } else {
                reader
                    .contact_pinyin()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(user, row)| (user, row.nick_name))
                    .collect()
            }
        } else {
            BTreeMap::new()
        };
        for member in &value.members {
            let mut fields = RawFields::new();
            if let Some(nickname) = &member.nickname {
                fields.insert("nick_name".into(), SqlValue::Text(nickname.clone()));
                let prior = existing_nicknames
                    .get(&member.username)
                    .and_then(|nick| nick.as_deref());
                if prior.is_some() && prior != Some(nickname.as_str()) {
                    // CGI 551 carries no pinyin fields; clear stale pinyin if the
                    // member's nickname changed so sorting derives from the new name.
                    fields.insert("pin_yin_initial".into(), SqlValue::Text(String::new()));
                    fields.insert("quan_pin".into(), SqlValue::Text(String::new()));
                }
            }
            wechat_profile::apply_contact_patch(
                location,
                keys,
                &ContactProjection {
                    username: member.username.clone(),
                    fields,
                },
                options,
            )?;
        }
        // f4 contains changed member rows whose known fields replace saved
        // values (omitted wire fields clear saved values). A separate,
        // count-checked f6/f7 list establishes the whole roster while
        // preserving saved entries for members omitted from f4.
        let members = if let Some(ids) = &value.full_member_ids {
            let reader = wechat_profile::ProfileReader::open(
                location.clone(),
                keys.clone(),
                wechat_profile::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    allow_plaintext: options.allow_plaintext,
                    ..Default::default()
                },
            )?;
            let mut old = std::collections::BTreeSet::new();
            let mut cursor = None;
            loop {
                let page = match reader.group_members(
                    &value.room_id,
                    &wechat_profile::ListQuery {
                        limit: Some(200),
                        cursor,
                        search: None,
                    },
                ) {
                    Ok(page) => page,
                    Err(wechat_profile::ProfileError::NotCached) => break,
                    Err(error) => return Err(error.into()),
                };
                old.extend(page.items.into_iter().map(|m| m.username));
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            let id_set: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
            let mut by_name = std::collections::HashMap::new();
            for member in &value.members {
                if id_set.contains(member.username.as_str()) {
                    ensure!(
                        by_name.insert(member.username.as_str(), member).is_none(),
                        codes::DUPLICATE_GROUP_ROSTER_MEMBER
                    );
                }
            }
            ensure!(
                ids.iter()
                    .all(|id| old.contains(id) || by_name.contains_key(id.as_str())),
                codes::GROUP_ROSTER_BASE_INCOMPLETE
            );
            ids.iter()
                .map(|id| match by_name.get(id.as_str()) {
                    Some(m) => wechat_profile::NativeMemberPatch {
                        username: id.clone(),
                        display: m.room_display_name.clone().map_or(
                            wechat_profile::NativeFieldPatch::Clear,
                            wechat_profile::NativeFieldPatch::Set,
                        ),
                        flags: wechat_profile::NativeFieldPatch::Set(m.flags),
                        opaque: m.opaque.clone().map_or(
                            wechat_profile::NativeFieldPatch::Clear,
                            wechat_profile::NativeFieldPatch::Set,
                        ),
                    },
                    None => wechat_profile::NativeMemberPatch {
                        username: id.clone(),
                        display: wechat_profile::NativeFieldPatch::Keep,
                        flags: wechat_profile::NativeFieldPatch::Keep,
                        opaque: wechat_profile::NativeFieldPatch::Keep,
                    },
                })
                .collect()
        } else {
            value
                .members
                .iter()
                .map(|m| wechat_profile::NativeMemberPatch {
                    username: m.username.clone(),
                    display: m.room_display_name.clone().map_or(
                        wechat_profile::NativeFieldPatch::Clear,
                        wechat_profile::NativeFieldPatch::Set,
                    ),
                    flags: wechat_profile::NativeFieldPatch::Set(m.flags),
                    opaque: m.opaque.clone().map_or(
                        wechat_profile::NativeFieldPatch::Clear,
                        wechat_profile::NativeFieldPatch::Set,
                    ),
                })
                .collect()
        };
        let patch = wechat_profile::NativeRosterPatch {
            username: value.room_id.clone(),
            members,
            complete_roster: value.full_member_ids.is_some(),
            administrator_ids: value.administrator_ids.clone(),
        };
        wechat_profile::apply_native_roster_patch(location, keys, &patch, options)?;
        if let Some(owner) = &value.owner {
            let mut fields = RawFields::new();
            fields.insert("owner".into(), SqlValue::Text(owner.clone()));
            wechat_profile::apply_group_patch(
                location,
                keys,
                &wechat_profile::GroupProjection {
                    username: value.room_id.clone(),
                    fields,
                    detail_fields: None,
                    members: vec![],
                    complete_roster: false,
                },
                options,
            )?;
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "metadata_tests.rs"]
mod tests;
