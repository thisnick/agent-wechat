//! Saving a group's fetched details, which hold its announcement and its
//! pinned messages, and asking for a refresh of them.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};

impl Core {
    /// Save fetched group details (CGI 223), unless newer ones are saved.
    pub(in crate::runtime) fn project_group_detail(
        &self,
        account: &str,
        group: &str,
        raw: &[u8],
        required_version: u32,
        intent: &str,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, intent)?;

        let detail = wechat_protocol::decode_group_detail(raw, group)?;
        ensure!(
            detail.version >= required_version,
            codes::GROUP_DETAIL_REFRESH_INCOMPLETE
        );
        let version_key = format!(
            "group-detail-version:{:x}",
            Sha256::digest(group.as_bytes())
        );
        let old = self
            .store
            .runtime(account, &version_key)?
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or_default();
        if detail.version >= old {
            let mut fields: RawFields = [
                ("username_", SqlValue::Text(group.to_owned())),
                ("announcement_", SqlValue::Text(detail.announcement)),
                ("announcement_editor_", SqlValue::Text(detail.editor)),
                (
                    "announcement_publish_time_",
                    SqlValue::Integer(detail.published_at.to_string()),
                ),
                (
                    "chat_room_status_",
                    SqlValue::Integer(detail.status.to_string()),
                ),
                ("xml_announcement_", SqlValue::Text(detail.xml)),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect();
            if let Some(record) = self.group_detail_record(account, group, raw)? {
                fields.insert(
                    "ext_buffer_".into(),
                    SqlValue::Blob(STANDARD.encode(record)),
                );
            }
            wechat_profile::apply_group_patch(
                &location,
                &keys,
                &GroupProjection {
                    username: group.to_owned(),
                    fields: RawFields::new(),
                    detail_fields: Some(fields),
                    members: vec![],
                    complete_roster: false,
                },
                &options,
            )?;
            self.store
                .put_runtime(account, &version_key, detail.version.to_string().as_bytes())?;
        }

        Ok(())
    }

    /// The group's saved detail record with the pin list and version from
    /// `raw`. `None` when either can't be read, which leaves the saved record
    /// as it is and still lets the announcement be saved.
    fn group_detail_record(
        &self,
        account: &str,
        group: &str,
        raw: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let saved = self
            .profile_reader_owned(account)?
            .group_detail_record(group)?;
        let version = wechat_protocol::decode_group_detail(raw, group)?.version;
        let Ok(pins) = wechat_protocol::group_pin_list(raw) else {
            return Ok(None);
        };
        if wechat_protocol::decode_group_pin_list(&pins).is_err() {
            return Ok(None);
        }
        Ok(wechat_profile::merge_group_detail_record(&saved, &pins, version).ok())
    }

    /// Fetch a group's details again in the background, once for each `source`.
    /// A refresh of the group that hasn't started yet serves this one too.
    pub(in crate::runtime) fn queue_group_detail_refresh(
        &self,
        account: &str,
        group: &str,
        source: &str,
        origin: &str,
    ) -> Result<()> {
        // Without the `projected:` prefix at its start, the source isn't taken
        // for a sync command that waits for this refresh.
        let source = format!("group-detail:{source}");
        let key = key(&source);
        let held = key.replace("pending:", "held:");
        for known in [done(&source), held, key.clone()] {
            if self.store.runtime(account, &known)?.is_some() {
                return Ok(());
            }
        }
        let epoch = self.store.runtime(account, "logout-epoch")?;
        for (key, sealed) in self.store.incoming_group_refreshes(account)? {
            let job: Refresh =
                serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
            let unstarted = job.attempts == 0 && job.detail_raw.is_none();
            if job.group == group && job.detail && unstarted && job.epoch == epoch {
                return Ok(());
            }
        }
        let job = Refresh {
            group: group.into(),
            source,
            origin: origin.into(),
            members: false,
            detail: true,
            member_version: 0,
            detail_version: 0,
            epoch,
            attempts: 0,
            contact_raw: None,
            roster_raw: None,
            detail_raw: None,
            contact_revision: None,
            not_before: 0,
        };
        self.save_incoming_group(account, &key, &job)?;
        self.wake_account(account);
        Ok(())
    }

    /// Whether the profile holds this pin notice from someone other than this
    /// receipt, such as the official client before a takeover. Its row stays
    /// as it is.
    pub(crate) fn pin_notice_already_saved(
        &self,
        account: &str,
        notice: &wechat_protocol::wire::AddMessage,
        receipt: &str,
    ) -> Result<bool> {
        let Some(server_id) = notice.server_message_id.as_deref() else {
            return Ok(false);
        };
        let started = format!("{receipt}:message-started");
        if self.store.runtime(account, &started)?.is_some() {
            return Ok(false);
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        let row = wechat_profile::find_projected_message(
            &location,
            &keys,
            &notice.peer,
            server_id,
            &options,
        )?;
        Ok(row.is_some())
    }

    /// Refresh a group's pins after one of its saved pinned messages is
    /// recalled, as the official client does. A pin list that can't be read
    /// doesn't stop the recall.
    pub(crate) fn refresh_pins_after_recall(
        &self,
        account: &str,
        group: &str,
        server_id: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        if !group.ends_with("@chatroom") {
            return Ok(());
        }
        let pinned = self
            .profile_reader_owned(account)
            .ok()
            .and_then(|reader| reader.group_detail_record(group).ok())
            .and_then(|record| wechat_profile::group_detail_pin_list(&record).ok())
            .and_then(|list| wechat_protocol::decode_group_pin_list(&list).ok())
            .is_some_and(|pins| {
                pins.iter()
                    .any(|pin| pin.server_id.to_string() == server_id)
            });
        if pinned {
            self.queue_group_detail_refresh(account, group, &format!("recall:{receipt}"), origin)?;
        }
        Ok(())
    }
}
