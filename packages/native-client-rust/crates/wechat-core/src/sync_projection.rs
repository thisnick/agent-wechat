//! Projection of sealed native sync commands into exclusively owned local files.
//! Original protocol bytes remain in the encrypted apply journal. Ordinary row
//! policy is deliberately separate from an exhaustive native status enum.
use super::*;
use anyhow::ensure;
use wechat_profile::{
    ContactProjection, MessageProjection, MessageSessionProjection, RawFields, SqlValue,
};
use wechat_protocol::wire::{AddMessage, SyncCommand};

#[cfg(test)]
#[path = "sync_replay_tests.rs"]
mod sync_replay_tests;

/// A safe, typed obligation. The sealed batch retains the original command;
/// reporting this value never constitutes applying its native side effects.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionBlocked {
    command_id: i32,
    message_type: Option<i32>,
    classification: &'static str,
    operation_ids: Vec<u32>,
    system_kind: Option<&'static str>,
    /// A label for the control's peer, never its identity; see [`peer_kind`].
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_kind: Option<&'static str>,
    reason: &'static str,
}
/// Blocker reasons for commands this build can't apply, where no later local
/// work will change that: status and system controls with no supported effect
/// (including session exit, opcode 5), own-account updates (commands 1, 35
/// and 44), unknown commands, message types the profile writer doesn't
/// support and unreadable control metadata. Since 2026-11-19 the owner treats these as
/// handled instead of holding the batch and the official profile's saved sync
/// position: `apply_sync_command_with_media` applies every supported part
/// first, then skips the rest. Updates that wait on other local work don't
/// hold their batch either: a group update, a sticker control, a superseded
/// pin and contact fields with unresolved or unreadable controls are
/// acknowledged at once, and the group refresh, sticker reconciliation or an
/// exact contact lookup finishes them in the background. Deleting an existing
/// contact through an unsupported path still holds: skipping it would leave a
/// deleted contact in the profile for good.
/// So does a recall (`revokemsg`) in a form this build doesn't accept:
/// skipping it would leave the recalled message visible.
const SKIPPED_BLOCKERS: [&str; 3] = [
    "unsupported_sync_control",
    "unsupported_message_projection_type",
    "invalid_sync_control_metadata",
];
/// Peers the Linux 4.1.13.26 session-entry worker (status opcode 2) returns
/// for before any unread clear, construction, observer or timer.
pub(super) const ENTRY_EXCLUDED_PEERS: [&str; 13] = [
    "brandsessionholder",
    "brandservicesessionholder",
    "qmessage",
    "medianote",
    "gh_22b87fa7cb3c",
    "qqsync",
    "lbsapp",
    "shakeapp",
    "floatbottle",
    "masssendapp",
    "gh_43f2581f6fd6",
    "appbrandcustomerservicemsg",
    "service_officialaccounts",
];
fn is_group_chat_id(peer: &str) -> bool {
    peer.ends_with("@chatroom") || peer.ends_with("@im.chatroom")
}

/// A diagnostic label for a control's peer, never its identity: `group`,
/// `excluded` (a built-in session holder or endpoint with its own handling),
/// `classified` (the shipped account classifier's set) or `ordinary`.
pub(super) fn peer_kind(peer: &str) -> &'static str {
    if is_group_chat_id(peer) {
        "group"
    } else if ENTRY_EXCLUDED_PEERS.contains(&peer)
        || matches!(peer, "notifymessage" | "notification_messages" | "fmessage")
    {
        "excluded"
    } else if super::contact_classification::classified_account(peer) {
        "classified"
    } else {
        "ordinary"
    }
}
impl std::fmt::Display for ProjectionBlocked {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason)
    }
}
impl std::error::Error for ProjectionBlocked {}
pub(crate) fn projection_blocker(error: &anyhow::Error) -> Option<Value> {
    error
        .downcast_ref::<ProjectionBlocked>()
        .and_then(|value| serde_json::to_value(value).ok())
}
/// Batches a replay reports with their held commands. Only batches this
/// replay tried are listed; `pendingBatches` counts every unfinished batch.
pub(crate) const HELD_BATCH_REPORT_LIMIT: usize = 20;
/// Describe why a command is held, for `projection.blocked` and the replay
/// result. A plain error is reported only when it is an identifier-shaped
/// code; free text could carry account data.
pub(crate) fn held_command(command_id: i32, error: &anyhow::Error) -> Value {
    projection_blocker(error).unwrap_or_else(|| {
        let message = error.to_string();
        let code = (!message.is_empty()
            && message.len() <= 64
            && message
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
        .then_some(message);
        json!({"commandId":command_id,"reason":"unsupported_or_unavailable_profile","errorCode":code})
    })
}
fn command_blocker(command: &SyncCommand) -> ProjectionBlocked {
    // Linux 4.1.13.26 dispatch at 0x6226f90 (table 0x1f201bc) calls:
    // 1 -> 0x6227930 -> ModUserInfo constructor 0x7ca80a0;
    // 4 -> 0x6228370 -> DelContact constructor 0x7bfb450;
    // 35 -> 0x62280d0 -> ModUserImg constructor 0x7cac120;
    // 44 -> 0x6227d50 -> UserInfoExt constructor 0x7c9b410.
    // These generated consumers establish types; complete SQL maps remain open.
    let classification = match command.id {
        1 => "mod_user_info",
        4 => "delete_contact",
        35 => "mod_user_image",
        44 => "user_info_ext",
        _ => "unknown_native_command",
    };
    ProjectionBlocked {
        command_id: command.id,
        message_type: None,
        classification,
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_sync_control",
    }
}
fn message_blocker(message: &AddMessage) -> ProjectionBlocked {
    let mut result = ProjectionBlocked {
        command_id: 5,
        message_type: Some(message.message_type),
        classification: match message.message_type {
            51 => "status_notification",
            10002 => "system_control",
            _ => "unsupported_message_variant",
        },
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_message_projection_type",
    };
    if !matches!(message.message_type, 51 | 10002) {
        return result;
    }
    result.reason = "unsupported_sync_control";
    result.peer_kind = Some(peer_kind(&message.peer));
    let parse = || -> Result<(Vec<u32>, Option<&'static str>)> {
        // An incoming group system message carries the "sender:\n" envelope
        // before its XML; classify the XML, never the sender. Without a valid
        // envelope the whole content is tried.
        let body = if message.message_type == 10002
            && is_group_chat_id(&message.from)
            && !message.outgoing
        {
            envelope(message)
                .map(|(_, body)| body)
                .unwrap_or(&message.content[..])
        } else {
            &message.content[..]
        };
        let content = std::str::from_utf8(body)?;
        ensure!(
            content.len() <= 1024 * 1024
                && !content.to_ascii_uppercase().contains("<!DOCTYPE")
                && !content.to_ascii_uppercase().contains("<!ENTITY"),
            "invalid_control_xml"
        );
        let doc = roxmltree::Document::parse(content)?;
        ensure!(doc.descendants().count() <= 4096, "invalid_control_xml");
        let root = doc.root_element();
        if message.message_type == 51 {
            ensure!(
                root.tag_name().name() == "msg" && root.tag_name().namespace().is_none(),
                "invalid_control_xml"
            );
            let mut ids = vec![];
            for op in root.children().filter(|node| node.is_element()) {
                ensure!(
                    op.tag_name().name() == "op" && op.tag_name().namespace().is_none(),
                    "invalid_control_xml"
                );
                let raw = op.attribute("id").context("invalid_control_xml")?;
                ensure!(
                    !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit()),
                    "invalid_control_xml"
                );
                ids.push(raw.parse()?);
                ensure!(ids.len() <= 64, "invalid_control_xml");
            }
            ensure!(!ids.is_empty(), "invalid_control_xml");
            Ok((ids, None))
        } else {
            // Only known discriminator labels may enter an event. Arbitrary XML
            // names/attributes can contain private data and stay sealed.
            let kind = if root.tag_name().name() == "sysmsg"
                && root.tag_name().namespace().is_none()
            {
                match root.attribute("type") {
                    Some("functionmsg") => Some("functionmsg"),
                    Some("dynacfg") => Some("dynacfg"),
                    Some("WeChatOut") => Some("WeChatOut"),
                    Some("ClientCheckGetExtInfo") => Some("ClientCheckGetExtInfo"),
                    Some("revokemsg") => Some("revokemsg"),
                    Some("paymsg") => Some("paymsg"),
                    _ => Some("unknown"),
                }
            } else if root.tag_name().name() == "appmsg" && root.tag_name().namespace().is_none() {
                Some("appmsg")
            } else {
                Some("unknown")
            };
            Ok((vec![], kind))
        }
    };
    match parse() {
        Ok((ids, kind)) => {
            result.operation_ids = ids;
            result.system_kind = kind;
        }
        Err(_) => result.reason = "invalid_sync_control_metadata",
    }
    result
}

fn deleted_contact_username(payload: &[u8]) -> Result<String> {
    use wechat_protocol::protobuf as p;
    let fields = p::decode(payload)?;
    let nested = p::decode(p::data(&fields, 1)?)?;
    let username = std::str::from_utf8(p::data(&nested, 1)?)?.to_string();
    identity(&username)?;
    for number in [2, 3] {
        if let Some(value) = p::optional(&fields, number)? {
            let p::Value::Varint(value) = value else {
                bail!("invalid_delete_contact_metadata")
            };
            u32::try_from(*value)?;
        }
    }
    Ok(username)
}
fn contact_absent(reader: &wechat_profile::ProfileReader, username: &str) -> Result<bool> {
    // A hidden catalog entry still exists. Check the retained identity across
    // all categories before treating a deletion command as an absent-row no-op.
    match reader.contact(username) {
        Ok(_) => Ok(false),
        Err(wechat_profile::ProfileError::NotCached) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

fn identity(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        bail!("invalid_message_identity")
    }
    Ok(())
}
fn envelope(message: &AddMessage) -> Result<(String, &[u8])> {
    if is_group_chat_id(&message.from) && !message.outgoing && message.message_type != 10000 {
        let end = message
            .content
            .windows(2)
            .take(513)
            .position(|p| p == b":\n")
            .context("unsupported_group_sender_envelope")?;
        let sender = std::str::from_utf8(&message.content[..end])?;
        identity(sender)?;
        if is_group_chat_id(sender) {
            bail!("invalid_group_sender_envelope")
        }
        Ok((sender.into(), &message.content[end + 2..]))
    } else {
        Ok((
            message
                .sender_id
                .clone()
                .unwrap_or_else(|| message.from.clone()),
            &message.content,
        ))
    }
}
pub(super) fn app_fields(content: &[u8]) -> Result<(u32, Option<String>)> {
    let text = std::str::from_utf8(content)?;
    if text.len() > 1024 * 1024
        || text.to_ascii_uppercase().contains("<!DOCTYPE")
        || text.to_ascii_uppercase().contains("<!ENTITY")
    {
        bail!("invalid_app_message_metadata")
    }
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20_000,
            ..Default::default()
        },
    )?;
    if doc
        .descendants()
        .any(|n| n.ancestors().take(34).count() > 32)
    {
        bail!("invalid_app_message_metadata")
    }
    let root = doc.root_element();
    let app = if root.tag_name().name() == "appmsg" {
        root
    } else {
        let mut apps = root
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "appmsg");
        let app = apps.next().context("missing_app_message_metadata")?;
        if apps.next().is_some() {
            bail!("ambiguous_app_message_metadata")
        }
        app
    };
    let mut types = app
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "type");
    let subtype = types
        .next()
        .and_then(|n| n.text())
        .context("missing_app_message_type")?
        .parse::<u32>()?;
    if types.next().is_some() || subtype > i32::MAX as u32 {
        bail!("invalid_app_message_type")
    }
    let mut titles = app
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "title");
    let title = titles.next().and_then(|n| n.text()).map(str::to_owned);
    if titles.next().is_some() {
        bail!("ambiguous_app_message_title")
    }
    Ok((subtype, title))
}
fn fields(message: &AddMessage, body: &[u8], sort: i64) -> Result<(RawFields, String)> {
    if message.content.len() > 4 * 1024 * 1024 {
        bail!("message_content_too_large")
    }
    if ![1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000].contains(&message.message_type) {
        bail!("unsupported_message_projection_type")
    }
    if message.message_type == 48 && crate::locations::parse(std::str::from_utf8(body)?).is_none() {
        bail!("invalid_location_metadata")
    }
    let (subtype, title) = if message.message_type == 49 {
        app_fields(body)?
    } else {
        (0, None)
    };
    let local_type = (u64::from(subtype) << 32) | message.message_type as u64;
    let mut fields = RawFields::new();
    for (key, value) in [
        ("local_type", local_type as i64),
        ("sort_seq", sort),
        ("create_time", message.created_at as i64),
        ("status", if message.message_type == 10000 { 4 } else { 3 }),
        ("upload_status", 0),
        (
            "download_status",
            if message.message_type == 34 && !message.inline_data.is_empty() {
                1
            } else {
                0
            },
        ),
        (
            "server_seq",
            message
                .server_sequence
                .context("missing_verified_message_sequence")? as i64,
        ),
        ("origin_source", 2),
        (
            "WCDB_CT_message_content",
            if message.message_type == 1 || message.message_type >= 10000 {
                0
            } else {
                4
            },
        ),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    // Uncached media starts pending (download_status0); caching later has its own
    // exact resource transition. These rows are not represented as downloaded.
    fields.insert(
        "message_content".into(),
        if message.message_type == 1 || message.message_type >= 10000 {
            SqlValue::Text(std::str::from_utf8(&message.content)?.to_string())
        } else {
            wechat_profile::compressed_profile_field(&message.content)?
        },
    );
    fields.insert(
        "source".into(),
        wechat_profile::compressed_profile_field(message.msgsource.as_deref().unwrap_or_default())?,
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let summary = match message.message_type {
        10000 => {
            let text = std::str::from_utf8(body)?;
            crate::payments::stored_notice(text).unwrap_or_else(|| text.to_string())
        }
        1 => std::str::from_utf8(body)?.to_string(),
        42 | 66 | 67 => crate::contact_cards::session_summary_for_card(
            i64::from(message.message_type),
            std::str::from_utf8(body)?,
        ),
        49 => title.unwrap_or_default(),
        _ => String::new(),
    };
    Ok((fields, summary))
}
impl Core {
    /// Mask a validated recall without applying its profile write or marking the command complete.
    pub(super) fn mask_sync_recall_before_yield(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        own: &str,
        origin: &str,
        reader: &mut Option<Arc<wechat_profile::ProfileReader>>,
    ) -> Result<()> {
        if command.id != 5 {
            return Ok(());
        }
        let Ok(message) = wechat_protocol::wire::decode_add_message(&command.payload, own) else {
            return Ok(());
        };
        if let Ok(Some(recall)) = crate::recalls::incoming_recall(&message, own) {
            if !crate::sticker_control::supported_sticker_control(&message, own)
                && self.store.runtime(account, receipt)?.is_none()
                && self
                    .store
                    .recall_marker(account, &recall.thread, &recall.server)?
                    .is_none()
            {
                self.retain_control_raw(account, command, receipt)?;
                self.mask_pending_sync_recall(account, &recall, origin, receipt, reader)?;
            }
        }
        Ok(())
    }

    fn retain_control_raw(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
    ) -> Result<()> {
        let key = format!("sync-control:{receipt}");
        if let Some(sealed) = self.store.runtime(account, &key)? {
            ensure!(
                *self.vault.open_record(account, &key, &sealed)? == command.payload,
                "sync_control_receipt_conflict"
            );
        } else {
            self.store.put_runtime(
                account,
                &key,
                &self.vault.seal(account, &key, &command.payload)?,
            )?;
        }
        Ok(())
    }
    fn retain_ignored_sync_control(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        ensure!(command.id == 23, "unknown_sync_control_cannot_be_ignored");
        self.retain_control_raw(account, command, receipt)?;
        self.store.append_event_once(account, &format!("control-observed:{receipt}"), "account.control_observed", &json!({"commandId":23,"classification":"native_dispatcher_ignored","projection":"not_applicable_current_build","policy":"linux_4_1_13_26","origin":origin}))?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }
    pub(crate) fn apply_sync_command(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        self.apply_sync_command_with_media(account, command, receipt, origin, false)
    }
    pub(crate) fn apply_received_sync_command(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        self.apply_sync_command_with_media(account, command, receipt, origin, true)
    }
    fn apply_sync_command_with_media(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
        download_media: bool,
    ) -> Result<()> {
        #[cfg(test)]
        self.projection_command_attempts
            .fetch_add(1, Ordering::Relaxed);
        let error =
            match self.apply_sync_command_once(account, command, receipt, origin, download_media) {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
        if let Some(blocked) = error.downcast_ref::<ProjectionBlocked>().filter(|blocked| {
            SKIPPED_BLOCKERS.contains(&blocked.reason) && blocked.system_kind != Some("revokemsg")
        }) {
            return self.skip_unsupported_command(account, command, receipt, origin, blocked);
        }
        Err(error)
    }
    /// Treat a command this build can't apply as handled, so its batch
    /// finishes and the profile's saved sync position can move. Its raw bytes
    /// stay sealed under `sync-control:{receipt}` and a label of its kind,
    /// never its content, under `skipped-control:{receipt}`; both are kept for
    /// good, so a later version can find and apply skipped commands. The label
    /// also feeds `wx store usage` (`skippedControls`) and an event.
    fn skip_unsupported_command(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
        blocked: &ProjectionBlocked,
    ) -> Result<()> {
        self.retain_control_raw(account, command, receipt)?;
        let label = serde_json::to_value(blocked)?;
        self.store.append_event_once(
            account,
            &format!("control-skipped:{receipt}"),
            "account.control_observed",
            &json!({"control":label,"origin":origin,"projection":"skipped"}),
        )?;
        self.store.put_runtime(
            account,
            &format!("skipped-control:{receipt}"),
            &serde_json::to_vec(&label)?,
        )?;
        // An earlier version recorded this command as blocking its batch.
        self.store
            .clear_runtime(account, &format!("blocked-control:{receipt}"))?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }
    /// Acknowledge a contact record without applying it and look the contact
    /// up in the background for its current state. Its raw bytes and a skip
    /// label are kept, like any command this build doesn't apply.
    fn acknowledge_contact_with_lookup(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
        username: &str,
        reason: &'static str,
    ) -> Result<()> {
        self.queue_remark_refresh(account, username, receipt)?;
        let mut blocked = command_blocker(command);
        blocked.classification = "contact_update";
        blocked.reason = reason;
        self.skip_unsupported_command(account, command, receipt, origin, &blocked)
    }
    /// Whether a business-account record has the contact type (0 to 4) the
    /// business writer requires, from the record or the saved contact row.
    fn business_contact_type_known(
        &self,
        account: &str,
        username: &str,
        patch: &ContactProjection,
    ) -> Result<bool> {
        let local_type = match patch.fields.get("local_type") {
            Some(SqlValue::Integer(value)) => value.parse::<i64>().ok(),
            Some(_) => None,
            None => match self.profile_reader(account)?.contact(username) {
                Ok(saved) => saved.local_type,
                Err(wechat_profile::ProfileError::NotCached) => None,
                Err(error) => return Err(error.into()),
            },
        };
        Ok(matches!(local_type, Some(0..=4)))
    }
    #[expect(clippy::too_many_lines)]
    fn apply_sync_command_once(
        &self,
        account: &str,
        command: &SyncCommand,
        receipt: &str,
        origin: &str,
        download_media: bool,
    ) -> Result<()> {
        if command.id == 4 {
            // Native DelContact handler 0x6228370 calls 0x786f830. Lookup
            // 0x786e260 returning no Contact jumps to 0x786fe54 without mutation.
            // Ordinary existing rows use the supported membership/category transition.
            // Other deletion paths remain blocked until their writer is supported.
            self.account_state(account)?;
            let username = deleted_contact_username(&command.payload)?;
            if self.apply_received_contact_removal(account, &username, receipt, origin)? {
                return Ok(());
            }
            if !contact_absent(&self.profile_reader(account)?, &username)? {
                let mut blocked = command_blocker(command);
                blocked.reason = "unsupported_existing_contact_deletion";
                return Err(blocked.into());
            }
            self.retain_control_raw(account, command, receipt)?;
            self.store.append_event_once(account, &format!("control-observed:{receipt}"), "account.control_observed", &json!({"commandId":4,"classification":"delete_contact_absent","projection":"no_change","policy":"linux_4_1_13_26","origin":origin}))?;
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(());
        }
        if command.id == 23 {
            // The pinned NewSync dispatcher 0x61e0180 (mask 0x100800000016)
            // and metadata dispatcher 0x622719d log command 23 and continue
            // without parsing or forwarding it.
            // Retain it explicitly; this is not a general unknown-command rule.
            self.account_state(account)?;
            self.retain_ignored_sync_control(account, command, receipt, origin)?;
            return Ok(());
        }
        if !matches!(command.id, 2 | 5) {
            return Err(command_blocker(command).into());
        }
        let state = self.account_state(account)?;
        let parsed = if command.id == 5 {
            let mut message =
                wechat_protocol::wire::decode_add_message(&command.payload, &state.own_username)?;
            if self.apply_received_friend(account, &message, receipt)? {
                return Ok(());
            }
            if crate::sticker_control::supported_sticker_control(&message, &state.own_username) {
                // Acknowledged now; the reconciliation job scheduled after
                // each sync reads the retained marker and refreshes stickers
                // in the background instead of holding this batch.
                self.retain_control_raw(account, command, receipt)?;
                self.retain_sticker_refresh(account, receipt)?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
            if let Some(recall) = crate::recalls::incoming_recall(&message, &state.own_username)? {
                self.retain_control_raw(account, command, receipt)?;
                self.apply_confirmed_recall_with_notice(
                    account,
                    &recall.thread,
                    &recall.server,
                    recall.recalled_at,
                    recall.replacement_text.as_deref(),
                    origin,
                    receipt,
                )?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
            if let Some(read) =
                super::read_control::parse_remote_thread_read(&message, &state.own_username)
            {
                let options = self.write_options(account, receipt)?;
                let (location, keys) = self.profile_location_keys(account)?;
                self.retain_control_raw(account, command, receipt)?;
                let projection = wechat_profile::mark_read_thread(
                    &location,
                    &keys,
                    &read.thread,
                    read.through_time,
                    &options,
                )?;
                self.store.append_event_once(
                    account,
                    &format!("remote-thread-read:{receipt}"),
                    "thread.read-state",
                    &json!({"threadId":read.thread,"readScope":"thread","origin":"remote_read","throughTime":read.through_time,"projection":projection}),
                )?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
            if let Some(read) =
                super::read_control::parse_remote_thread_entry_read(&message, &state.own_username)
            {
                self.retain_control_raw(account, command, receipt)?;
                self.apply_partial_thread_read(
                    account,
                    &read,
                    receipt,
                    super::read_control::PartialThreadRead::Entry,
                )?;
                // Linux 4.1.13.26: the entry worker returns for its built-in
                // exclusions before doing anything, and for a group or a peer
                // the shipped classifier leaves unclassified it only clears
                // unread through the notification time. Classified peers can
                // create a session row, and `notifymessage`-style aggregates
                // and hidden sessions get an unread clear this writer skips,
                // so those stay blocked.
                if let Some(classification) = self.entry_read_completes(account, &read, receipt)? {
                    self.store.append_event_once(
                        account,
                        &format!("control-no-local-effect:{receipt}"),
                        "account.control_observed",
                        &json!({"commandId":5,"messageType":51,"operationIds":[2],"classification":classification,"projection":"no_further_effect","policy":"linux_4_1_13_26","origin":origin}),
                    )?;
                    self.store.put_runtime(account, receipt, b"1")?;
                    return Ok(());
                }
            }
            if let Some(read) =
                super::read_control::parse_remote_thread_exit_read(&message, &state.own_username)
            {
                self.retain_control_raw(account, command, receipt)?;
                self.apply_partial_thread_read(
                    account,
                    &read,
                    receipt,
                    super::read_control::PartialThreadRead::Exit,
                )?;
                // Session exit has additional observer and auto-dismiss
                // behavior. Retain the full command as blocked below, even
                // after its independently journaled unread component is done.
            }
            if let Some(control) =
                super::status_control::parse_no_local_effect_status(&message, &state.own_username)
            {
                self.retain_control_raw(account, command, receipt)?;
                self.store.append_event_once(
                    account,
                    &format!("control-no-local-effect:{receipt}"),
                    "account.control_observed",
                    &json!({"commandId":5,"messageType":51,"operationIds":control.operation_ids(),"classification":control.classification(),"projection":"no_local_effect","policy":"linux_4_1_13_26","origin":origin}),
                )?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
            if let Some(control) =
                super::system_control::parse_no_local_effect_system(&message, &state.own_username)
            {
                self.retain_control_raw(account, command, receipt)?;
                self.store.append_event_once(
                    account,
                    &format!("control-no-local-effect:{receipt}"),
                    "account.control_observed",
                    &json!({"commandId":5,"messageType":10002,"classification":control.classification(),"projection":"no_local_effect","policy":"linux_4_1_13_26","origin":origin}),
                )?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
            if let Some(control) = crate::payments::parse_control(&message) {
                self.retain_control_raw(account, command, receipt)?;
                match self.apply_payment_control(
                    account,
                    &message,
                    control,
                    &state.own_username,
                    receipt,
                    origin,
                )? {
                    crate::payments::PaymentOutcome::Done => {
                        self.store.put_runtime(account, receipt, b"1")?;
                        return Ok(());
                    }
                    crate::payments::PaymentOutcome::Notice(content) => {
                        // Saved below like a system notice, under the control's
                        // own message identity.
                        message.message_type = 10000;
                        message.content = content.into_bytes();
                    }
                    crate::payments::PaymentOutcome::Unsupported => {}
                }
            }
            if ![1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000].contains(&message.message_type) {
                // Skipped as handled; see `SKIPPED_BLOCKERS`.
                return Err(message_blocker(&message).into());
            }
            Some(message)
        } else {
            None
        };
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        if command.id == 2 {
            let contact = wechat_protocol::wire::decode_contact_record(&command.payload)?;
            let fields_applied = format!("contact-fields:{receipt}");
            let mute_applied = format!("contact-mute:{receipt}");
            let pin_applied = format!("contact-pin:{receipt}");
            if self.store.runtime(account, &fields_applied)?.is_none() {
                self.invalidate_contact_pinning(account, &contact, receipt)?;
                if self.contact_pin_superseded(account, &contact, receipt)? {
                    // A newer revision of this contact exists, so this
                    // record's values may be stale. Don't apply them or hold
                    // the batch: acknowledge it and look the contact up in
                    // the background for its current state.
                    return self.acknowledge_contact_with_lookup(
                        account,
                        command,
                        receipt,
                        origin,
                        &contact.username,
                        "contact_pin_projection_superseded",
                    );
                }
                self.invalidate_contact_privacy(account, &contact, receipt)?;
            }
            if self.store.runtime(account, &fields_applied)?.is_none()
                && self.store.runtime(account, &mute_applied)?.is_none()
            {
                self.invalidate_contact_notifications(account, &contact, receipt)?;
            }
            let controlled = match wechat_protocol::controlled_contact_fields(&contact.raw) {
                Ok(controlled) => controlled,
                Err(_) => {
                    // Controls this build can't read (an unknown field ID or
                    // a malformed list) leave it unknown which fields they
                    // cover, so none of this record is applied. Its uncertain
                    // state stays marked above; an exact lookup supplies the
                    // contact's current values in the background instead of
                    // holding the batch. A group still gets its refresh.
                    if contact.username.ends_with("@chatroom") {
                        self.queue_incoming_group(account, &contact, receipt, origin)?;
                    }
                    return self.acknowledge_contact_with_lookup(
                        account,
                        command,
                        receipt,
                        origin,
                        &contact.username,
                        "contact_update_control_unreadable",
                    );
                }
            };
            let mute = super::metadata::contact_mute_patch(&contact)?;
            let pin = super::metadata::contact_pin_patch(&contact)?;
            let wire = wechat_protocol::protobuf::decode(&contact.raw)?;
            let partial_mask = match wechat_protocol::protobuf::optional(&wire, 7)? {
                Some(wechat_protocol::protobuf::Value::Varint(n)) => *n != u64::from(u32::MAX),
                None => false,
                _ => true,
            };
            if self.store.runtime(account, &fields_applied)?.is_none() {
                let patch = self.upstream.contact_patch(&contact)?;
                // The business-account writer needs a contact type of 0 to 4
                // (from this record, else the saved row). Without one it
                // refuses on every retry, so skip the record, with its raw
                // bytes kept, before anything of it is written. The verify
                // bit it also needs is the one that made this a business
                // record. Any other refusal still blocks.
                if crate::business_contacts::business_contact_patch(&contact)?.is_some()
                    && !self.business_contact_type_known(account, &contact.username, &patch)?
                {
                    let mut blocked = command_blocker(command);
                    blocked.classification = "contact_update";
                    blocked.reason = "business_contact_unwritable";
                    return self
                        .skip_unsupported_command(account, command, receipt, origin, &blocked);
                }
                let pin_phase = self.store.runtime(account, &pin_applied)?;
                let mut applied_pin = pin.is_some() && pin_phase.is_some();
                let mut pin_changed = pin.is_some() && pin_phase.as_deref() == Some(b"changed");
                if let Some(pinned) = pin {
                    if !applied_pin {
                        if let Some(projection) = wechat_profile::apply_contact_pin_patch(
                            &location,
                            &keys,
                            &contact.username,
                            pinned,
                            false,
                            self.contact_pin_time(account, receipt, None)?,
                            &options,
                        )? {
                            pin_changed = projection.changed;
                            self.store.put_runtime(
                                account,
                                &pin_applied,
                                if pin_changed {
                                    b"changed"
                                } else {
                                    b"unchanged"
                                },
                            )?;
                            applied_pin = true;
                        }
                    }
                }
                if let Some(business) = crate::business_contacts::business_contact_patch(&contact)?
                {
                    wechat_profile::apply_contact_business_patch(
                        &location, &keys, &patch, &business, &options,
                    )?;
                } else {
                    wechat_profile::apply_contact_patch(&location, &keys, &patch, &options)?;
                }
                let mut applied_mute = false;
                if let Some(muted) = mute {
                    if self.store.runtime(account, &mute_applied)?.is_none()
                        && wechat_profile::apply_contact_mute_patch(
                            &location,
                            &keys,
                            &contact.username,
                            muted,
                            &options,
                        )?
                        .is_some()
                    {
                        // This receipt records application, not a second copy
                        // of the preference. Legacy pending contact phases must
                        // never replay an old mute over a later refresh.
                        self.store.put_runtime(account, &mute_applied, b"1")?;
                        applied_mute = true;
                    }
                }
                self.settle_contact_privacy_projection(account, &contact, &patch, receipt)?;
                let member = match patch.fields.get("flag") {
                    Some(SqlValue::Integer(value)) => value.parse::<u64>().ok().map(|v| v & 1 != 0),
                    _ => None,
                };
                if let Some(member) = member {
                    self.settle_contact_relationship(account, &contact.username, member, receipt)?;
                }
                self.settle_contact_notifications(
                    account,
                    &contact,
                    &patch,
                    applied_mute,
                    receipt,
                )?;
                self.settle_contact_pinning(account, &contact, &patch, applied_pin, receipt)?;
                if pin_changed {
                    self.store.append_event_once(
                        account,
                        &format!("contact-pin-event:{receipt}"),
                        "thread.updated",
                        &json!({"threadId":contact.username,"pinned":pin,"source":"remote_sync","origin":origin}),
                    )?;
                }
                if contact.username.ends_with("@chatroom") {
                    // Explicit native contact metadata establishes catalog presence.
                    // Missing owner/roster fields remain NULL/preserved; a group seen
                    // only in an AddMsg does not create this catalog row.
                    wechat_profile::apply_group_patch(
                        &location,
                        &keys,
                        &wechat_profile::GroupProjection {
                            username: contact.username.clone(),
                            fields: RawFields::new(),
                            detail_fields: None,
                            members: vec![],
                            complete_roster: false,
                        },
                        &options,
                    )?;
                }
                self.store.append_event_once(
                    account,
                    &format!("contact:{receipt}"),
                    "contacts.updated",
                    &json!({"contactId":contact.username,"origin":origin}),
                )?;
                if contact.username.ends_with("@chatroom") {
                    self.mark_group_revision(account, &contact.username, receipt)?;
                    self.store.append_event_once(account,&format!("group-fields:{receipt}"),"group.updated",&json!({"groupId":contact.username,"origin":origin,"source":"remote_sync","profileProjection":"partial"}))?;
                }
                self.store.put_runtime(account, &fields_applied, b"1")?;
            }
            // A queued group refresh writes the group's details by itself
            // when it succeeds (`refresh_incoming_groups`); this command
            // doesn't wait for it, and a refresh that gave up doesn't hold it.
            if contact.username.ends_with("@chatroom") {
                self.queue_incoming_group(account, &contact, receipt, origin)?;
            }
            let known_partial_mask = match wechat_protocol::protobuf::optional(&wire, 7)? {
                Some(wechat_protocol::protobuf::Value::Varint(0x200)) => {
                    mute.is_some() && self.store.runtime(account, &mute_applied)?.is_some()
                }
                Some(wechat_protocol::protobuf::Value::Varint(0x800)) => {
                    pin.is_some() && self.store.runtime(account, &pin_applied)?.is_some()
                }
                Some(wechat_protocol::protobuf::Value::Varint(0xa00)) => {
                    mute.is_some()
                        && pin.is_some()
                        && self.store.runtime(account, &mute_applied)?.is_some()
                        && self.store.runtime(account, &pin_applied)?.is_some()
                }
                _ => false,
            };
            let unresolved_mask = partial_mask && !known_partial_mask;
            if !controlled.is_empty() || unresolved_mask {
                // Its other fields are saved above. Controlled fields, or an
                // unresolved partial mask, aren't applied: the official client
                // orders them against a stored field version agent-wechat
                // doesn't map yet. An exact lookup refreshes the record in the
                // background (a controlled remark included) instead of holding
                // this batch; a controlled flag keeps its saved value.
                // Uncertain notification and pin state stays marked
                // unresolved, keeping notifications suppressed, until a newer
                // known update settles it.
                self.queue_remark_refresh(account, &contact.username, receipt)?;
            }
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(());
        }
        let message = parsed.context("missing_parsed_message")?;
        let (sender, body) = envelope(&message)?;
        identity(&sender)?;
        let sid = message
            .server_message_id
            .as_deref()
            .context("missing_message_server_identity")?;
        let recall = self.store.recall_marker(account, &message.peer, sid)?;
        if let Some(marker) = recall
            .as_ref()
            .filter(|marker| !marker.awaits_sync_command())
        {
            if wechat_profile::find_projected_message(
                &location,
                &keys,
                &message.peer,
                sid,
                &options,
            )?
            .is_some()
            {
                self.project_recall_marker(account, marker, receipt)?;
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(());
            }
        }
        let incoming_voice = if message.message_type == 34 {
            std::str::from_utf8(&message.content)
                .ok()
                .and_then(|text| crate::media::voice::parse_voice_xml(text, Some(&message.peer)))
        } else {
            None
        };
        let planned_sort = match wechat_profile::choose_message_sort_sequence(
            &location,
            &keys,
            &message.peer,
            sid,
            message.created_at as i64,
            &options,
        ) {
            Ok(sort) => sort,
            // The profile already holds this server message, saved with a
            // different time. Allow streaming voice updates (endflag=0 -> 1)
            // and their crash-recovery or duplicate replays through; otherwise
            // finish without holding the batch while keeping its raw bytes.
            Err(wechat_profile::ProfileError::InvalidMetadata) => {
                let Some(existing_id) = wechat_profile::find_projected_message(
                    &location,
                    &keys,
                    &message.peer,
                    sid,
                    &options,
                )?
                else {
                    return Err(wechat_profile::ProfileError::InvalidMetadata.into());
                };
                let expected_text = std::str::from_utf8(&message.content).ok();
                let voice_update_candidate = message.message_type == 34
                    && incoming_voice.is_some()
                    && self
                        .profile_reader(account)
                        .and_then(|reader| {
                            reader
                                .message(&existing_id, Some(&state.own_username))
                                .map_err(anyhow::Error::from)
                        })
                        .is_ok_and(|stored| {
                            if stored.message_type != 34
                                || stored.sender.as_deref().is_some_and(|s| s != sender)
                            {
                                return false;
                            }
                            let stored_streaming = stored
                                .content
                                .text
                                .as_deref()
                                .and_then(|t| {
                                    crate::media::voice::parse_voice_xml(t, Some(&message.peer))
                                })
                                .is_some_and(|v| v.end_flag == Some(0));
                            let incoming_streaming = incoming_voice
                                .as_ref()
                                .is_some_and(|v| v.end_flag == Some(0));
                            let same_finalized = !stored_streaming
                                && !incoming_streaming
                                && expected_text.is_some()
                                && stored.content.text.as_deref() == expected_text;
                            stored_streaming || incoming_streaming || same_finalized
                        });
                if voice_update_candidate {
                    0
                } else {
                    let blocked = ProjectionBlocked {
                        command_id: command.id,
                        message_type: Some(message.message_type),
                        classification: "message",
                        operation_ids: vec![],
                        system_kind: None,
                        peer_kind: None,
                        reason: "message_already_in_profile",
                    };
                    return self
                        .skip_unsupported_command(account, command, receipt, origin, &blocked);
                }
            }
            Err(error) => return Err(error.into()),
        };
        let (stored_fields, summary) = fields(&message, body, planned_sort)?;
        // Minimal cached identities do not manufacture friendship flags, owner,
        // nickname, membership or a contact/group catalog entry from remote names.
        for name in [&message.peer, &sender, &message.from, &message.to] {
            identity(name)?;
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.clone(),
                    fields: RawFields::new(),
                },
                &options,
            )?;
        }
        let existing =
            wechat_profile::find_projected_message(&location, &keys, &message.peer, sid, &options)?;
        let own_phase = format!("{receipt}:message-started");
        let started = self.store.runtime(account, &own_phase)?.is_some();
        let voice_phase = format!("{receipt}:voice-updated");
        let voice_updated_by_intent = self.store.runtime(account, &voice_phase)?.is_some();
        let expected_local_type = match stored_fields.get("local_type") {
            Some(SqlValue::Integer(n)) => n.clone(),
            _ => bail!("invalid_stored_message_type"),
        };
        let incoming_big_xml =
            message.message_type == 49 && expected_local_type == ((40u64 << 32) | 49).to_string();
        let mut already_expanded = false;
        let mut voice_stream_updated = false;
        let mut voice_stream_replay = false;
        let mut already_finalized_voice = false;
        let (source, created_by_intent) = if let Some(id) = existing {
            let stored = self
                .profile_reader(account)?
                .message(&id, Some(&state.own_username))?;
            let expected = std::str::from_utf8(&message.content)?;
            already_expanded = if incoming_big_xml && stored.message_type == 49 {
                let stored_subtype = stored
                    .local_type
                    .parse::<u64>()
                    .ok()
                    .map(|v| v >> 32)
                    .unwrap_or(0);
                let stub_inner = std::str::from_utf8(body)
                    .ok()
                    .and_then(super::big_xml::parse_stub)
                    .and_then(|s| s.real_inner_type);
                stored_subtype > 0
                    && stored_subtype != 40
                    && stub_inner.is_none_or(|inner| inner as u64 == stored_subtype)
            } else {
                false
            };
            if stored.sender.as_deref().is_some_and(|s| s != sender) {
                bail!("message_sender_conflict")
            }
            if message.message_type == 34
                && stored.message_type == 34
                && stored.local_type == expected_local_type
                && incoming_voice.is_some()
            {
                let stored_voice = stored.content.text.as_deref().and_then(|text| {
                    crate::media::voice::parse_voice_xml(text, Some(&message.peer))
                });
                let stored_streaming = stored_voice.as_ref().is_some_and(|v| v.end_flag == Some(0));
                let incoming_streaming = incoming_voice
                    .as_ref()
                    .is_some_and(|v| v.end_flag == Some(0));
                if stored_streaming && stored.content.text.as_deref() != Some(expected) {
                    // Persist before mutating `message_0.db` so a crash-recovery replay of
                    // this receipt still queues media download and emits `message.updated`.
                    self.store.put_runtime(account, &voice_phase, b"1")?;
                    wechat_profile::apply_voice_message_update(
                        &location,
                        &keys,
                        &message.peer,
                        sid,
                        expected,
                        &options,
                    )?;
                    voice_stream_updated = true;
                } else if !stored_streaming && incoming_streaming {
                    // Out-of-order replay of a streaming chunk after finalization.
                    already_finalized_voice = true;
                } else if !stored_streaming
                    && !incoming_streaming
                    && stored.content.text.as_deref() == Some(expected)
                {
                    if voice_updated_by_intent {
                        voice_stream_updated = true;
                    } else {
                        voice_stream_replay = true;
                    }
                }
            }
            let semantic_echo_matches = stored.local_type == expected_local_type
                && stored.content.text.as_deref().is_some_and(|existing| {
                    crate::contact_cards::contact_card_echo_matches(
                        i64::from(message.message_type),
                        &message.peer,
                        stored.sender.as_deref(),
                        existing,
                        Some(&sender),
                        expected,
                    ) || (message.message_type == 48
                        && crate::runtime::forwards::location_echo_matches(
                            &message.peer,
                            stored.sender.as_deref(),
                            existing,
                            Some(&sender),
                            expected,
                        ))
                        || (message.message_type == 49
                            && crate::runtime::forwards::app_msg_echo_matches(
                                &message.peer,
                                stored.sender.as_deref(),
                                existing,
                                Some(&sender),
                                expected,
                            ))
                });
            if !voice_stream_updated
                && !already_finalized_voice
                && !voice_stream_replay
                && (stored.create_time != message.created_at as i64
                    || (!already_expanded
                        && !semantic_echo_matches
                        && (stored.content.text.as_deref() != Some(expected)
                            || stored.local_type != expected_local_type)))
            {
                bail!("message_identity_conflict")
            }
            (id, started)
        } else {
            // Persist before the first profile transaction. A retry can distinguish its
            // own interrupted row from an independently imported native observation.
            self.store.put_runtime(account, &own_phase, b"1")?;
            let applied = wechat_profile::apply_message_projection(
                &location,
                &keys,
                &MessageProjection {
                    peer: message.peer.clone(),
                    sender: sender.clone(),
                    from: message.from.clone(),
                    to: message.to.clone(),
                    server_message_id: sid.into(),
                    fields: stored_fields,
                    packed_other_fields: vec![88, 0],
                },
                &options,
            )?;
            (applied.source_id, true)
        };
        if let Some(marker) = recall.as_ref() {
            self.project_recall_marker(account, marker, receipt)?;
            wechat_profile::apply_message_session_projection(
                &location,
                &keys,
                &MessageSessionProjection {
                    source: source.clone(),
                    peer: message.peer.clone(),
                    summary: self.projected_sync_recall_preview(account, marker)?,
                    outgoing: message.outgoing,
                    unread: false,
                    sender: None,
                    sender_display: None,
                    created_by_this_intent: created_by_intent,
                },
                &options,
            )?;
            let id = crate::message_id(&source)?;
            self.store.append_event_once(account,&format!("message:{id}"),"message.committed",&json!({"messageId":id,"threadId":message.peer,"origin":origin,"direction":if message.outgoing{"outgoing"}else{"incoming"}}))?;
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(());
        }
        let voice_cancelled = message.message_type == 34
            && incoming_voice
                .as_ref()
                .is_some_and(|v| v.cancel_flag == Some(1));
        let voice_streaming = message.message_type == 34
            && incoming_voice
                .as_ref()
                .is_some_and(|v| v.end_flag == Some(0) && v.cancel_flag != Some(1));
        let voice_incomplete = voice_streaming || voice_cancelled;
        if message.message_type == 34
            && !voice_incomplete
            && !already_finalized_voice
            && !message.inline_data.is_empty()
        {
            let voice_format = incoming_voice.as_ref().and_then(|v| v.voice_format);
            let advertised = incoming_voice.as_ref().and_then(|v| v.length).unwrap_or(0);
            if crate::media::voice::is_usable_inline_voice(
                &message.inline_data,
                advertised,
                voice_format,
            ) {
                let normalized = crate::media::voice::normalize_encoded_voice(
                    message.inline_data.clone(),
                    voice_format,
                );
                wechat_profile::cache_voice_projection(
                    &location,
                    &keys,
                    &source,
                    &message.peer,
                    &normalized,
                    &options,
                )?;
            }
        }
        if !already_expanded {
            wechat_profile::apply_message_session_projection(
                &location,
                &keys,
                &MessageSessionProjection {
                    source: source.clone(),
                    peer: message.peer.clone(),
                    summary,
                    outgoing: message.outgoing,
                    unread: origin != "profile_import",
                    sender: Some(sender.clone()),
                    sender_display: None,
                    created_by_this_intent: created_by_intent,
                },
                &options,
            )?;
        }
        let id = crate::message_id(&source)?;
        let mut defer_commit = false;
        if incoming_big_xml && !already_expanded && origin != "profile_import" {
            defer_commit =
                self.queue_big_xml_expansion(account, &message, body, &sender, &id, origin)?;
        }
        let streaming_key = streaming_voice_key(&id);
        if voice_streaming && !already_finalized_voice && origin != "profile_import" {
            let now = chrono::Utc::now().timestamp();
            let recent_for_deferral = origin == "live"
                || now.saturating_sub(message.created_at as i64) < STREAMING_VOICE_SETTLE_SECS;
            if recent_for_deferral {
                // Defer `message.committed` for up to STREAMING_VOICE_SETTLE_SECS while
                // waiting for `endflag="1"` (or `cancelflag="1"`). If no final update
                // arrives, `settle_stale_streaming_voices` emits `message.committed`
                // and exposes any pending asset once the bounded window expires.
                if let Some(raw) = self.store.runtime(account, &streaming_key)? {
                    if let Ok(existing) = serde_json::from_slice::<PendingStreamingVoice>(&raw) {
                        if !existing.settled && now < existing.settle_after {
                            defer_commit = true;
                        }
                    }
                } else {
                    let pending = PendingStreamingVoice {
                        message_id: id.clone(),
                        thread_id: message.peer.clone(),
                        origin: origin.to_string(),
                        direction: if message.outgoing {
                            "outgoing".into()
                        } else {
                            "incoming".into()
                        },
                        settle_after: now.saturating_add(STREAMING_VOICE_SETTLE_SECS),
                        settled: false,
                    };
                    self.store.put_runtime(
                        account,
                        &streaming_key,
                        &serde_json::to_vec(&pending)?,
                    )?;
                    defer_commit = true;
                }
            }
        } else if message.message_type == 34 {
            self.store.clear_runtime(account, &streaming_key)?;
        }
        if download_media
            && !defer_commit
            && !voice_cancelled
            && !already_finalized_voice
            && matches!(message.message_type, 3 | 34 | 43 | 47 | 49)
            && origin != "profile_import"
        {
            self.queue_received_media(account, &id)?;
        }
        if !defer_commit {
            self.store.append_event_once(account,&format!("message:{id}"),"message.committed",&json!({"messageId":id,"threadId":message.peer,"origin":origin,"direction":if message.outgoing{"outgoing"}else{"incoming"}}))?;
            if voice_stream_updated {
                let version = crate::media::digest(&message.content);
                self.store.append_event_once(account,&format!("voice-updated:{id}:{version}"),"message.updated",&json!({"messageId":id,"threadId":message.peer,"origin":origin,"direction":if message.outgoing{"outgoing"}else{"incoming"}}))?;
            }
        }
        self.record_payment_message(
            account,
            &message,
            &sender,
            body,
            &state.own_username,
            receipt,
            origin,
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    /// Whether a streaming type-34 voice message (`endflag="0"`) is still inside its
    /// bounded deferral window waiting for a finalized `endflag="1"` update.
    pub(crate) fn streaming_voice_active(&self, account: &str, message_id: &str) -> Result<bool> {
        let Some(raw) = self
            .store
            .runtime(account, &streaming_voice_key(message_id))?
        else {
            return Ok(false);
        };
        let Ok(pending) = serde_json::from_slice::<PendingStreamingVoice>(&raw) else {
            return Ok(false);
        };
        Ok(!pending.settled && chrono::Utc::now().timestamp() < pending.settle_after)
    }

    /// Commit and clear any streaming voice stubs whose bounded wait window expired
    /// without a finalized `endflag="1"` or `cancelflag="1"` update.
    pub(crate) fn settle_stale_streaming_voices(&self, account: &str, now: i64) -> Result<usize> {
        let entries = self
            .store
            .runtime_prefix(account, STREAMING_VOICE_PREFIX, 100)?;
        let mut settled = 0usize;
        for (key, raw) in entries {
            let Ok(mut pending) = serde_json::from_slice::<PendingStreamingVoice>(&raw) else {
                self.store.clear_runtime(account, &key)?;
                continue;
            };
            if now < pending.settle_after {
                continue;
            }
            let Ok(source) = crate::source_message_id(&pending.message_id) else {
                self.store.clear_runtime(account, &key)?;
                continue;
            };
            let Ok(reader) = self.profile_reader_owned(account) else {
                // Keep the marker while the profile cannot be opened so a later
                // sweep retries settlement instead of dropping `message.committed`.
                continue;
            };
            let Ok(own) = self.profile_username(account) else {
                continue;
            };
            let still_voice = match reader.message(&source, own.as_deref()) {
                Ok(msg) => msg.message_type == 34,
                Err(wechat_profile::ProfileError::NotCached) => false,
                Err(_) => continue,
            };
            if still_voice {
                if !pending.settled {
                    pending.settled = true;
                    self.store
                        .put_runtime(account, &key, &serde_json::to_vec(&pending)?)?;
                }
                let _ = self.queue_received_media(account, &pending.message_id);
                self.store.append_event_once(
                    account,
                    &format!("message:{}", pending.message_id),
                    "message.committed",
                    &json!({
                        "messageId": pending.message_id,
                        "threadId": pending.thread_id,
                        "origin": pending.origin,
                        "direction": pending.direction,
                    }),
                )?;
                settled += 1;
            }
            self.store.clear_runtime(account, &key)?;
        }
        Ok(settled)
    }
}

/// Bounded grace window (seconds) to wait for a streaming voice message (`endflag="0"`)
/// to settle with `endflag="1"` or `cancelflag="1"` before announcing it anyway.
const STREAMING_VOICE_SETTLE_SECS: i64 = 90;
const STREAMING_VOICE_PREFIX: &str = "streaming-voice:";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PendingStreamingVoice {
    message_id: String,
    thread_id: String,
    origin: String,
    direction: String,
    settle_after: i64,
    #[serde(default)]
    settled: bool,
}

fn streaming_voice_key(message_id: &str) -> String {
    format!("{STREAMING_VOICE_PREFIX}{message_id}")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_delete_contact_only_proves_absence_in_complete_all_category_snapshot() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("profile");
        let path = root.join("db_storage/contact/contact.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(include_str!(
            "../../wechat-profile/src/layout/contact.db.sql"
        ))
        .unwrap();
        db.execute_batch(
            "INSERT INTO contact(id,username,local_type,delete_flag)VALUES
             (1,'peer-long',1,0),(2,'room@chatroom',2,0),(3,'other',4,0),
             (4,'deleted-peer',1,1),(5,'deleted-room@chatroom',2,1),
             (6,'deleted-other',4,1),(7,'malformed',1,'invalid');",
        )
        .unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        let reader = wechat_profile::ProfileReader::open(
            wechat_profile::ProfileLocation::new(root).unwrap(),
            wechat_profile::KeyFile::empty("profile"),
            wechat_profile::ReadOptions {
                allow_plaintext: true,
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(contact_absent(&reader, "peer").unwrap());
        for name in [
            "peer-long",
            "room@chatroom",
            "other",
            "deleted-peer",
            "deleted-room@chatroom",
            "deleted-other",
            "malformed",
        ] {
            assert!(!contact_absent(&reader, name).unwrap());
        }
        assert_eq!(std::fs::read(path).unwrap(), before);
        use wechat_protocol::protobuf as p;
        let payload = p::message(&[
            p::bytes(1, &p::bytes(1, b"synthetic")),
            p::uint(2, 0),
            p::uint(3, 1),
        ])
        .unwrap();
        assert_eq!(deleted_contact_username(&payload).unwrap(), "synthetic");
        assert!(deleted_contact_username(&p::bytes(1, b"not nested")).is_err());
    }
    #[test]
    fn control_ignored_policy_seals_raw_once_and_never_extends_to_other_commands() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let command = SyncCommand {
            id: 23,
            payload: b"synthetic private opaque control".to_vec(),
        };
        for _ in 0..2 {
            core.retain_ignored_sync_control("one", &command, "receipt", "catchup")
                .unwrap();
        }
        assert_eq!(
            store
                .events("one", 0, 100)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "account.control_observed")
                .count(),
            1
        );
        let raw = store
            .runtime("one", "sync-control:receipt")
            .unwrap()
            .unwrap();
        assert!(!raw
            .windows(command.payload.len())
            .any(|v| v == command.payload));
        assert_eq!(
            *core
                .vault
                .open_record("one", "sync-control:receipt", &raw)
                .unwrap(),
            command.payload
        );
        assert!(core
            .retain_ignored_sync_control(
                "one",
                &SyncCommand {
                    id: 4,
                    payload: vec![]
                },
                "other",
                "catchup"
            )
            .is_err());
        assert!(core
            .retain_ignored_sync_control(
                "one",
                &SyncCommand {
                    id: 23,
                    payload: b"conflicting".to_vec()
                },
                "receipt",
                "catchup"
            )
            .is_err());
    }
    #[test]
    fn control_diagnostics_keep_unknown_commands_blocked_and_never_serialize_payloads() {
        for (id, expected) in [
            (1, "mod_user_info"),
            (4, "delete_contact"),
            (35, "mod_user_image"),
            (44, "user_info_ext"),
            (23, "unknown_native_command"),
            (999, "unknown_native_command"),
        ] {
            let blocked = command_blocker(&SyncCommand {
                id,
                payload: b"secret credential material".to_vec(),
            });
            let error = anyhow::Error::new(blocked).context("projection unavailable");
            let value = projection_blocker(&error).unwrap();
            assert_eq!(value["commandId"], id);
            assert_eq!(value["classification"], expected);
            assert!(!value.to_string().contains("secret"));
        }
    }
    #[test]
    fn control_diagnostics_type51_is_not_a_message_or_read_receipt() {
        let mut message = example();
        message.message_type = 51;
        message.content = b"<msg><op id=\"11\"><name>secret</name><arg>private</arg></op><op id=\"4\"><username>secret-user</username></op></msg>".to_vec();
        let blocked = message_blocker(&message);
        assert_eq!(blocked.operation_ids, vec![11, 4]);
        assert_eq!(blocked.classification, "status_notification");
        assert_eq!(blocked.reason, "unsupported_sync_control");
        let value = serde_json::to_value(blocked).unwrap().to_string();
        assert!(!value.contains("secret") && !value.contains("private"));
        message.content =
            b"<!DOCTYPE msg [<!ENTITY e SYSTEM 'file:///private'>]><msg><op id=\"1\"/></msg>"
                .to_vec();
        assert_eq!(
            message_blocker(&message).reason,
            "invalid_sync_control_metadata"
        );
    }
    #[test]
    fn control_diagnostics_system_configuration_and_revocation_remain_explicit() {
        let mut message = example();
        message.message_type = 10002;
        for (raw, kind) in [
            (
                "<sysmsg type=\"functionmsg\"><private>secret</private></sysmsg>",
                "functionmsg",
            ),
            ("<sysmsg type=\"revokemsg\"/>", "revokemsg"),
            ("<sysmsg type=\"private-secret\"/>", "unknown"),
        ] {
            // An incoming group system message carries its sender envelope.
            message.content = format!("secret-sender:\n{raw}").into_bytes();
            let blocked = message_blocker(&message);
            assert_eq!(blocked.system_kind, Some(kind));
            assert_eq!(blocked.peer_kind, Some("group"));
            assert_eq!(blocked.reason, "unsupported_sync_control");
            assert!(!serde_json::to_string(&blocked).unwrap().contains("secret"));
        }
        // A group message without an envelope is still labeled.
        message.content = b"<sysmsg type=\"dynacfg\"/>".to_vec();
        assert_eq!(message_blocker(&message).system_kind, Some("dynacfg"));
        // A direct system message has no envelope.
        let mut direct = example();
        direct.message_type = 10002;
        direct.from = "weixin".into();
        direct.peer = "weixin".into();
        direct.content = b"<sysmsg type=\"dynacfg\"/>".to_vec();
        let blocked = message_blocker(&direct);
        assert_eq!(
            (blocked.system_kind, blocked.peer_kind),
            (Some("dynacfg"), Some("ordinary"))
        );
    }
    fn example() -> AddMessage {
        AddMessage {
            from: "room@chatroom".into(),
            to: "self".into(),
            peer: "room@chatroom".into(),
            sender_id: None,
            outgoing: false,
            server_message_id: Some("9".into()),
            numbered1: 0,
            message_type: 49,
            content:
                b"member:\n<msg><appmsg><type>6</type><title>synthetic.txt</title></appmsg></msg>"
                    .to_vec(),
            content_text: None,
            numbered6: 0,
            numbered7: 0,
            inline_data: vec![],
            created_at: 100,
            msgsource: Some(b"<msgsource/>".to_vec()),
            opaque11: None,
            numbered13: Some(7),
            server_sequence: Some(7),
            raw: vec![],
        }
    }
    #[test]
    fn group_envelope_and_app_subtype_are_mapped_without_dropping_stored_prefix() {
        let message = example();
        let (sender, body) = envelope(&message).unwrap();
        assert_eq!(sender, "member");
        let (fields, summary) = fields(&message, body, 100000).unwrap();
        assert_eq!(
            fields.get("local_type"),
            Some(&SqlValue::Integer(((6u64 << 32) | 49).to_string()))
        );
        assert_eq!(summary, "synthetic.txt");
        assert_eq!(
            fields.get("download_status"),
            Some(&SqlValue::Integer("0".into()))
        );
    }
    #[test]
    fn malformed_group_or_app_metadata_and_unmapped_sequence_fail() {
        let mut message = example();
        message.content = b"<msg/>".to_vec();
        assert!(envelope(&message).is_err());
        message.content =
            b"member:\n<msg><appmsg><type>6</type><type>5</type></appmsg></msg>".to_vec();
        let (_, body) = envelope(&message).unwrap();
        assert!(fields(&message, body, 100000).is_err());
        let mut message = example();
        message.server_sequence = None;
        let (_, body) = envelope(&message).unwrap();
        assert!(fields(&message, body, 100000).is_err());
    }
}

impl Core {
    /// Local post-ack text insertion. The observed native outgoing row has a
    /// nonzero accepted server ID with server_seq0/status2/origin1; it does not wait
    /// for an absent NewSync echo or manufacture a network field13 sequence.
    pub(crate) fn project_accepted_text(
        &self,
        account: &str,
        destination: &str,
        text: &str,
        created_at: u64,
        server_message_id: &str,
        receipt: &str,
    ) -> Result<wechat_profile::SourceMessageId> {
        self.project_accepted_text_source(
            account,
            destination,
            (text, "<msgsource><alnode><fr>1</fr></alnode></msgsource>"),
            created_at,
            server_message_id,
            receipt,
        )
    }
    pub(crate) fn project_accepted_text_source(
        &self,
        account: &str,
        destination: &str,
        text_source: (&str, &str),
        created_at: u64,
        server_message_id: &str,
        receipt: &str,
    ) -> Result<wechat_profile::SourceMessageId> {
        let (text, source_xml) = text_source;
        identity(destination)?;
        if text.is_empty() || text.len() > 64 * 1024 || source_xml.len() > 256 * 1024 {
            bail!("invalid_accepted_text")
        }
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let state = self.account_state(account)?;
        let time = i64::try_from(created_at)?;
        for name in [&state.own_username, destination] {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.to_string(),
                    fields: RawFields::new(),
                },
                &options,
            )?;
        }
        let source = if let Some(source) = wechat_profile::find_projected_message(
            &location,
            &keys,
            destination,
            server_message_id,
            &options,
        )? {
            let existing = self
                .profile_reader(account)?
                .message(&source, Some(&state.own_username))?;
            if self
                .store
                .recall_marker(account, destination, server_message_id)?
                .is_none()
                && (existing.message_type != 1
                    || existing.sender.as_deref() != Some(&state.own_username)
                    || existing.content.text.as_deref() != Some(text)
                    || (source_xml.contains("<atuserlist>")
                        && crate::mentions(
                            existing.source.text.as_deref(),
                            Some(&state.own_username),
                        ) != crate::mentions(Some(source_xml), Some(&state.own_username))))
            {
                bail!("accepted_message_identity_conflict")
            }
            source
        } else {
            let sort = wechat_profile::choose_message_sort_sequence(
                &location,
                &keys,
                destination,
                server_message_id,
                time,
                &options,
            )?;
            let mut fields = RawFields::new();
            for (k, n) in [
                ("local_type", 1),
                ("sort_seq", sort),
                ("create_time", time),
                ("status", 2),
                ("upload_status", 0),
                ("download_status", 0),
                ("server_seq", 0),
                ("origin_source", 1),
                ("WCDB_CT_message_content", 0),
                ("WCDB_CT_source", 0),
            ] {
                fields.insert(k.into(), SqlValue::Integer(n.to_string()));
            }
            fields.insert("message_content".into(), SqlValue::Text(text.into()));
            fields.insert("source".into(), SqlValue::Text(source_xml.into()));
            fields.insert("compress_content".into(), SqlValue::Text(String::new()));
            wechat_profile::apply_message_projection(
                &location,
                &keys,
                &MessageProjection {
                    peer: destination.into(),
                    sender: state.own_username.clone(),
                    from: state.own_username.clone(),
                    to: destination.into(),
                    server_message_id: server_message_id.into(),
                    fields,
                    packed_other_fields: vec![],
                },
                &options,
            )?
            .source_id
        };
        let recalled = if let Some(marker) =
            self.store
                .recall_marker(account, destination, server_message_id)?
        {
            self.project_recall_marker(account, &marker, receipt)?;
            self.store
                .recall_marker(account, destination, server_message_id)?
        } else {
            None
        };
        wechat_profile::apply_message_session_projection(
            &location,
            &keys,
            &MessageSessionProjection {
                source: source.clone(),
                peer: destination.into(),
                summary: recalled
                    .as_ref()
                    .map(|marker| self.recall_preview(account, marker))
                    .transpose()?
                    .unwrap_or_else(|| text.into()),
                outgoing: true,
                unread: false,
                sender: recalled.is_none().then(|| state.own_username.clone()),
                sender_display: None,
                created_by_this_intent: true,
            },
            &options,
        )?;
        let id = crate::message_id(&source)?;
        self.store.append_event_once(account,&format!("message:{id}"),"message.committed",&json!({"messageId":id,"threadId":destination,"origin":"local_send","direction":"outgoing"}))?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(source)
    }
}

#[cfg(test)]
mod encrypted_roundtrip {
    use super::*;
    use wechat_protocol::protobuf as p;
    pub(super) fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 7,
            own_username: "synthetic_self".into(),
            cookie: vec![1; 15],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: p::message(&[
                p::bytes(1, &p::buffer(b"synthetic-a")),
                p::bytes(2, &p::buffer(b"synthetic-b")),
            ])
            .unwrap(),
            key_info: vec![4; 180],
            database_password: vec![42; 32],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }
    pub(super) fn add(
        kind: u32,
        from: &str,
        to: &str,
        body: &[u8],
        sid: u64,
        time: u32,
    ) -> SyncCommand {
        let inline = if kind == 34 {
            b"\x02#!SILK_V3\x02\x00xy".as_slice()
        } else {
            b"".as_slice()
        };
        SyncCommand {
            id: 5,
            payload: p::message(&[
                p::uint(1, 1),
                p::bytes(2, &p::bytes(1, from.as_bytes())),
                p::bytes(3, &p::bytes(1, to.as_bytes())),
                p::uint(4, kind as u64),
                p::bytes(5, &p::bytes(1, body)),
                p::uint(6, 0),
                p::uint(7, 0),
                p::bytes(8, &p::buffer(inline)),
                p::uint(9, time as u64),
                p::bytes(10, b"<msgsource/>"),
                p::uint(12, sid),
                p::uint(13, 9),
            ])
            .unwrap(),
        }
    }
    /// The replay names the held batch and command. A second replay names them
    /// again, though `projection.blocked` is written only once.
    fn assert_location_batch_reported_held(core: &Core, store: &Store, first: &Value) {
        for result in [first.clone(), core.recover_projection("one").unwrap()] {
            let held = result["heldBatches"].as_array().unwrap();
            assert_eq!(held.len(), 1, "{result}");
            assert_eq!(held[0]["batchId"], "location-upgrade");
            assert_eq!(held[0]["stream"], "message");
            assert_eq!(held[0]["blockedCommandCount"], 1);
            assert_eq!(held[0]["truncated"], false);
            assert_eq!(held[0]["commands"].as_array().unwrap().len(), 1);
            assert_eq!(held[0]["commands"][0]["commandId"], 5);
        }
        let blocked = store.events("one", 0, 100).unwrap();
        let blocked = blocked.iter().filter(|e| e.kind == "projection.blocked");
        assert_eq!(blocked.count(), 1);
    }
    #[test]
    fn retained_locations_recover_into_encrypted_history_and_skip_tracking_controls() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let pin = "<msg><location x='12.5' y='-45.25' scale='15' label='Example address' poiname='Example park' maptype='supplied' poiid='example-poi' cityname='retained-extra'/></msg>";
        let group_pin = format!("member:\n{}", pin.replace("Example address", ""));
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            continuation: false,
            commands: vec![
                add(48, "peer", "synthetic_self", pin.as_bytes(), 42, 100),
                add(
                    48,
                    "room@chatroom",
                    "synthetic_self",
                    group_pin.as_bytes(),
                    43,
                    101,
                ),
                add(
                    49,
                    "peer",
                    "synthetic_self",
                    b"<msg><appmsg><type>17</type><title>Location sharing</title></appmsg></msg>",
                    44,
                    102,
                ),
                add(
                    10002,
                    "peer",
                    "synthetic_self",
                    b"<sysmsg type='trackmsg'><trackmsg><trackroominfo/></trackmsg></sysmsg>",
                    45,
                    103,
                ),
                add(1, "peer", "synthetic_self", b"Later ordinary text", 46, 104),
                add(
                    48,
                    "peer",
                    "synthetic_self",
                    b"<msg><location x='NaN' y='1'/></msg>",
                    47,
                    105,
                ),
            ],
        };
        store
            .stage_sync(
                "one",
                "location-upgrade",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:location-upgrade",
                        &serde_json::to_vec(&batch).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        store.block_sync("one", "location-upgrade").unwrap();
        let before = store.runtime("one", "projected-cursor").unwrap();
        let result = core.recover_projection("one").unwrap();
        // The tracking control is skipped as handled. The malformed location
        // can't be written and still holds the batch.
        assert_eq!(result["projectedCommands"], 5);
        assert_eq!(result["pendingCommands"], 1);
        assert_location_batch_reported_held(&core, &store, &result);
        assert!(store
            .runtime("one", "skipped-control:projected:location-upgrade:3")
            .unwrap()
            .is_some());
        let events = store.events("one", 0, 100).unwrap();
        let committed: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "message.committed")
            .collect();
        assert_eq!(committed.len(), 4);
        let ids: Vec<_> = committed
            .iter()
            .map(|e| e.data["messageId"].as_str().unwrap().to_owned())
            .collect();
        for (index, id) in ids.iter().take(2).enumerate() {
            let value = core.message("one", id).unwrap();
            assert_eq!(value["type"], 48);
            assert_eq!(value["location"]["latitude"], 12.5);
            assert_eq!(value["location"]["mapType"], "supplied");
            assert_eq!(value["location"]["coordinateSystem"], "unknown");
            assert!(!value["body"].as_str().unwrap().contains("<msg>"));
            let raw = core
                .profile_reader("one")
                .unwrap()
                .message(
                    &crate::source_message_id(id).unwrap(),
                    Some("synthetic_self"),
                )
                .unwrap();
            assert_eq!(
                raw.content.text.as_deref(),
                Some(if index == 0 { pin } else { &group_pin })
            );
        }
        assert_eq!(
            core.message("one", &ids[2]).unwrap()["body"],
            "[Location sharing notice]\nLocation sharing"
        );
        assert_eq!(
            core.message("one", &ids[3]).unwrap()["body"],
            "Later ordinary text"
        );
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            0
        );
        assert_eq!(
            store
                .events("one", 0, 100)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            4
        );
        assert!(store.pending_cursor_projection("one").unwrap());
        assert_eq!(store.runtime("one", "projected-cursor").unwrap(), before);
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store, None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        assert_eq!(
            core.message("one", &ids[0]).unwrap()["location"]["name"],
            "Example park"
        );
    }
    #[test]
    #[expect(clippy::too_many_lines)]
    fn supported_status_controls_recover_blocked_batch_without_session_mutation() {
        use base64::Engine;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let key_file: Value = serde_json::from_slice(
            &std::fs::read(store.keys_file("one").unwrap().unwrap()).unwrap(),
        )
        .unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(
                key_file["databases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|key| key["relativePath"] == "session/session.db")
                    .unwrap()["rawPageKeyBase64"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
        let (location, _) = core.profile_location_keys("one").unwrap();
        let sessions =
            rusqlite::Connection::open(location.root().join("db_storage/session/session.db"))
                .unwrap();
        sessions.execute_batch(&format!("PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;")).unwrap();
        sessions.execute_batch("INSERT INTO Name2Id(rowid,user_name)VALUES(1,'peer'),(2,'synthetic_self');
            INSERT INTO SessionTable(username,unread_count,is_hidden,last_timestamp,last_clear_unread_timestamp,draft)VALUES('peer',3,0,120,50,'preserved draft'),('synthetic_self',3,0,120,50,'preserved draft');
            INSERT INTO SessionUnreadListTable_1(username_id,server_id,local_id,create_time)VALUES(1,9,1,95),(2,10,2,95);").unwrap();
        let control = add(
            51,
            "synthetic_self",
            "synthetic_self",
            br#"<msg><op id="11"><name>HandOffMaster</name><arg><handofflist availablecount="1000" devicevirtualid="synthetic-device" networkstatus="wifi" opcode="4" seq="7"/></arg></op></msg>"#,
            900,
            100,
        );
        let packages = add(
            51,
            "synthetic_self",
            "peer",
            br#"<msg><op id="23"><name>packagesUpdated</name><arg><![CDATA[{"op":"newPackage","packageId":1}]]></arg></op></msg>"#,
            901,
            100,
        );
        let new_controls = vec![
            add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="3"><username>synthetic_self</username></op></msg>"#, 902, 100),
            add(51, "synthetic_self", "peer", br#"<msg><op id="15"><name>lastMessage</name><arg>{"messageSvrId":"0","MsgCreateTime":"0"}</arg></op></msg>"#, 903, 100),
            add(51, "synthetic_self", "peer", br#"<msg><op id="16"><name>lastMessage</name><arg>{"messageSvrId":"99","MsgCreateTime":"1700000000123"}</arg></op></msg>"#, 904, 100),
            add(10002, "weixin", "synthetic_self", br#"<sysmsg type="ClientCheckGetExtInfo"><ClientCheckGetExtInfo><ReportContext>private-check</ReportContext><Basic>1</Basic><Cellular>0</Cellular></ClientCheckGetExtInfo></sysmsg>"#, 905, 100),
            add(10002, "synthetic_self", "synthetic_self", br#"<appmsg appid="" sdkver="0"><type>35</type><msgcontent>private-card</msgcontent></appmsg>"#, 906, 100),
            add(10002, "synthetic_self", "room@chatroom", br#"<sysmsg type="mmchatroombarannouncememt"><mmchatroombarannouncememt><content>private-bar</content><xmlcontent>private-xml</xmlcontent><announcement_id>123</announcement_id></mmchatroombarannouncememt></sysmsg>"#, 907, 100),
            add(10002, "weixin", "synthetic_self", br#"<sysmsg type="WeChatOut"><WeChatOut><TabRD>0</TabRD><TabWording/><ActivityInfo><Title/><Desc/></ActivityInfo><IsNeedPush>1</IsNeedPush></WeChatOut></sysmsg>"#, 908, 100),
            add(10002, "weixin", "synthetic_self", br#"<sysmsg type="UpdateWxaUsageListNotify"><UpdateWxaUsageListNotify><Type>1</Type><DeleteCount>0</DeleteCount><DeleteList><DeleteAppInfo><UserName/><AppID/><AppType>0</AppType></DeleteAppInfo></DeleteList></UpdateWxaUsageListNotify></sysmsg>"#, 909, 100),
            add(51, "synthetic_self", "peer", br#"<msg><op id="9"><name>deleteMessages</name><arg>0</arg></op></msg>"#, 910, 100),
        ];
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands: [control.clone(), packages.clone()]
                .into_iter()
                .chain(new_controls.clone())
                .collect(),
            continuation: false,
        };
        let receipt = "projected:empty-handoff:0";
        store
            .stage_sync(
                "one",
                "empty-handoff",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:empty-handoff",
                        &serde_json::to_vec(&batch).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        // An upgrade must be able to finish an original batch that the older
        // implementation retained, without deleting or replacing its bytes.
        store.block_sync("one", "empty-handoff").unwrap();
        store.append_event_once("one", &format!("control-observed:{receipt}"), "account.control_observed", &json!({"control":{"commandId":5,"messageType":51,"operationIds":[11]},"projection":"blocked"})).unwrap();
        assert!(store.pending_cursor_projection("one").unwrap());
        let result = core.recover_projection("one").unwrap();
        assert_eq!(result["projectedCommands"], 11);
        assert_eq!(result["pendingCommands"], 0);
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        assert!(!store.pending_cursor_projection("one").unwrap());
        for (index, command) in batch.commands.iter().enumerate() {
            let receipt = format!("projected:empty-handoff:{index}");
            assert!(store.runtime("one", &receipt).unwrap().is_some());
            let key = format!("sync-control:{receipt}");
            let sealed = store.runtime("one", &key).unwrap().unwrap();
            assert_eq!(
                *core.vault.open_record("one", &key, &sealed).unwrap(),
                command.payload
            );
            assert!(!sealed
                .windows(b"HandOffMaster".len())
                .any(|bytes| bytes == b"HandOffMaster"));
            assert!(!sealed
                .windows(b"packageId".len())
                .any(|bytes| bytes == b"packageId"));
        }
        for peer in ["peer", "synthetic_self"] {
            let row = sessions.query_row("SELECT unread_count,is_hidden,last_timestamp,last_clear_unread_timestamp,draft FROM SessionTable WHERE username=?1", [peer], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,String>(4)?))).unwrap();
            assert_eq!(row, (3, 0, 120, 50, "preserved draft".into()));
        }
        assert_eq!(
            sessions
                .query_row("SELECT COUNT(*) FROM SessionUnreadListTable_1", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            2
        );
        drop(sessions);
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            0
        );
        // Replaying the command itself cannot duplicate its event or introduce
        // a profile effect, even outside the batch's normal receipt fast path.
        core.apply_sync_command("one", &control, receipt, "catchup")
            .unwrap();
        core.apply_sync_command("one", &packages, "projected:empty-handoff:1", "catchup")
            .unwrap();
        for (index, command) in new_controls.iter().enumerate() {
            core.apply_sync_command(
                "one",
                command,
                &format!("projected:empty-handoff:{}", index + 2),
                "catchup",
            )
            .unwrap();
        }
        let events = store.events("one", 0, 100).unwrap();
        let observed: Vec<_> = events
            .iter()
            .filter(|event| {
                event.kind == "account.control_observed"
                    && event.data["projection"] == "no_local_effect"
            })
            .collect();
        assert_eq!(observed.len(), 11);
        assert_eq!(observed[0].data["operationIds"], json!([11]));
        assert_eq!(
            observed[0].data["classification"],
            "empty_handoff_master_list"
        );
        assert_eq!(observed[1].data["operationIds"], json!([23]));
        assert_eq!(
            observed[8].data["classification"],
            "wechat_out_without_handler"
        );
        assert_eq!(
            observed[9].data["classification"],
            "update_wxa_usage_list_without_handler"
        );
        assert_eq!(
            observed[10].data["classification"],
            "delete_messages_without_handler"
        );
        assert_eq!(observed[10].data["operationIds"], json!([9]));
        for event in observed {
            let value = event.data.to_string();
            assert!(
                !value.contains("synthetic_self")
                    && !value.contains("packageId")
                    && !value.contains("synthetic-device")
                    && !value.contains("private-")
                    && !value.contains("<arg")
            );
        }
        assert!(!events.iter().any(|event| matches!(
            event.kind.as_str(),
            "message.committed" | "thread.read-state"
        )));
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "sync.committed")
                .count(),
            1
        );
        let conflicting = add(
            51,
            "synthetic_self",
            "synthetic_self",
            br#"<msg><op id="11"><name>HandOffMaster</name><arg/></op></msg>"#,
            901,
            100,
        );
        assert!(core
            .apply_sync_command("one", &conflicting, receipt, "catchup")
            .unwrap_err()
            .to_string()
            .contains("sync_control_receipt_conflict"));
    }

    #[test]
    fn unsupported_controls_are_skipped_with_raw_bytes_kept_and_release_the_cursor() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands: vec![
                add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="11"><name>HandOffMaster</name><arg><handofflist availablecount="1000" devicevirtualid="synthetic-device" networkstatus="wifi" opcode="4" seq="7"/></arg></op></msg>"#, 900, 100),
                add(51, "synthetic_self", "peer", br#"<msg><op id="23"><name>packagesUpdated</name><arg>{"op":"newPackage","packageId":1}</arg></op></msg>"#, 905, 100),
                add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="2"><name>unknown</name><arg/></op></msg>"#, 901, 100),
                add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="11"><name>HandOffMaster</name><arg><handofflist availablecount="1000" devicevirtualid="synthetic-device" networkstatus="wifi" opcode="4" seq="7"><handoffitem/></handofflist></arg></op></msg>"#, 902, 100),
                add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="11"><name>HandOffMaster</name><arg><handofflist availablecount="1000" devicevirtualid="synthetic-device" networkstatus="wifi" opcode="5" seq="7"/></arg></op></msg>"#, 908, 100),
                add(51, "synthetic_self", "synthetic_self", br#"<msg><op id="11"><name>HandOffMaster</name><arg><handofflist availablecount="1000" devicevirtualid="synthetic-device" networkstatus="wifi" opcode="4" seq="7" currenthandoffcount="0"/></arg></op></msg>"#, 909, 100),
                // No handler for 23, whatever its contents.
                add(51, "synthetic_self", "peer", br#"<msg><op id="23"><name>packagesUpdated</name><arg>{"op":"update","packageId":1}</arg></op></msg>"#, 903, 100),
                // Opcode 5 has a handler, so this isn't a no-effect control; it
                // is skipped as handled instead.
                add(51, "synthetic_self", "peer", br#"<msg><op id="24"/><op id="5"/></msg>"#, 911, 100),
                add(10002, "peer", "synthetic_self", br#"<sysmsg type="dynacfg"/>"#, 904, 100),
                add(10002, "peer", "synthetic_self", br#"<sysmsg type="functionmsg"><private>sensitive-function-data</private></sysmsg>"#, 906, 100),
                add(10002, "peer", "synthetic_self", b"\xff\xfe", 907, 100),
                add(10002, "synthetic_self", "synthetic_self", br#"<appmsg appid="" sdkver="0"><type>35</type></appmsg>"#, 910, 100),
                add(1, "peer", "synthetic_self", b"First retained message", 77, 101),
            ],
            continuation: false,
        };
        let result = core
            .commit_sync_batch("one", batch.clone(), "fixture", "fixture")
            .unwrap();
        // 4 no-effect controls, 8 skipped as handled, 1 message.
        assert_eq!(result["projection"]["projectedCommands"], 13);
        assert_eq!(result["projection"]["pendingCommands"], 0);
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        let receipts: Vec<String> = store
            .runtime_prefix("one", "skipped-control:", 100)
            .unwrap()
            .into_iter()
            .map(|(key, _)| key["skipped-control:".len()..].to_owned())
            .collect();
        let mut skipped: Vec<usize> = receipts
            .iter()
            .map(|receipt| receipt.rsplit_once(':').unwrap().1.parse().unwrap())
            .collect();
        skipped.sort();
        assert_eq!(skipped, [2, 3, 4, 5, 7, 8, 9, 10]);
        for receipt in &receipts {
            let index: usize = receipt.rsplit_once(':').unwrap().1.parse().unwrap();
            // The raw command stays sealed, so a later version could apply it.
            let key = format!("sync-control:{receipt}");
            let sealed = store.runtime("one", &key).unwrap().unwrap();
            assert_eq!(
                *core.vault.open_record("one", &key, &sealed).unwrap(),
                batch.commands[index].payload
            );
            assert!(store.runtime("one", receipt).unwrap().is_some());
        }
        let usage = store.storage_usage("one").unwrap();
        assert_eq!(
            usage
                .skipped_controls
                .iter()
                .map(|form| form.commands)
                .sum::<i64>(),
            8
        );
        assert!(usage.skipped_controls.iter().all(|form| form.batches == 1));
        assert!(usage.blocked_controls.is_empty());
        let later = wechat_protocol::wire::SyncBatch {
            commands: vec![add(
                1,
                "peer",
                "synthetic_self",
                b"Later retained message",
                78,
                102,
            )],
            ..batch
        };
        let result = core
            .commit_sync_batch("one", later, "fixture", "fixture")
            .unwrap();
        assert_eq!(result["projection"]["projectedCommands"], 1);
        assert_eq!(result["projection"]["pendingCommands"], 0);
        assert_eq!(
            core.recover_projection("one").unwrap()["pendingCommands"],
            0
        );
        let events = store.events("one", 0, 100).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "message.committed")
                .count(),
            2
        );
        let observed = |projection: &str| {
            events
                .iter()
                .filter(|event| {
                    event.kind == "account.control_observed"
                        && event.data["projection"] == projection
                })
                .count()
        };
        assert_eq!(observed("no_local_effect"), 4);
        assert_eq!(observed("skipped"), 8);
        assert_eq!(observed("blocked"), 0);
        assert!(!events
            .iter()
            .any(|event| event.kind == "projection.blocked"));
        // Labels only: never a control's contents.
        assert!(!serde_json::to_string(&events)
            .unwrap()
            .contains("sensitive-function-data"));
        assert!(!serde_json::to_string(&usage)
            .unwrap()
            .contains("sensitive-function-data"));
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn reordered_unread_columns_recover_message_only_commit_and_exact_read_once() {
        use base64::Engine;
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let state = state();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state, None).unwrap();
        core.ensure_managed_profile("one", &state).unwrap();
        let keys_path = store.keys_file("one").unwrap().unwrap();
        let key_file: Value = serde_json::from_slice(&std::fs::read(keys_path).unwrap()).unwrap();
        let key = key_file["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|key| key["relativePath"] == "session/session.db")
            .unwrap()["rawPageKeyBase64"]
            .as_str()
            .unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(key)
            .unwrap();
        let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
        let (location, _) = core.profile_location_keys("one").unwrap();
        let sessions =
            rusqlite::Connection::open(location.root().join("db_storage/session/session.db"))
                .unwrap();
        sessions
            .execute_batch(&format!(
                "PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;"
            ))
            .unwrap();
        sessions.execute_batch("DROP TABLE SessionUnreadListTable_1;
            CREATE TABLE SessionUnreadListTable_1(username_id INTEGER,server_id INTEGER,create_time INTEGER,local_id INTEGER,CONSTRAINT _NameId_ServerId PRIMARY KEY(username_id,server_id));
            CREATE INDEX SessionUnreadListTable_1_NameId_CreateTime ON SessionUnreadListTable_1(username_id ASC,create_time ASC);
            CREATE INDEX unsupported_fixture_index ON SessionUnreadListTable_1(local_id);
            INSERT INTO SessionTable(username,unread_count,unread_first_msg_srv_id,draft,last_timestamp,last_clear_unread_timestamp)VALUES('peer',5,99,'preserved draft',50,0);").unwrap();
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands: vec![add(1, "peer", "synthetic_self", b"Synthetic ping", 77, 100)],
            continuation: false,
        };
        let raw = serde_json::to_vec(&batch).unwrap();
        store
            .stage_sync(
                "one",
                "unread-order",
                &core.vault.seal("one", "apply:unread-order", &raw).unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        store
            .put_runtime("one", "apply-origin:unread-order", b"live")
            .unwrap();
        assert_eq!(
            core.recover_projection("one").unwrap()["pendingCommands"],
            1
        );
        assert_eq!(
            core.messages("one", "peer", None, None).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!store
            .events("one", 0, 100)
            .unwrap()
            .iter()
            .any(|event| event.kind == "message.committed"));
        sessions
            .execute_batch("DROP INDEX unsupported_fixture_index")
            .unwrap();
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            1
        );
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            0
        );
        let events = store.events("one", 0, 100).unwrap();
        let committed: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "message.committed")
            .collect();
        assert_eq!(committed.len(), 1);
        assert_eq!(committed[0].data["origin"], "live");
        assert_eq!(
            sessions
                .query_row(
                    "SELECT unread_count FROM SessionTable WHERE username='peer'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            6
        );
        let threads = core.threads("one", &Default::default()).unwrap();
        let version = threads["items"][0]["readStateVersion"].as_str().unwrap();
        let id = committed[0].data["messageId"].as_str().unwrap().to_string();
        core.mark_read_set("one", "peer", vec![id], version)
            .await
            .unwrap();
        let kept: (i64, String) = sessions
            .query_row(
                "SELECT unread_count,draft FROM SessionTable WHERE username='peer'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, (5, "preserved draft".into()));
        assert_eq!(
            sessions
                .query_row("SELECT count(*) FROM SessionUnreadListTable_1", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            0
        );
        // Finish a whole-thread profile commit whose sidecar completion was
        // interrupted. Recovery must remain local and reconcile stale counters.
        let threads = core.threads("one", &Default::default()).unwrap();
        let expected = threads["items"][0]["readStateVersion"].as_str().unwrap();
        let intent = json!({"threadReadTime":100,"expectedVersion":expected});
        store
            .begin_read(
                "one",
                "peer",
                &store.read_version("one", "peer").unwrap(),
                &intent,
            )
            .unwrap();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let options = core
            .write_options("one", "interrupted-thread-read")
            .unwrap();
        wechat_profile::mark_read_thread(&location, &keys, "peer", 100, &options).unwrap();
        assert_eq!(store.pending_reads("one").unwrap(), 1);
        assert_eq!(core.recover_read_projections("one").await.unwrap(), 1);
        assert_eq!(store.pending_reads("one").unwrap(), 0);
        assert_eq!(
            sessions
                .query_row(
                    "SELECT unread_count FROM SessionTable WHERE username='peer'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        let control = add(51, "synthetic_self", "peer", br#"<msg><op id="1"><username>peer</username><name>lastMessage</name><arg><![CDATA[{"messageSvrId":"77","MsgCreateTime":"100"}]]></arg></op></msg>"#, 900, 101);
        for _ in 0..2 {
            core.apply_sync_command("one", &control, "remote-read-fixture", "live")
                .unwrap();
        }
        assert_eq!(
            sessions
                .query_row(
                    "SELECT last_clear_unread_timestamp FROM SessionTable WHERE username='peer'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            101
        );
        let events = store.events("one", 0, 100).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "message.committed")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "thread.read-state"
                    && event.data["origin"] == "remote_read")
                .count(),
            1
        );
    }
    #[test]
    fn exit_control_applies_its_unread_clear_once_then_is_skipped_as_handled() {
        partial_read_fixture(5, "peer", "partial-thread-exit-read", "remote_exit_read");
    }

    #[test]
    fn entry_control_partial_read_is_guarded_once_for_direct_and_group_sessions() {
        for peer in ["peer", "room@chatroom"] {
            partial_read_fixture(2, peer, "partial-thread-entry-read", "remote_entry_read");
        }
    }

    #[test]
    fn old_blocked_batches_keep_only_unapplied_commands_and_still_finish() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        // An earlier version left session exit blocking; the other two were
        // applied.
        let exit = add(51, "synthetic_self", "peer",
            b"<msg><op id=\"5\"><username>peer</username><name>lastMessage</name><arg><![CDATA[{\"messageSvrId\":\"9\",\"MsgCreateTime\":\"1700000000123\"}]]></arg></op></msg>",
            801, 100);
        let applied = add(
            1,
            "peer",
            "synthetic_self",
            b"already applied text",
            800,
            100,
        );
        let contact = SyncCommand {
            id: 2,
            payload: b"contact record bytes".to_vec(),
        };
        let commands = vec![applied.clone(), contact.clone(), exit.clone()];
        let stage = |id: &str, commands: Vec<SyncCommand>| {
            let batch = wechat_protocol::wire::SyncBatch {
                code: 0,
                flags: 0,
                cursor: p::uint(1, 0),
                commands,
                continuation: false,
            };
            let sealed = core
                .vault
                .seal(
                    "one",
                    &format!("apply:{id}"),
                    &serde_json::to_vec(&batch).unwrap(),
                )
                .unwrap();
            let cursor = core
                .vault
                .seal("one", "received-cursor", &batch.cursor)
                .unwrap();
            store.stage_sync("one", id, &sealed, &cursor).unwrap();
        };
        let block = |id: &str| {
            for index in 0..2 {
                store
                    .put_runtime("one", &format!("projected:{id}:{index}"), b"1")
                    .unwrap();
            }
            store.block_sync("one", id).unwrap();
        };
        stage("old-blocked", commands.clone());
        block("old-blocked");
        for index in 0..wechat_store::RECENT_MESSAGE_BATCHES {
            let id = format!("newer-{index:03}");
            stage(&id, vec![]);
            store.finish_sync("one", &id).unwrap();
        }
        stage("recent-blocked", commands.clone());
        block("recent-blocked");
        let open = |id: &str| -> wechat_protocol::wire::SyncBatch {
            let (_, sealed) = store.retained_sync_batch("one", id).unwrap().unwrap();
            serde_json::from_slice(
                &core
                    .vault
                    .open_record("one", &format!("apply:{id}"), &sealed)
                    .unwrap(),
            )
            .unwrap()
        };
        let payloads = |batch: &wechat_protocol::wire::SyncBatch| {
            batch
                .commands
                .iter()
                .map(|command| (command.id, command.payload.clone()))
                .collect::<Vec<_>>()
        };
        let original = payloads(&open("recent-blocked"));

        assert_eq!(
            core.slim_blocked_batches("one", "", 20).unwrap().rewritten,
            1
        );
        assert_eq!(
            core.slim_blocked_batches("one", "", 20).unwrap().rewritten,
            0
        );
        // Same positions and IDs; only the applied non-contact command is empty.
        assert_eq!(
            payloads(&open("old-blocked")),
            vec![
                (5, vec![]),
                (2, contact.payload.clone()),
                (5, exit.payload.clone())
            ]
        );
        // The newest 256 message batches stay whole for recall evidence.
        assert_eq!(payloads(&open("recent-blocked")), original);

        // A retry skips the applied commands and finishes the exit from the
        // bytes the rewrite kept, keeping them sealed.
        store
            .put_runtime(
                "one",
                "blocked-control:projected:old-blocked:2",
                br#"{"messageType":51,"operationIds":[5]}"#,
            )
            .unwrap();
        let result = core.recover_projection("one").unwrap();
        assert_eq!(result["pendingCommands"], 0);
        assert_eq!(result["projectedCommands"], 2);
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        let key = "sync-control:projected:old-blocked:2";
        assert_eq!(
            *core
                .vault
                .open_record("one", key, &store.runtime("one", key).unwrap().unwrap())
                .unwrap(),
            exit.payload
        );
        assert!(store
            .runtime("one", "skipped-control:projected:old-blocked:2")
            .unwrap()
            .is_some());
        // The earlier version's blocker record goes with it.
        assert!(store
            .runtime("one", "blocked-control:projected:old-blocked:2")
            .unwrap()
            .is_none());
    }

    #[test]
    fn own_account_updates_unknown_commands_and_unsupported_messages_are_skipped_as_handled() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let commands = [
            SyncCommand {
                id: 1,
                payload: b"private-profile-update".to_vec(),
            },
            SyncCommand {
                id: 44,
                payload: b"private-extended-info".to_vec(),
            },
            SyncCommand {
                id: 9999,
                payload: vec![8, 1],
            },
            // An unsupported message variant: the profile writer doesn't project type 55.
            add(
                55,
                "peer",
                "synthetic_self",
                br#"<msg unsupported="private-variant"/>"#,
                700,
                100,
            ),
        ];
        let expected = [
            (1, "mod_user_info"),
            (44, "user_info_ext"),
            (9999, "unknown_native_command"),
            (5, "unsupported_message_variant"),
        ];
        for (index, command) in commands.iter().enumerate() {
            let receipt = format!("projected:skip-fixture:{index}");
            core.apply_sync_command("one", command, &receipt, "live")
                .unwrap();
            assert_eq!(
                store.runtime("one", &receipt).unwrap().as_deref(),
                Some(&b"1"[..])
            );
            let label: Value = serde_json::from_slice(
                &store
                    .runtime("one", &format!("skipped-control:{receipt}"))
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(label["commandId"], expected[index].0);
            assert_eq!(label["classification"], expected[index].1);
            let key = format!("sync-control:{receipt}");
            assert_eq!(
                *core
                    .vault
                    .open_record("one", &key, &store.runtime("one", &key).unwrap().unwrap())
                    .unwrap(),
                command.payload
            );
            // Applying it again is a no-op with the same outcome.
            core.apply_sync_command("one", command, &receipt, "live")
                .unwrap();
        }
        let events = store.events("one", 0, 100).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "account.control_observed"
                    && event.data["projection"] == "skipped")
                .count(),
            4
        );
        assert!(!events.iter().any(|event| event.kind == "message.committed"));
        let labels = serde_json::to_string(&store.storage_usage("one").unwrap()).unwrap();
        for text in [serde_json::to_string(&events).unwrap(), labels] {
            assert!(!text.contains("private"), "{text}");
        }
        // A recall in a form this build doesn't accept (here, too many nodes)
        // still holds its batch instead of leaving the message visible.
        let recall = format!(
            "<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session><msgid>12</msgid><newmsgid>200</newmsgid>{}</revokemsg></sysmsg>",
            "<x/>".repeat(300)
        );
        let recall = add(10002, "peer", "synthetic_self", recall.as_bytes(), 701, 100);
        let error = core
            .apply_sync_command("one", &recall, "projected:skip-fixture:9", "live")
            .unwrap_err();
        assert_eq!(
            projection_blocker(&error).unwrap()["systemKind"],
            "revokemsg"
        );
        assert!(store
            .runtime("one", "projected:skip-fixture:9")
            .unwrap()
            .is_none());
        assert!(store
            .runtime("one", "skipped-control:projected:skip-fixture:9")
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_message_already_saved_with_another_time_finishes_without_a_second_row() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        core.apply_sync_command(
            "one",
            &add(1, "peer", "synthetic_self", b"First copy", 950, 100),
            "projected:dup-fixture:0",
            "live",
        )
        .unwrap();
        // The same server message again, with a different time.
        let again = add(1, "peer", "synthetic_self", b"First copy", 950, 200);
        core.apply_sync_command("one", &again, "projected:dup-fixture:1", "live")
            .unwrap();
        let label: Value = serde_json::from_slice(
            &store
                .runtime("one", "skipped-control:projected:dup-fixture:1")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(label["reason"], "message_already_in_profile");
        assert_eq!(
            store
                .events("one", 0, 100)
                .unwrap()
                .iter()
                .filter(|event| event.kind == "message.committed")
                .count(),
            1
        );
    }

    #[test]
    fn a_business_record_the_writer_refuses_is_skipped_with_its_bytes_kept() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        // A new business account (verify bit 8) with no contact type: the
        // business writer needs a type of 0 to 4 and refuses the row.
        let command = SyncCommand {
            id: 2,
            payload: p::message(&[
                p::bytes(1, &p::bytes(1, b"gh_synthetic_business")),
                p::uint(24, 8),
            ])
            .unwrap(),
        };
        core.apply_sync_command("one", &command, "projected:biz-fixture:0", "live")
            .unwrap();
        let label: Value = serde_json::from_slice(
            &store
                .runtime("one", "skipped-control:projected:biz-fixture:0")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(label["reason"], "business_contact_unwritable");
        let key = "sync-control:projected:biz-fixture:0";
        assert_eq!(
            *core
                .vault
                .open_record("one", key, &store.runtime("one", key).unwrap().unwrap())
                .unwrap(),
            command.payload
        );
        // With a full flag the record carries contact type 1, and the business
        // writer saves it normally.
        let complete = SyncCommand {
            id: 2,
            payload: p::message(&[
                p::bytes(1, &p::bytes(1, b"gh_synthetic_business")),
                p::uint(7, u64::from(u32::MAX)),
                p::uint(8, 3),
                p::uint(24, 8),
            ])
            .unwrap(),
        };
        core.apply_sync_command("one", &complete, "projected:biz-fixture:1", "live")
            .unwrap();
        assert!(store
            .runtime("one", "skipped-control:projected:biz-fixture:1")
            .unwrap()
            .is_none());
        assert_eq!(
            core.profile_reader("one")
                .unwrap()
                .contact("gh_synthetic_business")
                .unwrap()
                .local_type,
            Some(1)
        );
    }

    #[test]
    fn sticker_controls_are_acknowledged_and_reconciled_in_the_background() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let control = add(
            10002,
            "weixin",
            "synthetic_self",
            b"<sysmsg type='EmojiBackup'><EmojiBackup><OpCode>3</OpCode><DeviceID>00000000000000000000000000000000</DeviceID></EmojiBackup></sysmsg>",
            800,
            100,
        );
        core.apply_sync_command("one", &control, "projected:sticker-fixture:0", "live")
            .unwrap();
        // Acknowledged at once, with the reconciliation marker still queued.
        assert!(store
            .runtime("one", "projected:sticker-fixture:0")
            .unwrap()
            .is_some());
        let markers = store.runtime_prefix("one", "sticker-refresh:", 10).unwrap();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].1, b"projected:sticker-fixture:0");
        // When reconciliation finishes it clears the marker; the receipt stays.
        let refresh = crate::sticker_control::StickerRefresh {
            key: markers[0].0.clone(),
            value: markers[0].1.clone(),
            receipt: Some("projected:sticker-fixture:0".into()),
        };
        core.finish_sticker_controls("one", std::slice::from_ref(&refresh), None)
            .unwrap();
        assert!(store
            .runtime_prefix("one", "sticker-refresh:", 10)
            .unwrap()
            .is_empty());
        assert!(store
            .runtime("one", "projected:sticker-fixture:0")
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn startup_retries_batches_an_earlier_version_left_blocked() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        // Nothing blocked: nothing to retry.
        core.retry_blocked_projection("one").await;
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands: vec![
                add(1, "peer", "synthetic_self", b"already applied", 600, 100),
                SyncCommand {
                    id: 9999,
                    payload: vec![8, 1],
                },
            ],
            continuation: false,
        };
        store
            .stage_sync(
                "one",
                "earlier-blocked",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:earlier-blocked",
                        &serde_json::to_vec(&batch).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        // An earlier version applied the message and blocked on the unknown
        // command.
        store
            .put_runtime("one", "projected:earlier-blocked:0", b"1")
            .unwrap();
        store.block_sync("one", "earlier-blocked").unwrap();
        // Another batch is still pending at start; recovery alone would only
        // requeue blocked batches once nothing is pending.
        let pending = wechat_protocol::wire::SyncBatch {
            commands: vec![add(1, "peer", "synthetic_self", b"pending text", 601, 101)],
            ..batch.clone()
        };
        store
            .stage_sync(
                "one",
                "still-pending",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:still-pending",
                        &serde_json::to_vec(&pending).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &pending.cursor)
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(store.blocked_sync_count("one").unwrap(), 1);
        core.retry_blocked_projection("one").await;
        assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        assert!(store
            .runtime("one", "skipped-control:projected:earlier-blocked:1")
            .unwrap()
            .is_some());
        // More than one page (100) of blocked batches all finish.
        for index in 0..150 {
            let id = format!("earlier-page-{index:03}");
            let unknown = wechat_protocol::wire::SyncBatch {
                commands: vec![SyncCommand {
                    id: 9999,
                    payload: vec![8, 1],
                }],
                ..batch.clone()
            };
            store
                .stage_sync(
                    "one",
                    &id,
                    &core
                        .vault
                        .seal(
                            "one",
                            &format!("apply:{id}"),
                            &serde_json::to_vec(&unknown).unwrap(),
                        )
                        .unwrap(),
                    &core
                        .vault
                        .seal("one", "received-cursor", &unknown.cursor)
                        .unwrap(),
                )
                .unwrap();
            store.block_sync("one", &id).unwrap();
        }
        core.retry_blocked_projection("one").await;
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        // Only the pending message committed; the applied one wasn't
        // applied again.
        assert_eq!(
            store
                .events("one", 0, 100)
                .unwrap()
                .iter()
                .filter(|event| event.kind == "message.committed")
                .count(),
            1
        );
    }

    #[expect(clippy::too_many_lines)]
    fn partial_read_fixture(
        operation: u32,
        ordinary_peer: &str,
        marker_prefix: &str,
        origin: &str,
    ) {
        use base64::Engine;
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        let key_file: Value = serde_json::from_slice(
            &std::fs::read(store.keys_file("one").unwrap().unwrap()).unwrap(),
        )
        .unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(
                key_file["databases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|key| key["relativePath"] == "session/session.db")
                    .unwrap()["rawPageKeyBase64"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
        let (location, _) = core.profile_location_keys("one").unwrap();
        let sessions =
            rusqlite::Connection::open(location.root().join("db_storage/session/session.db"))
                .unwrap();
        sessions.execute_batch(&format!("PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;")).unwrap();
        sessions
            .execute(
                "INSERT INTO Name2Id(rowid,user_name)VALUES(1,?1)",
                [ordinary_peer],
            )
            .unwrap();
        sessions.execute("INSERT INTO SessionTable(username,unread_count,is_hidden,last_timestamp,last_clear_unread_timestamp,draft,sort_timestamp,status)VALUES(?1,3,0,120,0,'preserved draft',130,7)", [ordinary_peer]).unwrap();
        sessions.execute_batch("INSERT INTO SessionTable(username,unread_count,is_hidden,last_timestamp,last_clear_unread_timestamp)VALUES('hidden',4,1,100,0),('brandsessionholder',5,0,100,0),('uncertain',8,0,100,0),('gh_synthetic',6,0,100,0),('notifymessage',2,0,100,0);
            INSERT INTO SessionUnreadListTable_1(username_id,server_id,local_id,create_time)VALUES(1,9,1,95),(1,2,2,120);").unwrap();
        // `gh_synthetic` is a peer the shipped account classifier classifies.
        let peers = [
            ordinary_peer,
            "hidden",
            "absent",
            "brandsessionholder",
            "uncertain",
            "gh_synthetic",
            "notifymessage",
        ];
        let commands: Vec<_> = peers.iter().enumerate().map(|(index, peer)| {
            add(51, "synthetic_self", peer,
                format!("<msg><op id=\"{operation}\"><username>{peer}</username><name>lastMessage</name><arg><![CDATA[{{\"messageSvrId\":\"9\",\"MsgCreateTime\":\"1700000000123\"}}]]></arg></op></msg>").as_bytes(),
                900 + index as u64, 100)
        }).collect();
        // Simulate a crash after durable admission and before its outcome was
        // recorded. The profile may or may not have committed; never reapply.
        store
            .put_runtime(
                "one",
                &format!("{marker_prefix}:projected:partial-read-fixture:4"),
                br#"{"outcome":"needs_review","completeControl":false}"#,
            )
            .unwrap();
        // Entry (opcode 2) completes with no further effect for an
        // unclassified peer or group once its unread clear was applied or
        // found no session, and for a built-in peer the entry worker ignores.
        // Every other entry, and every exit, is skipped as handled once its
        // unread clear was evaluated.
        let no_further_effect = |index: usize| operation == 2 && matches!(index, 0 | 2 | 3);
        for (index, command) in commands.iter().enumerate() {
            let receipt = format!("projected:partial-read-fixture:{index}");
            core.apply_sync_command("one", command, &receipt, "live")
                .unwrap();
            assert_eq!(
                store.runtime("one", &receipt).unwrap().as_deref(),
                Some(&b"1"[..])
            );
            let skipped = store
                .runtime("one", &format!("skipped-control:{receipt}"))
                .unwrap();
            assert_eq!(skipped.is_some(), !no_further_effect(index), "{index}");
            if let Some(label) = skipped {
                let label: Value = serde_json::from_slice(&label).unwrap();
                assert_eq!(label["operationIds"], json!([operation]));
            }
            let marker = store
                .runtime("one", &format!("{marker_prefix}:{receipt}"))
                .unwrap()
                .unwrap();
            let marker: Value = serde_json::from_slice(&marker).unwrap();
            assert_eq!(
                marker["outcome"],
                [
                    "applied",
                    "hidden_session",
                    "missing_session",
                    "excluded_peer",
                    "needs_review",
                    "applied",
                    "excluded_peer"
                ][index]
            );
        }
        let row = sessions.query_row("SELECT unread_count,last_clear_unread_timestamp FROM SessionTable WHERE username=?1", [ordinary_peer], |row| Ok((row.get::<_,i64>(0)?, row.get::<_,i64>(1)?))).unwrap();
        assert_eq!(row, (2, 100));
        let preserved = sessions.query_row("SELECT draft,sort_timestamp,status,is_hidden,last_timestamp FROM SessionTable WHERE username=?1", [ordinary_peer], |row| Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?))).unwrap();
        assert_eq!(preserved, ("preserved draft".into(), 130, 7, 0, 120));
        for (index, command) in commands.iter().enumerate() {
            let key = format!("sync-control:projected:partial-read-fixture:{index}");
            let sealed = store.runtime("one", &key).unwrap().unwrap();
            assert_eq!(
                *core.vault.open_record("one", &key, &sealed).unwrap(),
                command.payload
            );
        }
        assert_eq!(
            sessions
                .query_row(
                    "SELECT COUNT(*) FROM SessionUnreadListTable_1 WHERE create_time=120",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        // Local changes after evaluation must survive recovery of this batch,
        // including a previously missing/hidden session.
        sessions.execute("UPDATE SessionTable SET unread_count=7,last_clear_unread_timestamp=50 WHERE username=?1", [ordinary_peer]).unwrap();
        sessions.execute_batch("
            INSERT INTO SessionUnreadListTable_1(username_id,server_id,local_id,create_time)VALUES(1,10,3,96);
            UPDATE SessionTable SET is_hidden=0 WHERE username='hidden';
            INSERT INTO SessionTable(username,unread_count,is_hidden,last_timestamp,last_clear_unread_timestamp)VALUES('absent',6,0,100,0);").unwrap();
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands,
            continuation: false,
        };
        store
            .stage_sync(
                "one",
                "partial-read-fixture",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:partial-read-fixture",
                        &serde_json::to_vec(&batch).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        drop(core);
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        // Every command has its receipt, so recovery reapplies nothing.
        for _ in 0..2 {
            let result = core.recover_projection("one").unwrap();
            assert_eq!(result["pendingCommands"], 0);
            assert_eq!(result["projectedCommands"], 0);
        }
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        assert_eq!(sessions.query_row("SELECT unread_count,last_clear_unread_timestamp FROM SessionTable WHERE username=?1", [ordinary_peer], |row| Ok((row.get::<_,i64>(0)?, row.get::<_,i64>(1)?))).unwrap(), (7, 50));
        for (peer, count) in [
            ("hidden", 4),
            ("absent", 6),
            ("brandsessionholder", 5),
            ("uncertain", 8),
        ] {
            assert_eq!(
                sessions
                    .query_row(
                        "SELECT unread_count FROM SessionTable WHERE username=?1",
                        [peer],
                        |row| row.get::<_, i64>(0)
                    )
                    .unwrap(),
                count
            );
        }
        let events = store.events("one", 0, 100).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "thread.read-state"
                    && event.data["origin"] == origin
                    && event.data["completeControl"] == false)
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "account.control_observed"
                    && event.data["classification"] == "ordinary_session_entry")
                .count(),
            if operation == 2 { 2 } else { 0 }
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "account.control_observed"
                    && event.data["classification"] == "excluded_session_entry")
                .count(),
            if operation == 2 { 1 } else { 0 }
        );
        // What was skipped outlives the event log, as labels only.
        let record: Value = serde_json::from_slice(
            &store
                .runtime("one", "skipped-control:projected:partial-read-fixture:5")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(record["operationIds"], json!([operation]));
        assert_eq!(record["peerKind"], "classified");
        assert!(!record.to_string().contains("gh_synthetic"));
        let usage = store.storage_usage("one").unwrap();
        let skipped: i64 = usage
            .skipped_controls
            .iter()
            .filter(|row| row.message_type == Some(51))
            .map(|row| row.commands)
            .sum();
        assert_eq!(skipped, if operation == 2 { 4 } else { 7 });
        assert!(usage.blocked_controls.is_empty());
        assert!(usage
            .skipped_controls
            .iter()
            .any(|row| row.peer_kind.as_deref() == Some("classified")
                && row.batches == 1
                && row.operation_ids.as_deref() == Some(&format!("[{operation}]")[..])));
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "message.committed")
                .count(),
            0
        );
        // With nothing left blocking, recovery saves the sync position.
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "sync.committed")
                .count(),
            1
        );
    }
    #[test]
    #[expect(clippy::too_many_lines)]
    fn encrypted_all_families_new_groups_outgoing_u64_and_replay_have_durable_rows_before_events() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let state = state();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state, None).unwrap();
        core.ensure_managed_profile("one", &state).unwrap();
        let mut commands = vec![];
        for (name, flag) in [
            ("peer", 1),
            ("member", 1),
            ("synthetic_self", 1),
            ("room@chatroom", 2),
        ] {
            commands.push(SyncCommand {
                id: 2,
                payload: p::message(&[
                    p::bytes(1, &p::bytes(1, name.as_bytes())),
                    p::bytes(2, &p::bytes(1, format!("Synthetic {name}").as_bytes())),
                    p::uint(7, u64::from(u32::MAX)),
                    p::uint(8, flag),
                ])
                .unwrap(),
            });
        }
        let cases = [
            (1, b"Synthetic text \xf0\x9f\x99\x82".as_slice()),
            (
                3,
                b"<msg><img md5=\"00112233445566778899aabbccddeeff\"/></msg>".as_slice(),
            ),
            (34, b"<msg><voicemsg voiceformat=\"4\"/></msg>".as_slice()),
            (43, b"<msg><videomsg/></msg>".as_slice()),
            (47, b"<msg><emoji/></msg>".as_slice()),
            (
                49,
                b"<msg><appmsg><type>6</type><title>synthetic.txt</title></appmsg></msg>"
                    .as_slice(),
            ),
        ];
        let mut index = 0;
        for (scope, outgoing) in [
            ("peer", false),
            ("peer", true),
            ("room@chatroom", false),
            ("room@chatroom", true),
        ] {
            for (kind, plain) in cases {
                index += 1;
                let body = if scope.ends_with("@chatroom") && !outgoing {
                    [b"member:\n".as_slice(), plain].concat()
                } else {
                    plain.to_vec()
                };
                let from = if outgoing { "synthetic_self" } else { scope };
                let to = if outgoing { scope } else { "synthetic_self" };
                commands.push(add(
                    kind,
                    from,
                    to,
                    &body,
                    u64::MAX - index,
                    100 + index as u32,
                ));
            }
        }
        index += 1;
        commands.push(add(
            10000,
            "room@chatroom",
            "synthetic_self",
            b"Synthetic system event",
            u64::MAX - index,
            100 + index as u32,
        ));
        let count = commands.len();
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands,
            continuation: false,
        };
        let raw = serde_json::to_vec(&batch).unwrap();
        store
            .stage_sync(
                "one",
                "all-families",
                &core.vault.seal("one", "apply:all-families", &raw).unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        store
            .put_runtime("one", "apply-origin:all-families", b"live")
            .unwrap();
        let result = core.recover_projection("one").unwrap();
        assert_eq!(result["projectedCommands"], count);
        assert_eq!(result["pendingCommands"], 0);
        assert!(store.pending_sync("one").unwrap().is_empty());
        let reader = core.profile_reader("one").unwrap();
        let messages = reader
            .messages(&wechat_profile::MessageQuery {
                own_username: Some("synthetic_self".into()),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(messages.len(), 25);
        assert_eq!(
            messages.iter().filter(|m| m.outgoing == Some(true)).count(),
            12
        );
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.sender.as_deref() == Some("member"))
                .count(),
            6
        );
        assert!(messages.iter().all(|m| m
            .server_message_id
            .as_deref()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > i64::MAX as u64));
        let voice = messages
            .iter()
            .find(|m| {
                m.peer.as_deref() == Some("peer") && m.message_type == 34 && !m.outgoing.unwrap()
            })
            .unwrap();
        assert_eq!(
            reader
                .cached_voice(
                    "message/media_0.db",
                    "peer",
                    &voice.id.local_id,
                    voice.server_message_id.as_deref()
                )
                .unwrap()
                .bytes,
            b"\x02#!SILK_V3\x02\x00xy"
        );
        drop(reader);
        let event_count = store
            .events("one", 0, 200)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "message.committed")
            .count();
        assert_eq!(event_count, 25);
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            0
        );
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            25
        );
        let source = core
            .project_accepted_text(
                "one",
                "peer",
                "Synthetic accepted without sync echo",
                200,
                "77",
                "send:synthetic",
            )
            .unwrap();
        assert_eq!(
            source,
            core.project_accepted_text(
                "one",
                "peer",
                "Synthetic accepted without sync echo",
                200,
                "77",
                "send:synthetic"
            )
            .unwrap()
        );
        let stored = core
            .profile_reader("one")
            .unwrap()
            .message(&source, Some("synthetic_self"))
            .unwrap();
        assert_eq!(
            stored.raw_fields.get("server_seq"),
            Some(&SqlValue::Integer("0".into()))
        );
        assert_eq!(
            stored.raw_fields.get("origin_source"),
            Some(&SqlValue::Integer("1".into()))
        );
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            26
        );
        // An adopted duplicate with a different native status/codec is not rewritten.
        core.apply_sync_command(
            "one",
            &add(
                1,
                "synthetic_self",
                "peer",
                b"Synthetic accepted without sync echo",
                77,
                200,
            ),
            "late-sync-echo",
            "catchup",
        )
        .unwrap();
        let stored = core
            .profile_reader("one")
            .unwrap()
            .message(&source, None)
            .unwrap();
        assert_eq!(
            stored.raw_fields.get("origin_source"),
            Some(&SqlValue::Integer("1".into()))
        );
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            26
        );
        for (i, (kind, xml)) in [
            (3, "<msg><img/></msg>"),
            (34, "<msg><voicemsg/></msg>"),
            (43, "<msg><videomsg/></msg>"),
            (
                49,
                "<msg><appmsg><type>6</type><title>synthetic</title></appmsg></msg>",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let server = (80 + i).to_string();
            let receipt = format!("send-media:{i}");
            let source = core
                .project_accepted_media(
                    "one",
                    "peer",
                    kind,
                    xml,
                    "Synthetic media",
                    210 + i as u64,
                    &server,
                    &receipt,
                )
                .unwrap();
            assert_eq!(
                source,
                core.project_accepted_media(
                    "one",
                    "peer",
                    kind,
                    xml,
                    "Synthetic media",
                    210 + i as u64,
                    &server,
                    &receipt
                )
                .unwrap()
            );
            let stored = core
                .profile_reader("one")
                .unwrap()
                .message(&source, Some("synthetic_self"))
                .unwrap();
            assert_eq!(stored.message_type, kind as i64);
            assert_eq!(stored.content.text.as_deref(), Some(xml));
            assert_eq!(
                stored.raw_fields.get("server_seq"),
                Some(&SqlValue::Integer("0".into()))
            );
            assert_eq!(
                stored.raw_fields.get("status"),
                Some(&SqlValue::Integer("2".into()))
            );
            assert!(core
                .project_accepted_media(
                    "one",
                    "peer",
                    kind,
                    "conflict",
                    "Synthetic media",
                    210 + i as u64,
                    &server,
                    &receipt
                )
                .is_err());
        }
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            30
        );
        let share = crate::ShareSendRequest::Share {
            thread_id: "peer".into(),
            title: "Shared & accepted".into(),
            url: "https://example.invalid/article?a=1&b=2".into(),
            description: Some("Description".into()),
            thumbnail_url: Some("https://example.invalid/preview.jpg".into()),
        };
        let payload = super::SendPayload {
            thread_id: "peer".into(),
            text: "".into(),
            created_at: 300,
            client_id: 123,
            share: Some(share),
            quote: None,
            mentions: None,
            contact_card: None,
        };
        let sealed = core
            .vault
            .seal(
                "one",
                "send-payload",
                &serde_json::to_vec(&payload).unwrap(),
            )
            .unwrap();
        let (intent, _) = store
            .create_send(
                "one",
                "share-projection",
                "peer",
                "synthetic-share-hash",
                &sealed,
                "123",
            )
            .unwrap();
        store
            .update_send(
                "one",
                &intent.id,
                "accepted",
                Some("18446744073709551615"),
                None,
            )
            .unwrap();
        core.project_message_send("one", &intent.id).unwrap();
        let projected = store
            .send("one", &intent.id)
            .unwrap()
            .local_message_id
            .unwrap();
        core.project_message_send("one", &intent.id).unwrap();
        assert_eq!(
            store
                .send("one", &intent.id)
                .unwrap()
                .local_message_id
                .as_deref(),
            Some(projected.as_str())
        );
        let message = core.message("one", &projected).unwrap();
        assert_eq!(message["type"], 49);
        assert_eq!(message["appMessageType"], 5);
        assert_eq!(message["serverId"], "18446744073709551615");
        assert_eq!(message["direction"], "outgoing");
        assert_eq!(message["link"]["title"], "Shared & accepted");
        assert!(message["body"]
            .as_str()
            .unwrap()
            .contains("https://example.invalid/article?a=1&b=2"));
    }
}

impl Core {
    /// Commit one accepted outgoing media acknowledgement before publishing its
    /// message event. Voice/video local flags have bounded native examples. Image
    /// and application-file status2/origin1/sequence0 are explicit local insertion
    /// policy; their exact native local transition still needs a same-build check.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn project_accepted_media(
        &self,
        account: &str,
        destination: &str,
        message_type: u32,
        content: &str,
        summary: &str,
        created_at: u64,
        server_message_id: &str,
        receipt: &str,
    ) -> Result<wechat_profile::SourceMessageId> {
        self.project_accepted_media_source(
            account,
            destination,
            message_type,
            content,
            summary,
            created_at,
            server_message_id,
            receipt,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines)]
    pub(crate) fn project_accepted_media_source(
        &self,
        account: &str,
        destination: &str,
        message_type: u32,
        content: &str,
        summary: &str,
        created_at: u64,
        server_message_id: &str,
        receipt: &str,
        outgoing_source: Option<&str>,
    ) -> Result<wechat_profile::SourceMessageId> {
        identity(destination)?;
        if ![3, 34, 42, 43, 47, 48, 49, 66, 67].contains(&message_type)
            || content.is_empty()
            || content.len() > 4 * 1024 * 1024
            || summary.len() > 65536
            || outgoing_source
                .is_some_and(|s| message_type != 49 || s.len() > 64 * 1024 || s.contains('\0'))
        {
            bail!("invalid_accepted_media")
        }
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let state = self.account_state(account)?;
        let time = i64::try_from(created_at)?;
        let subtype = if message_type == 49 {
            app_fields(content.as_bytes())?.0
        } else {
            0
        };
        let local_type = (u64::from(subtype) << 32) | message_type as u64;
        for name in [&state.own_username, destination] {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.to_string(),
                    fields: RawFields::new(),
                },
                &options,
            )?;
        }
        let source = if let Some(source) = wechat_profile::find_projected_message(
            &location,
            &keys,
            destination,
            server_message_id,
            &options,
        )? {
            let existing = self
                .profile_reader(account)?
                .message(&source, Some(&state.own_username))?;
            let content_matches = existing.content.text.as_deref() == Some(content)
                || existing.content.text.as_deref().is_some_and(|stored| {
                    crate::contact_cards::contact_card_echo_matches(
                        i64::from(message_type),
                        destination,
                        existing.sender.as_deref().or(Some(&state.own_username)),
                        stored,
                        Some(&state.own_username),
                        content,
                    ) || (message_type == 48
                        && crate::runtime::forwards::location_echo_matches(
                            destination,
                            existing.sender.as_deref().or(Some(&state.own_username)),
                            stored,
                            Some(&state.own_username),
                            content,
                        ))
                        || (message_type == 49
                            && crate::runtime::forwards::app_msg_echo_matches(
                                destination,
                                existing.sender.as_deref().or(Some(&state.own_username)),
                                stored,
                                Some(&state.own_username),
                                content,
                            ))
                });
            if self
                .store
                .recall_marker(account, destination, server_message_id)?
                .is_none()
                && (existing.local_type != local_type.to_string()
                    || existing.sender.as_deref() != Some(&state.own_username)
                    || !content_matches
                    || outgoing_source.is_some_and(|source| {
                        crate::mentions(existing.source.text.as_deref(), Some(&state.own_username))
                            != crate::mentions(Some(source), Some(&state.own_username))
                    }))
            {
                bail!("accepted_media_identity_conflict")
            }
            source
        } else {
            let sort = wechat_profile::choose_message_sort_sequence(
                &location,
                &keys,
                destination,
                server_message_id,
                time,
                &options,
            )?;
            let source_compressed = message_type == 43;
            let mut fields = RawFields::new();
            for (k, n) in [
                ("local_type", local_type as i64),
                ("sort_seq", sort),
                ("create_time", time),
                ("status", 2),
                ("upload_status", if message_type == 43 { 3 } else { 0 }),
                ("download_status", 0),
                ("server_seq", 0),
                ("origin_source", 1),
                ("WCDB_CT_message_content", 4),
                ("WCDB_CT_source", if source_compressed { 4 } else { 0 }),
            ] {
                fields.insert(k.into(), SqlValue::Integer(n.to_string()));
            }
            let local_source = outgoing_source
                .unwrap_or("<msgsource><alnode><fr>1</fr></alnode></msgsource>")
                .as_bytes();
            fields.insert(
                "message_content".into(),
                wechat_profile::compressed_profile_field(content.as_bytes())?,
            );
            fields.insert(
                "source".into(),
                if source_compressed {
                    wechat_profile::compressed_profile_field(local_source)?
                } else {
                    SqlValue::Text(std::str::from_utf8(local_source)?.into())
                },
            );
            fields.insert("compress_content".into(), SqlValue::Text(String::new()));
            wechat_profile::apply_message_projection(
                &location,
                &keys,
                &MessageProjection {
                    peer: destination.into(),
                    sender: state.own_username.clone(),
                    from: state.own_username.clone(),
                    to: destination.into(),
                    server_message_id: server_message_id.into(),
                    fields,
                    packed_other_fields: vec![],
                },
                &options,
            )?
            .source_id
        };
        let recalled = if let Some(marker) =
            self.store
                .recall_marker(account, destination, server_message_id)?
        {
            self.project_recall_marker(account, &marker, receipt)?;
            self.store
                .recall_marker(account, destination, server_message_id)?
        } else {
            None
        };
        wechat_profile::apply_message_session_projection(
            &location,
            &keys,
            &MessageSessionProjection {
                source: source.clone(),
                peer: destination.into(),
                summary: recalled
                    .as_ref()
                    .map(|marker| self.recall_preview(account, marker))
                    .transpose()?
                    .unwrap_or_else(|| summary.into()),
                outgoing: true,
                unread: false,
                sender: recalled.is_none().then(|| state.own_username.clone()),
                sender_display: None,
                created_by_this_intent: true,
            },
            &options,
        )?;
        let id = crate::message_id(&source)?;
        self.store.append_event_once(account,&format!("message:{id}"),"message.committed",&json!({"messageId":id,"threadId":destination,"origin":"local_send","direction":"outgoing"}))?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(source)
    }
}

#[cfg(test)]
#[path = "payments_tests.rs"]
mod payments_tests;
#[cfg(test)]
#[path = "incoming_recall_tests.rs"]
mod recall_tests;

#[cfg(test)]
#[path = "business_sync_tests.rs"]
mod business_sync_tests;

#[cfg(test)]
mod automatic_voice_tests {
    use super::encrypted_roundtrip::{add, state};
    use super::*;
    fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.ensure_managed_profile("one", &state()).unwrap();
        (temporary, store, core)
    }
    fn voice(server: u64) -> SyncCommand {
        add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg length='32' voicelength='1000'/></msg>",
            server,
            100,
        )
    }
    #[test]
    fn received_media_uses_each_advertised_variant_size_and_keeps_thumbnails_automatic() {
        let (_temporary, store, core) = fixture();
        store
            .set_account_settings(
                "one",
                &wechat_store::AccountSettings {
                    auto_download_max_bytes: 100,
                },
            )
            .unwrap();
        for (server, kind, content, expected) in [
            (300, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-standard' length='100' cdnbigimgurl='synthetic-original' hdlength='101' cdnthumburl='synthetic-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["standard", "thumbnail"]),
            (301, 43, "<msg><videomsg aeskey='09090909090909090909090909090909' cdnvideourl='synthetic-video' length='100' cdnrawvideourl='synthetic-original-video' cdnrawvideoaeskey='09090909090909090909090909090909' rawlength='101' cdnthumburl='synthetic-video-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["normal", "thumbnail"]),
            (302, 49, "<msg><appmsg><title>small.txt</title><type>6</type><appattach><totallen>80</totallen><cdnattachurl>synthetic-file</cdnattachurl><aeskey>09090909090909090909090909090909</aeskey></appattach></appmsg></msg>", vec!["original"]),
            (303, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='unknown-standard' cdnbigimgurl='unknown-original' cdnthumburl='unknown-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["thumbnail"]),
            (304, 49, "<msg><appmsg><title>unknown.txt</title><type>6</type><appattach><cdnattachurl>unknown-file</cdnattachurl><aeskey>09090909090909090909090909090909</aeskey></appattach></appmsg></msg>", vec![]),
            (305, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnbigimgurl='small-original' hdlength='100'/></msg>", vec!["original"]),
            (306, 43, "<msg><videomsg cdnrawvideourl='small-original-video' cdnrawvideoaeskey='09090909090909090909090909090909' rawlength='100'/></msg>", vec!["original"]),
        ] {
            core.apply_received_sync_command("one", &add(kind, "peer", "synthetic_self", content.as_bytes(), server, 100), &format!("media-{server}"), "live").unwrap();
            let mut qualities = store.runtime_prefix("one", "received-media:", 100).unwrap().iter().filter_map(|(_, bytes)| {
                let pending: Value = serde_json::from_slice(bytes).unwrap();
                let id = pending["request"]["assetId"].as_str().unwrap();
                let asset = core.media_asset("one", id).unwrap();
                let message = core.message("one", asset.message_id.as_deref().unwrap()).unwrap();
                (message["serverId"].as_str().and_then(|id| id.parse::<u64>().ok()) == Some(server)).then(|| pending["request"]["quality"].as_str().unwrap().to_owned())
            }).collect::<Vec<_>>();
            qualities.sort();
            let mut expected = expected;
            expected.sort();
            assert_eq!(qualities, expected, "server {server}");
        }
        assert!(store.queued_media_jobs("one").unwrap().is_empty());
    }
    #[test]
    fn lowering_the_limit_before_admission_prevents_a_pending_automatic_transfer() {
        let (_temporary, store, core) = fixture();
        core.apply_received_sync_command("one", &add(3, "peer", "synthetic_self", b"<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-standard' length='100'/></msg>", 300, 100), "lower-limit", "live").unwrap();
        assert_eq!(
            store
                .runtime_prefix("one", "received-media:", 100)
                .unwrap()
                .len(),
            1
        );
        store
            .set_account_settings(
                "one",
                &wechat_store::AccountSettings {
                    auto_download_max_bytes: 0,
                },
            )
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        assert_eq!(core.admit_received_media("one").unwrap(), 0);
        assert!(store
            .runtime_prefix("one", "received-media:", 100)
            .unwrap()
            .is_empty());
        assert!(store.queued_media_jobs("one").unwrap().is_empty());
    }
    #[test]
    fn received_voice_queues_one_bound_playback_download_without_a_client() {
        let (_temporary, store, core) = fixture();
        core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
            .unwrap();
        core.apply_received_sync_command("one", &voice(200), "voice-replay", "catchup")
            .unwrap();
        let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
        assert_eq!(queued.len(), 1);
        let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
        assert_eq!(value["request"]["quality"], "normal");
        let id = value["request"]["assetId"].as_str().unwrap();
        let asset = core.media_asset("one", id).unwrap();
        assert_eq!(asset.kind, crate::MediaKind::Voice);
        assert_eq!(asset.variant, crate::MediaVariant::Normal);
        assert!(store.queued_media_jobs("one").unwrap().is_empty());
    }
    #[test]
    fn local_repair_profile_import_and_non_voice_messages_do_not_queue_network_work() {
        let (_temporary, store, core) = fixture();
        core.apply_sync_command("one", &voice(200), "voice-repair", "live")
            .unwrap();
        core.apply_received_sync_command("one", &voice(201), "voice-import", "profile_import")
            .unwrap();
        core.apply_received_sync_command(
            "one",
            &add(1, "peer", "synthetic_self", b"Text", 202, 100),
            "text",
            "live",
        )
        .unwrap();
        assert!(store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn automatic_voice_queue_survives_restart_and_cancelled_jobs_are_not_restarted() {
        let (temporary, store, core) = fixture();
        core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
            .unwrap();
        let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
        let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
        let asset = value["request"]["assetId"].as_str().unwrap().to_owned();
        let key = format!("download:{asset}");
        let (mut row, _) = store
            .create_media_job(
                "one",
                "cancelled-voice",
                &key,
                &format!("{:x}", Sha256::digest(asset.as_bytes())),
                "download",
                &json!({"assetId":asset}),
                b"",
            )
            .unwrap();
        row.state = "cancelled".into();
        row.cancel_requested = true;
        store.save_media_job("one", &row).unwrap();
        drop(core);
        drop(store);
        let reopened = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        let core = Core::new(reopened.clone(), None).unwrap();
        assert_eq!(
            reopened
                .runtime_prefix("one", "received-voice:", 100)
                .unwrap()
                .len(),
            1
        );
        reopened
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        reopened
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        assert_eq!(core.admit_received_media("one").unwrap(), 1);
        assert!(reopened
            .events("one", 0, 100)
            .unwrap()
            .iter()
            .any(|event| event.kind == "media.auto-download" && event.data["kind"] == "voice"));
        assert_eq!(
            reopened.media_job("one", "cancelled-voice").unwrap().state,
            "cancelled"
        );
        assert!(reopened
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .is_empty());
    }
    #[tokio::test]
    async fn automatic_voice_waits_for_queue_capacity_and_keeps_the_pending_receipt() {
        let (_temporary, store, core) = fixture();
        core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        for index in 0..100 {
            store
                .create_media_job(
                    "one",
                    &format!("full-{index}"),
                    &format!("full-{index}"),
                    &"0".repeat(64),
                    "download",
                    &Value::Null,
                    b"",
                )
                .unwrap();
        }
        assert_eq!(core.admit_received_media("one").unwrap(), 0);
        assert_eq!(
            store
                .runtime_prefix("one", "received-voice:", 100)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.queued_media_jobs("one").unwrap().len(), 100);
    }
    #[test]
    fn recalled_voice_and_disconnected_accounts_never_start_automatic_transfers() {
        let (_temporary, store, core) = fixture();
        core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
            .unwrap();
        store
            .put_runtime("one", "desired", b"disconnected")
            .unwrap();
        assert_eq!(core.admit_received_media("one").unwrap(), 0);
        assert_eq!(
            store
                .runtime_prefix("one", "received-voice:", 100)
                .unwrap()
                .len(),
            1
        );
        core.apply_sync_command("one", &add(10002, "peer", "synthetic_self", b"<sysmsg type='revokemsg'><revokemsg><session>peer</session><msgid>12</msgid><newmsgid>200</newmsgid><replacemsg>Recalled</replacemsg><revoketime>0</revoketime></revokemsg></sysmsg>", 999, 110), "voice-recall", "live").unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        for _ in 0..3 {
            assert_eq!(core.admit_received_media("one").unwrap(), 0);
        }
        assert!(store.queued_media_jobs("one").unwrap().is_empty());
        assert!(store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn malformed_voice_metadata_does_not_block_projection_or_create_network_work() {
        let (_temporary, store, core) = fixture();
        core.apply_received_sync_command(
            "one",
            &add(
                34,
                "peer",
                "synthetic_self",
                b"<msg><voicemsg length='0'/></msg>",
                200,
                100,
            ),
            "bad-voice",
            "live",
        )
        .unwrap();
        assert!(store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .is_empty());
        assert!(store.runtime("one", "bad-voice").unwrap().is_some());
        assert!(store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(
                |event| event.kind == "media.auto-download" && event.data["state"] == "unavailable"
            ));
    }
    #[test]
    fn streaming_voice_updates_in_place_from_endflag_zero_to_one_and_queues_on_completion() {
        let (_temporary, store, core) = fixture();
        // `add(34, ...)` includes inline SILK bytes; endflag=0 must not cache them into VoiceInfo.
        let partial = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='6000' voicelength='1200' endflag='0'/></msg>",
            250,
            100,
        );
        core.apply_received_sync_command("one", &partial, "voice-stream-0", "live")
            .unwrap();
        // Streaming endflag=0 defers `message.committed`, queues no auto-download,
        // and exposes no downloadable assets yet.
        assert!(store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .is_empty());
        assert!(!store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"));
        let partial_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"].as_str() == Some("250"))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(core
            .media_assets("one", &partial_msg_id)
            .unwrap()
            .is_empty());

        let finalized = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='18432' voicelength='3400' endflag='1' voiceurl='cdn-id' aeskey='0102030405060708090a0b0c0d0e0f10'/></msg>",
            250,
            102,
        );
        core.apply_received_sync_command("one", &finalized, "voice-stream-1", "live")
            .unwrap();
        let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
        assert_eq!(queued.len(), 1);
        let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
        let asset = core
            .media_asset("one", value["request"]["assetId"].as_str().unwrap())
            .unwrap();
        assert_eq!(asset.advertised_byte_length, Some(18432));
        let events = store.events("one", 0, 200).unwrap();
        assert!(events.iter().any(|e| e.kind == "message.committed"));
        assert!(events.iter().any(|e| e.kind == "message.updated"));

        // Crash-recovery replay of the finalized receipt after message_0.db was updated
        // (with receipt missing but voice-updated marker present) must still succeed
        // without skipping as `message_already_in_profile`.
        store.clear_runtime("one", "voice-stream-1").unwrap();
        core.apply_received_sync_command("one", &finalized, "voice-stream-1", "live")
            .unwrap();
        assert!(store.runtime("one", "voice-stream-1").unwrap().is_some());
        assert!(store
            .runtime_prefix("one", "skipped-control:", 100)
            .unwrap()
            .is_empty());

        // Out-of-order replay of endflag=0 (even with origin="live") after endflag=1
        // must be a no-op and must not create a new deferral marker or hide finalized assets.
        core.apply_received_sync_command("one", &partial, "voice-stream-replay-0", "live")
            .unwrap();
        assert!(store
            .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
            .unwrap()
            .is_empty());
        assert_eq!(
            core.media_assets("one", asset.message_id.as_deref().unwrap())
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store
                .runtime_prefix("one", "received-voice:", 100)
                .unwrap()
                .len(),
            1
        );
        let source = crate::source_message_id(asset.message_id.as_deref().unwrap()).unwrap();
        let stored = core
            .profile_reader("one")
            .unwrap()
            .message(&source, Some("synthetic_self"))
            .unwrap();
        assert!(stored
            .content
            .text
            .as_deref()
            .unwrap()
            .contains("length='18432'"));
    }

    #[test]
    fn stale_streaming_voice_settles_after_bounded_delay_and_old_catchup_commits_immediately() {
        let (_temporary, store, core) = fixture();
        // Live streaming voice whose final endflag="1" never arrives.
        let stalled = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='4096' voicelength='1500' endflag='0'/></msg>",
            260,
            100,
        );
        core.apply_received_sync_command("one", &stalled, "voice-stalled-0", "live")
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        assert_eq!(core.settle_stale_streaming_voices("one", now).unwrap(), 0);
        assert!(!store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"));

        // If the profile is temporarily unreadable when the settle window expires,
        // the marker must be retained and retried once readable again.
        let profile_root = store.account("one").unwrap().profile_path;
        let hidden = profile_root.with_extension("away");
        std::fs::rename(&profile_root, &hidden).unwrap();
        core.profile_readers.lock().unwrap().remove("one");
        assert_eq!(
            core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
                .unwrap()
                .len(),
            1
        );
        assert!(!store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"));
        std::fs::rename(&hidden, &profile_root).unwrap();
        core.profile_readers.lock().unwrap().remove("one");

        // Once the profile is readable and the bounded 90-second window passes,
        // settlement emits `message.committed`, queues auto-download, exposes
        // pending assets, and removes the marker.
        assert_eq!(
            core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
                .unwrap(),
            1
        );
        assert!(store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"));
        let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
        assert_eq!(queued.len(), 1);
        let msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"].as_str() == Some("260"))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let assets = core.media_assets("one", &msg_id).unwrap();
        assert_eq!(assets.len(), 2);
        assert!(assets.iter().all(|a| a.state == "pending"));
        assert!(store
            .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
            .unwrap()
            .is_empty());

        // A zero-length stalled streaming voice settles cleanly with message.committed and no assets.
        let zero_stalled = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='0' voicelength='0' endflag='0'/></msg>",
            261,
            101,
        );
        core.apply_received_sync_command("one", &zero_stalled, "voice-stalled-zero", "live")
            .unwrap();
        assert_eq!(
            core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
                .unwrap(),
            1
        );
        let zero_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"].as_str() == Some("261"))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(core.media_assets("one", &zero_msg_id).unwrap().is_empty());

        // An already-old endflag="0" message arriving on catchup commits immediately without waiting.
        let old_catchup = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='2048' voicelength='900' endflag='0'/></msg>",
            262,
            102,
        );
        core.apply_received_sync_command("one", &old_catchup, "voice-old-catchup", "catchup")
            .unwrap();
        assert!(store
            .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
            .unwrap()
            .is_empty());
        let catchup_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"].as_str() == Some("262"))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"
                && e.data["messageId"].as_str() == Some(catchup_msg_id.as_str())));
        assert_eq!(core.media_assets("one", &catchup_msg_id).unwrap().len(), 2);
    }

    #[test]
    fn incoming_contact_cards_project_across_types_and_reconcile_server_rewritten_echoes() {
        let (_dir, store, core) = fixture();
        // Direct type 42 personal card
        let dm_card = add(
            42,
            "peer",
            "synthetic_self",
            b"<msg username=\"v3_tok@stranger\" nickname=\"Lin Mei\" city=\"San Francisco\" province=\"California\" antispamticket=\"v4_ticket@stranger\" scene=\"17\" />",
            301,
            1000,
        );
        core.apply_received_sync_command("one", &dm_card, "card-dm-42", "live")
            .unwrap();

        // Group type 42 Official Account card with sender:\n envelope
        let group_card = add(
            42,
            "room@chatroom",
            "synthetic_self",
            b"peer:\n<msg username=\"gh_example\" nickname=\"Example News\" certflag=\"24\" certinfo=\"Official updates\" />",
            302,
            1001,
        );
        core.apply_received_sync_command("one", &group_card, "card-group-42", "live")
            .unwrap();

        // Direct type 66 (WeCom) and type 67 (Customer Support) cards
        let wecom_card = add(
            66,
            "peer",
            "synthetic_self",
            b"<msg username=\"worker@openim\" nickname=\"Chen Wei\" openimdesc=\"Acme Corp\" />",
            303,
            1002,
        );
        core.apply_received_sync_command("one", &wecom_card, "card-dm-66", "live")
            .unwrap();
        let cs_card = add(
            67,
            "peer",
            "synthetic_self",
            b"<msg username=\"support@kefu.openim\" nickname=\"Support Desk\" openimdesc=\"Acme Support\" />",
            304,
            1003,
        );
        core.apply_received_sync_command("one", &cs_card, "card-dm-67", "live")
            .unwrap();

        let dm_items = core.messages("one", "peer", Some(20), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(dm_items.len(), 3);
        assert!(dm_items
            .iter()
            .any(|m| m["serverId"] == "301" && m["summary"]["cardKind"] == "personal"));
        assert!(dm_items
            .iter()
            .any(|m| m["serverId"] == "303" && m["summary"]["cardKind"] == "wecom"));
        assert!(dm_items
            .iter()
            .any(|m| m["serverId"] == "304" && m["summary"]["cardKind"] == "customer_support"));

        let group_items = core
            .messages("one", "room@chatroom", Some(20), None)
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(group_items.len(), 1);
        assert_eq!(group_items[0]["summary"]["cardKind"], "official_account");
        assert_eq!(group_items[0]["summary"]["nickname"], "Example News");

        // Send-then-sync-echo reconciliation: locally projected outgoing card XML followed by
        // a server-rewritten NewSync echo (dropping <?xml ...?> and rewriting username/ticket)
        // must reconcile cleanly instead of stalling sync with message_identity_conflict.
        let local_xml = "<?xml version=\"1.0\"?>\n<msg username=\"wxid_friend\" nickname=\"Alice\" antispamticket=\"\" scene=\"17\" />";
        core.project_accepted_media(
            "one",
            "peer",
            42,
            local_xml,
            "[Contact card] Alice",
            1010,
            "305",
            "send-card-305",
        )
        .unwrap();
        let echoed_card = add(
            42,
            "synthetic_self",
            "peer",
            b"<msg username=\"v3_echoed@stranger\" nickname=\"Alice\" antispamticket=\"v4_echoed@stranger\" scene=\"17\" />",
            305,
            1010,
        );
        core.apply_received_sync_command("one", &echoed_card, "card-echo-305", "live")
            .unwrap();
        assert!(store.pending_sync("one").unwrap().is_empty());

        // Mismatched cards with the same identity tuple must still fail with
        // message_identity_conflict (different nickname or different non-stranger username).
        let wrong_nick = add(
            42,
            "synthetic_self",
            "peer",
            b"<msg username=\"v3_other@stranger\" nickname=\"Bob\" antispamticket=\"v4_other@stranger\" scene=\"17\" />",
            305,
            1010,
        );
        let err = core
            .apply_received_sync_command("one", &wrong_nick, "card-echo-305-bad-nick", "live")
            .unwrap_err();
        assert!(
            err.to_string().contains("message_identity_conflict"),
            "unexpected error: {err:#}"
        );

        let wrong_user = add(
            42,
            "synthetic_self",
            "peer",
            b"<msg username=\"wxid_other\" nickname=\"Alice\" antispamticket=\"\" scene=\"17\" />",
            305,
            1010,
        );
        let err = core
            .apply_received_sync_command("one", &wrong_user, "card-echo-305-bad-user", "live")
            .unwrap_err();
        assert!(
            err.to_string().contains("message_identity_conflict"),
            "unexpected error: {err:#}"
        );
    }
}
