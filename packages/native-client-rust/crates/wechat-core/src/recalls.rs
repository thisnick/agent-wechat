//! Recall controls refer to a target identity, not their AddMsg envelope ID.
use crate::{message_id, Core};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::Arc};
use wechat_error::codes;
use wechat_profile::ProfileReader;
use wechat_protocol::wire::AddMessage;
use wechat_store::RecallMarker;

#[path = "media_reply.rs"]
mod media_reply;

pub const RECALLED_BODY: &str = "[Message recalled]";
pub(crate) struct IncomingRecall {
    pub thread: String,
    pub server: String,
    pub recalled_at: Option<i64>,
    pub replacement_text: Option<String>,
}

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    let mut found = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = found.next()?;
    (found.next().is_none() && first.tag_name().namespace().is_none()).then_some(first)
}
fn leaf(node: roxmltree::Node<'_, '_>) -> Option<String> {
    (!node.children().any(|n| n.is_element())).then(|| {
        node.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect::<String>()
    })
}
fn exact_server(value: &str) -> Option<String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n.to_string())
        .filter(|n| n == value)
}
fn recall_xml(text: &str) -> Option<roxmltree::Document<'_>> {
    if text.len() > 128 * 1024 {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 256,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    (root.tag_name().name() == "sysmsg"
        && root.tag_name().namespace().is_none()
        && root.attribute("type") == Some("revokemsg"))
    .then_some(doc)
}
fn occurrence(revoke: roxmltree::Node<'_, '_>) -> Option<i64> {
    child(revoke, "revoketime")
        .and_then(leaf)
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|n| *n > 0 && chrono::DateTime::from_timestamp(*n, 0).is_some())
}
fn notice(revoke: roxmltree::Node<'_, '_>, name: &str) -> Result<Option<String>> {
    let text = child(revoke, name)
        .map(|node| leaf(node).context(codes::UNSUPPORTED_RECALL_NOTICE))
        .transpose()?
        .filter(|text| !text.is_empty());
    if text.as_deref().is_some_and(|text| !valid_notice(text)) {
        bail!(codes::UNSUPPORTED_RECALL_NOTICE);
    }
    Ok(text)
}
fn valid_notice(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 16 * 1024
        && !text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                || matches!(c, '\u{fffe}' | '\u{ffff}')
        })
}
pub(crate) fn incoming_recall(message: &AddMessage, own: &str) -> Result<Option<IncomingRecall>> {
    if message.message_type == 10000
        && std::str::from_utf8(&message.content)
            .ok()
            .and_then(recall_xml)
            .is_some()
    {
        // The supported official row is a result, not evidence that its same-row
        // shape is a wire command. Keep that unverified wire form staged.
        bail!(codes::UNSUPPORTED_RECALL_WIRE_FORM);
    }
    if message.message_type != 10002 {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(&message.content) else {
        return Ok(None);
    };
    let group_xml = || {
        // Incoming group controls use the ordinary "sender:\n" envelope.
        // Admit it only for this account's incoming group, preserving the
        // session/target checks below and the original sealed wire bytes.
        if !message.from.ends_with("@chatroom")
            || message.peer != message.from
            || message.to != own
            || message.outgoing
            || text.len() > 128 * 1024 + 514
        {
            return None;
        }
        let (sender, xml) = text.split_once(":\n")?;
        if sender.is_empty()
            || sender.len() > 512
            || sender.ends_with("@chatroom")
            || sender.chars().any(|c| c.is_whitespace() || c.is_control())
            || message.sender_id.as_deref().is_some_and(|id| id != sender)
        {
            return None;
        }
        recall_xml(xml)
    };
    let Some(doc) = recall_xml(text).or_else(group_xml) else {
        return Ok(None);
    };
    ensure!(
        doc.root_element()
            .children()
            .filter(|node| node.is_element())
            .all(|node| node.tag_name().namespace().is_none()
                && node.tag_name().name() == "revokemsg"),
        codes::UNSUPPORTED_RECALL_CONTROL
    );
    let revoke =
        child(doc.root_element(), "revokemsg").context(codes::UNSUPPORTED_RECALL_CONTROL)?;
    ensure!(
        revoke
            .children()
            .filter(|n| n.is_element())
            .all(|n| n.tag_name().namespace().is_none()
                && matches!(
                    n.tag_name().name(),
                    "session"
                        | "msgid"
                        | "newmsgid"
                        | "replacemsg"
                        | "revoketime"
                        | "announcement_id"
                )),
        codes::UNSUPPORTED_RECALL_CONTROL
    );
    for name in [
        "session",
        "msgid",
        "newmsgid",
        "replacemsg",
        "revoketime",
        "announcement_id",
    ] {
        ensure!(
            revoke
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == name)
                .count()
                <= 1,
            codes::UNSUPPORTED_RECALL_CONTROL
        );
    }
    if let Some(announcement) = child(revoke, "announcement_id") {
        // Linux 4.1.13.26 parser 0x60df1e0's ordinary recall branch (without
        // revoketime) reads session/newmsgid/replacemsg and ignores this field.
        // Admit only the recorded empty form, not announcement mutations.
        ensure!(
            announcement.attributes().len() == 0
                && announcement
                    .children()
                    .all(|node| node.is_text() && node.text().is_some_and(str::is_empty))
                && child(revoke, "revoketime").is_none(),
            codes::UNSUPPORTED_RECALL_CONTROL
        );
    }
    let thread = leaf(child(revoke, "session").context(codes::UNSUPPORTED_RECALL_CONTROL)?)
        .context(codes::UNSUPPORTED_RECALL_CONTROL)?;
    ensure!(
        !thread.is_empty()
            && thread.len() <= 512
            && !thread.chars().any(|c| c.is_control() || c.is_whitespace()),
        codes::UNSUPPORTED_RECALL_CONTROL
    );
    ensure!(
        thread == message.peer || (message.from == own && message.to == own),
        codes::RECALL_TARGET_THREAD_MISMATCH
    );
    let server = leaf(child(revoke, "newmsgid").context(codes::UNSUPPORTED_RECALL_CONTROL)?)
        .and_then(|s| exact_server(s.trim()))
        .context(codes::UNSUPPORTED_RECALL_TARGET_IDENTITY)?;
    Ok(Some(IncomingRecall {
        thread,
        server,
        recalled_at: occurrence(revoke),
        replacement_text: notice(revoke, "replacemsg")?,
    }))
}
/// Official `status` of an own message row that is still pending.
const PENDING_OWN_STATUS: &str = "7";

/// An own message whose official row is still marked pending.
pub(crate) fn pending_own(message: &wechat_profile::Message) -> bool {
    message.outgoing == Some(true)
        && matches!(message.raw_fields.get("status"), Some(wechat_profile::SqlValue::Integer(n)) if n == PENDING_OWN_STATUS)
}

pub(crate) fn official_recall(message: &wechat_profile::Message) -> Option<Option<i64>> {
    if message.message_type != 10000 {
        return None;
    }
    let doc = recall_xml(message.content.text.as_deref()?)?;
    let revoke = child(doc.root_element(), "revokemsg")?;
    if revoke
        .children()
        .filter(|n| n.is_element())
        .any(|n| n.tag_name().namespace().is_some())
    {
        return None;
    }
    for name in ["newmsgid", "session", "revoketime", "content"] {
        if revoke
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == name)
            .count()
            > 1
        {
            return None;
        }
    }
    if let Some(target) = child(revoke, "newmsgid") {
        if exact_server(leaf(target)?.trim()).as_ref() != message.server_message_id.as_ref() {
            return None;
        }
    }
    if let Some(session) = child(revoke, "session") {
        if Some(leaf(session)?.as_str()) != message.peer.as_deref() {
            return None;
        }
    }
    Some(occurrence(revoke))
}
fn official_notice(message: &wechat_profile::Message) -> Option<String> {
    official_recall(message)?;
    let doc = recall_xml(message.content.text.as_deref()?)?;
    notice(child(doc.root_element(), "revokemsg")?, "content")
        .ok()
        .flatten()
        .filter(|text| text != RECALLED_BODY)
}
pub(crate) fn public_recall(marker: &RecallMarker) -> Value {
    let mut value = json!({"observedAt":marker.observed_at});
    if let Some(time) = marker
        .recalled_at
        .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
    {
        value["recalledAt"] = json!(time.to_rfc3339());
    }
    value
}
impl Core {
    pub(crate) fn reconcile_recall_markers(&self, account: &str) -> Result<()> {
        // Completed recalls are not replayed against every new process/profile
        // generation. Only known unfinished writes require local recovery.
        for marker in self.store.pending_recall_markers(account)? {
            use sha2::Digest;
            let hash = format!(
                "{:x}",
                sha2::Sha256::digest(serde_json::to_vec(&(&marker.thread_id, &marker.server_id))?)
            );
            match self.project_recall_marker(account, &marker, &format!("recall-reconcile:{hash}"))
            {
                Ok(()) => {}
                Err(error)
                    if error.chain().any(|cause| {
                        matches!(
                            cause.downcast_ref::<wechat_profile::ProfileError>(),
                            Some(wechat_profile::ProfileError::WritesUnsupported)
                        )
                    }) =>
                {
                    // A rotated shard family (e.g. `biz_message_1.db`) leaves this
                    // marker pending so other chats' recalls and sync batches proceed.
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    pub fn apply_confirmed_recall(
        &self,
        account: &str,
        thread: &str,
        server: &str,
        recalled_at: Option<i64>,
        origin: &str,
        receipt: &str,
    ) -> Result<RecallMarker> {
        self.apply_confirmed_recall_with_notice(
            account,
            thread,
            server,
            recalled_at,
            None,
            origin,
            receipt,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_confirmed_recall_with_notice(
        &self,
        account: &str,
        thread: &str,
        server: &str,
        recalled_at: Option<i64>,
        replacement_text: Option<&str>,
        origin: &str,
        receipt: &str,
    ) -> Result<RecallMarker> {
        ensure!(
            replacement_text.is_none_or(valid_notice),
            codes::UNSUPPORTED_RECALL_NOTICE
        );
        let control = if self
            .store
            .runtime(account, &format!("sync-control:{receipt}"))?
            .is_some()
        {
            let parsed = self.recall_control(account, receipt)?;
            ensure!(
                parsed.thread == thread
                    && parsed.server == server
                    && parsed.replacement_text.as_deref() == replacement_text,
                codes::RECALL_CONTROL_TARGET_MISMATCH
            );
            Some(wechat_store::RecallControl {
                receipt,
                has_notice: replacement_text.is_some(),
            })
        } else {
            None
        };
        // A staged mask already protects the original. Keep it staged until
        // replay can resolve the target without binding an ambiguous source.
        let source = match self.recall_source(account, thread, server) {
            Err(error)
                if control.is_some()
                    && self
                        .store
                        .recall_marker(account, thread, server)?
                        .is_some_and(|marker| marker.awaits_sync_command()) =>
            {
                return Err(error);
            }
            source => source,
        };
        // Other confirmed operations still keep their receipt when the native
        // profile cannot be read or written.
        let known = source.as_ref().ok().and_then(|s| s.as_ref());
        // A recalled pat's row is deleted, which its event says.
        let removes_row = known.is_some_and(|(id, _)| self.is_pat_message(account, id));
        let marker = self.store.record_recall_with_control(
            account,
            thread,
            server,
            known.map(|(id, _)| id.as_str()),
            known.map(|(_, created)| *created),
            recalled_at,
            origin,
            control,
            removes_row,
        )?;
        ensure!(!marker.awaits_sync_command(), codes::RECALL_SYNC_PENDING);
        source?;
        self.project_recall_with_notice(account, &marker, receipt, replacement_text)?;
        self.refresh_pins_after_recall(account, thread, server, receipt, origin)?;
        self.store
            .recall_marker(account, thread, server)?
            .context(codes::RECALL_MARKER_MISSING)
    }

    /// Mask the recalled message until the journaled command can settle the recall.
    pub(crate) fn mask_pending_sync_recall(
        &self,
        account: &str,
        recall: &IncomingRecall,
        origin: &str,
        receipt: &str,
        reader: &mut Option<Arc<ProfileReader>>,
    ) -> Result<()> {
        if reader.is_none() {
            *reader = self
                .profile_reader_owned(account)
                .or_else(|_| self.profile_reader(account).map(Arc::new))
                .ok();
        }
        let source = reader.as_deref().and_then(|reader| {
            Self::recall_source_in(reader, &recall.thread, &recall.server)
                .ok()
                .flatten()
        });
        self.store.stage_sync_recall_mask(
            account,
            &recall.thread,
            &recall.server,
            source.as_ref().map(|(id, _)| id.as_str()),
            source.as_ref().map(|(_, created)| *created),
            recall.recalled_at,
            origin,
            wechat_store::RecallControl {
                receipt,
                has_notice: recall.replacement_text.is_some(),
            },
        )
    }

    fn recall_source(
        &self,
        account: &str,
        thread: &str,
        server: &str,
    ) -> Result<Option<(String, i64)>> {
        let reader = self.profile_reader_owned(account)?;
        Self::recall_source_in(&reader, thread, server)
    }

    /// Resolve a server-ID lookup to one recall target. When a business peer
    /// holds one copy in `biz_message_0.db` and an older duplicate in
    /// `message_0.db`, prefer the canonical `biz_message_0.db` row (matching
    /// `wechat_profile::find_projected_message`); any other duplicate stays
    /// `RECALL_TARGET_AMBIGUOUS`.
    fn select_recall_target(
        thread: &str,
        messages: Vec<wechat_profile::Message>,
    ) -> Result<Option<wechat_profile::Message>> {
        if messages.len() <= 1 {
            return Ok(messages.into_iter().next());
        }
        if messages.len() == 2 && wechat_profile::is_business_message_peer(thread) {
            let mut biz = None;
            let mut ordinary = None;
            for message in messages {
                match message.id.database.rsplit('/').next() {
                    Some("biz_message_0.db") if biz.is_none() => biz = Some(message),
                    Some("message_0.db") if ordinary.is_none() => ordinary = Some(message),
                    _ => bail!(codes::RECALL_TARGET_AMBIGUOUS),
                }
            }
            if let (Some(biz), Some(_)) = (biz, ordinary) {
                return Ok(Some(biz));
            }
        }
        bail!(codes::RECALL_TARGET_AMBIGUOUS)
    }

    fn recall_source_in(
        reader: &ProfileReader,
        thread: &str,
        server: &str,
    ) -> Result<Option<(String, i64)>> {
        let messages = reader.messages_by_server_id(thread, server, None)?;
        Self::select_recall_target(thread, messages)?
            .map(|message| Ok((message_id(&message.id)?, message.create_time)))
            .transpose()
    }
    fn recall_control(&self, account: &str, receipt: &str) -> Result<IncomingRecall> {
        let key = format!("sync-control:{receipt}");
        let sealed = self
            .store
            .runtime(account, &key)?
            .context(codes::RECALL_CONTROL_RECEIPT_MISSING)?;
        let own = self
            .profile_username(account)?
            .context(codes::RECALL_CONTROL_ACCOUNT_MISSING)?;
        let payload = self.vault.open_record(account, &key, &sealed)?;
        let message = wechat_protocol::wire::decode_add_message(&payload, &own)?;
        incoming_recall(&message, &own)?.context(codes::RECALL_CONTROL_RECEIPT_INVALID)
    }
    fn retained_recall_notice(
        &self,
        account: &str,
        marker: &RecallMarker,
    ) -> Result<Option<String>> {
        let Some(receipt) =
            self.store
                .recall_control_receipt(account, &marker.thread_id, &marker.server_id)?
        else {
            return Ok(None);
        };
        let control = self.recall_control(account, &receipt)?;
        ensure!(
            control.thread == marker.thread_id && control.server == marker.server_id,
            codes::RECALL_CONTROL_TARGET_MISMATCH
        );
        Ok(control.replacement_text)
    }
    fn recall_projection_notice(
        &self,
        account: &str,
        marker: &RecallMarker,
    ) -> Result<Option<String>> {
        let reader = self.profile_reader_owned(account)?;
        self.recall_projection_notice_in(account, marker, &reader)
    }

    fn recall_projection_notice_in(
        &self,
        account: &str,
        marker: &RecallMarker,
        reader: &ProfileReader,
    ) -> Result<Option<String>> {
        let messages = reader.messages_by_server_id(&marker.thread_id, &marker.server_id, None)?;
        let target = Self::select_recall_target(&marker.thread_id, messages)?;
        // Settled text is read from the official message. A receipt is only a
        // recovery input while that row is missing or unfinished.
        if let Some(message) = target.filter(|message| official_recall(message).is_some()) {
            return Ok(Some(
                official_notice(&message).unwrap_or_else(|| RECALLED_BODY.into()),
            ));
        }
        self.retained_recall_notice(account, marker)
    }
    pub(crate) fn recall_preview(&self, account: &str, marker: &RecallMarker) -> Result<String> {
        Ok(self
            .recall_projection_notice(account, marker)?
            .unwrap_or_else(|| RECALLED_BODY.into()))
    }
    /// Reuse the account's reader under the writer gate while retaining the
    /// native shard coverage and target uniqueness checks.
    pub(crate) fn projected_sync_recall_preview(
        &self,
        account: &str,
        marker: &RecallMarker,
    ) -> Result<String> {
        let notice = if marker.awaits_sync_command() {
            let reader = self
                .profile_reader_owned(account)
                .or_else(|_| self.profile_reader(account).map(Arc::new))?;
            self.recall_projection_notice_in(account, marker, &reader)?
        } else {
            self.recall_projection_notice(account, marker)?
        };
        Ok(notice.unwrap_or_else(|| RECALLED_BODY.into()))
    }

    pub(crate) fn project_recall_marker(
        &self,
        account: &str,
        marker: &RecallMarker,
        receipt: &str,
    ) -> Result<()> {
        // The original can arrive before its staged recall command. Keep API
        // reads masked, but let that command own the official recall write.
        if marker.awaits_sync_command() {
            return Ok(());
        }
        self.project_recall_with_notice(account, marker, receipt, None)
    }
    fn project_recall_with_notice(
        &self,
        account: &str,
        marker: &RecallMarker,
        receipt: &str,
        transient_notice: Option<&str>,
    ) -> Result<()> {
        let (thread, server) = (&marker.thread_id, &marker.server_id);
        self.store
            .begin_recall_projection(account, thread, server)?;
        if self.project_pat_recall(account, marker, receipt)? {
            return self
                .store
                .finish_recall_projection(account, thread, server, "applied");
        }
        let notice = self.recall_projection_notice(account, marker)?;
        let notice = notice
            .as_deref()
            .or(transient_notice)
            .unwrap_or(RECALLED_BODY);
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let source = wechat_profile::apply_recall_projection_with_notice(
            &location,
            &keys,
            &marker.thread_id,
            &marker.server_id,
            marker.recalled_at,
            Some(notice),
            &options,
        )?;
        if let Some(source) = source {
            let id = message_id(&source)?;
            let created = self
                .profile_reader_owned(account)?
                .message(&source, None)?
                .create_time;
            self.store.record_recall(
                account,
                &marker.thread_id,
                &marker.server_id,
                Some(&id),
                Some(created),
                marker.recalled_at,
                &marker.origin,
            )?;
            self.scrub_recalled_unsafe_push_for_message(account, &id)?;
            self.store.finish_recall_projection(
                account,
                &marker.thread_id,
                &marker.server_id,
                "applied",
            )?;
        } else {
            self.store.finish_recall_projection(
                account,
                &marker.thread_id,
                &marker.server_id,
                "target_absent",
            )?;
        }
        Ok(())
    }
    pub(crate) fn observe_profile_recall(
        &self,
        account: &str,
        msg: &wechat_profile::Message,
    ) -> Result<Option<RecallMarker>> {
        let Some(server) = msg.server_message_id.as_deref() else {
            return Ok(None);
        };
        if let Some(thread) = msg.peer.as_deref() {
            if let Some(marker) = self.store.recall_marker(account, thread, server)? {
                if marker.projection_state == "applied" && official_recall(msg).is_none() {
                    // A completed receipt does not override a restored official
                    // row or create another recovery obligation during a read.
                    return Ok(None);
                }
                return Ok(Some(marker));
            }
        }
        let pending = pending_own(msg);
        // An explicit pending own row may carry an older provisional server ID.
        // Exact source identity also survives a removed peer/name-map entry.
        if msg.peer.is_none() || pending {
            if let Some(marker) =
                self.store
                    .recall_by_source(account, &message_id(&msg.id)?, msg.create_time)?
            {
                use md5::Digest;
                let table = format!("Msg_{:x}", md5::Md5::digest(marker.thread_id.as_bytes()));
                ensure!(
                    msg.id.table.eq_ignore_ascii_case(&table)
                        && msg
                            .peer
                            .as_ref()
                            .is_none_or(|thread| thread == &marker.thread_id),
                    codes::RECALL_SOURCE_THREAD_MISMATCH
                );
                if marker.server_id == server || pending {
                    return Ok(Some(marker));
                }
            }
        }
        let Some(thread) = msg.peer.as_deref() else {
            return Ok(None);
        };
        if let Some(time) = official_recall(msg) {
            if self.store.is_read_snapshot() {
                return Ok(Some(RecallMarker {
                    thread_id: thread.into(),
                    server_id: server.into(),
                    message_id: Some(message_id(&msg.id)?),
                    source_created_at: Some(msg.create_time),
                    observed_at: chrono::Utc::now().to_rfc3339(),
                    recalled_at: time,
                    origin: "profile_import".into(),
                    projection_state: "applied".into(),
                }));
            }
            return Ok(Some(self.store.record_recall(
                account,
                thread,
                server,
                Some(&message_id(&msg.id)?),
                Some(msg.create_time),
                time,
                "profile_import",
            )?));
        }
        Ok(None)
    }
    /// The saved message, or `message_recalled` when it was recalled. A quote
    /// of a recalled message still has its own text.
    pub(crate) fn unrecalled_message(
        &self,
        account: &str,
        message_id: &str,
        own: &str,
    ) -> Result<wechat_profile::Message> {
        let reader = self.profile_reader_owned(account)?;
        let message = Self::saved_message(&reader, message_id, Some(own))?;
        ensure!(
            self.observe_profile_recall(account, &message)?.is_none(),
            codes::MESSAGE_RECALLED
        );
        Ok(message)
    }
    pub(crate) fn ensure_message_not_recalled(&self, account: &str, id: &str) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        self.ensure_message_not_recalled_with_reader(account, id, &reader)
    }
    pub(crate) fn ensure_message_not_recalled_with_reader(
        &self,
        account: &str,
        id: &str,
        reader: &wechat_profile::ProfileReader,
    ) -> Result<()> {
        let msg = reader.message(
            &crate::source_message_id(id)?,
            self.profile_username(account)?.as_deref(),
        )?;
        if self.observe_profile_recall(account, &msg)?.is_some() {
            bail!(codes::MESSAGE_RECALLED);
        }
        if let Some(app) = crate::quotes::message_app(&msg) {
            if let Some((server, _)) = app.reference {
                if let Some(thread) = msg.peer.as_deref() {
                    if self
                        .store
                        .recall_marker(account, thread, &server)?
                        .is_some()
                    {
                        bail!(codes::MESSAGE_RECALLED);
                    }
                    for original in reader.messages_by_server_id(
                        thread,
                        &server,
                        self.profile_username(account)?.as_deref(),
                    )? {
                        if self.observe_profile_recall(account, &original)?.is_some() {
                            bail!(codes::MESSAGE_RECALLED);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn normalize_recalled(
        &self,
        account: &str,
        msg: wechat_profile::Message,
        own: Option<&str>,
        reader: &wechat_profile::ProfileReader,
    ) -> Result<Value> {
        let mut quotes =
            media_reply::resolve(self, account, std::slice::from_ref(&msg), own, reader);
        let mut reminder_ids =
            crate::due_reminders::resolve_message_ids(std::slice::from_ref(&msg), own, reader);
        let value = self.normalize_recalled_with_quote_status(
            account, msg, own, reader, None, None, false, true,
        )?;
        let value = media_reply::attach(value, quotes.remove(&0));
        Ok(crate::due_reminders::attach_message_id(
            value,
            reminder_ids.remove(&0),
        ))
    }

    pub(crate) fn normalize_recalled_batch<'a>(
        &'a self,
        account: &'a str,
        messages: Vec<wechat_profile::Message>,
        own: Option<&'a str>,
        reader: &'a wechat_profile::ProfileReader,
    ) -> Result<impl Iterator<Item = Result<Value>> + 'a> {
        self.normalize_recalled_page(account, messages, own, reader, true)
    }

    pub(crate) fn normalize_thread_previews<'a>(
        &'a self,
        account: &'a str,
        messages: Vec<wechat_profile::Message>,
        own: Option<&'a str>,
        reader: &'a wechat_profile::ProfileReader,
    ) -> Result<impl Iterator<Item = Result<Value>> + 'a> {
        // A sidebar shows the reply's text, without the quoted target. Avoid
        // reading those targets while preserving recall handling for each row.
        self.normalize_recalled_page(account, messages, own, reader, false)
    }

    fn normalize_recalled_page<'a>(
        &'a self,
        account: &'a str,
        messages: Vec<wechat_profile::Message>,
        own: Option<&'a str>,
        reader: &'a wechat_profile::ProfileReader,
        enrich_quotes: bool,
    ) -> Result<impl Iterator<Item = Result<Value>> + 'a> {
        ensure!(
            messages.len() <= 200 + wechat_profile::MAX_MEDIA_GROUP_TAIL,
            codes::INVALID_RECALL_QUERY
        );
        let current: Vec<_> = messages
            .iter()
            .filter_map(|message| {
                Some((
                    message.peer.clone()?,
                    exact_server(message.server_message_id.as_deref()?)?,
                ))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut current_markers = BTreeSet::new();
        for chunk in current.chunks(200) {
            current_markers.extend(self.store.recalled_targets(account, chunk)?);
        }
        let targets: Vec<_> = messages
            .iter()
            .filter(|_| enrich_quotes)
            .filter_map(|message| {
                let thread = message.peer.as_ref()?;
                let (server, _) = crate::quotes::message_app(message)?.reference?;
                Some((thread.clone(), server))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut recalled = BTreeSet::new();
        for chunk in targets.chunks(200) {
            recalled.extend(self.store.recalled_targets(account, chunk)?);
        }
        let missing: Vec<_> = targets
            .into_iter()
            .filter(|target| !recalled.contains(target))
            .collect();
        let payments = crate::payments::PaymentStatuses::load(reader, &messages);
        for chunk in missing.chunks(200) {
            reader.visit_messages_by_server_ids::<anyhow::Error>(chunk, own, |original| {
                // Normal rows need no second per-target journal read. An official
                // recall or a pending own row still uses the existing observer to
                // retain repair/dedup evidence and exact-source recall admission.
                let pending = pending_own(&original);
                if (official_recall(&original).is_some() || pending)
                    && self.observe_profile_recall(account, &original)?.is_some()
                {
                    if let (Some(thread), Some(server)) =
                        (original.peer, original.server_message_id)
                    {
                        recalled.insert((thread, server));
                    }
                }
                Ok(())
            })?;
        }
        let mut media_quotes = if enrich_quotes {
            media_reply::resolve(self, account, &messages, own, reader)
        } else {
            Default::default()
        };
        let mut reminder_ids = if enrich_quotes {
            crate::due_reminders::resolve_message_ids(&messages, own, reader)
        } else {
            Default::default()
        };
        Ok(messages
            .into_iter()
            .enumerate()
            .map(move |(index, message)| {
                let marker_absent = message
                    .peer
                    .as_ref()
                    .zip(message.server_message_id.as_ref())
                    .is_some_and(|(thread, server)| {
                        !current_markers.contains(&(thread.clone(), server.clone()))
                    })
                    && official_recall(&message).is_none()
                    && !pending_own(&message);
                let quoted_recalled = message
                    .peer
                    .as_ref()
                    .zip(crate::quotes::message_app(&message).and_then(|app| app.reference))
                    .is_some_and(|(thread, (server, _))| {
                        recalled.contains(&(thread.clone(), server))
                    });
                let value = self.normalize_recalled_with_quote_status(
                    account,
                    message,
                    own,
                    reader,
                    Some(quoted_recalled),
                    Some(&payments),
                    marker_absent,
                    false,
                )?;
                let value = media_reply::attach(value, media_quotes.remove(&index));
                Ok(crate::due_reminders::attach_message_id(
                    value,
                    reminder_ids.remove(&index),
                ))
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn normalize_recalled_with_quote_status(
        &self,
        account: &str,
        mut msg: wechat_profile::Message,
        own: Option<&str>,
        reader: &wechat_profile::ProfileReader,
        quoted_status: Option<bool>,
        payments: Option<&crate::payments::PaymentStatuses>,
        marker_absent: bool,
        single_message_read: bool,
    ) -> Result<Value> {
        let recalled = if marker_absent {
            None
        } else {
            self.observe_profile_recall(account, &msg)?
        };
        let quoted_recalled = if let Some(status) = quoted_status {
            status
        } else if let (Some(thread), Some((server, _))) = (
            msg.peer.as_deref(),
            crate::quotes::message_app(&msg).and_then(|app| app.reference),
        ) {
            self.quote_is_recalled(account, thread, &server, reader, own)?
        } else {
            false
        };
        if let Some(marker) = recalled.as_ref() {
            msg.peer = Some(marker.thread_id.clone());
        }
        let author = if recalled.is_some() {
            // Optional attribution must not prevent reading the cleared row.
            // Unavailable or unsupported receipt evidence leaves it unknown.
            self.infer_recalled_author(account, &msg, own)
                .unwrap_or_default()
        } else {
            None
        };
        let notice = if let Some(marker) = recalled.as_ref() {
            // Read the official row first. Pending state uses only its existing
            // sealed control receipt, without a copied settled notice column.
            if official_recall(&msg).is_some() {
                official_notice(&msg)
            } else {
                self.retained_recall_notice(account, marker)?
            }
        } else {
            None
        };
        let enrich = (recalled.is_none()
            && crate::message_enrichment::needs_enrichment(&msg, single_message_read))
        .then(|| msg.clone());
        let mut value = crate::profile::normalized_message(account, msg, own, reader.generation())?;
        if let Some(original) = enrich {
            crate::payments::add_saved_status(reader, payments, &original, &mut value);
            self.enrich_normalized(
                account,
                reader,
                &original,
                own,
                single_message_read,
                &mut value,
            );
        }
        if let Some(marker) = recalled {
            value["threadId"] = json!(marker.thread_id);
            value["peerId"] = json!(marker.thread_id);
            value["type"] = json!(10000);
            value["senderId"] = json!(author);
            value["direction"] =
                json!(author
                    .as_deref()
                    .zip(own)
                    .map(|(sender, own)| if sender == own {
                        "outgoing"
                    } else {
                        "incoming"
                    }));
            value["body"] = json!(RECALLED_BODY);
            value["quote"] = Value::Null;
            value["link"] = Value::Null;
            if let Some(object) = value.as_object_mut() {
                object.remove("location");
                object.remove("summary");
                object.remove("miniProgram");
                object.remove("reminder");
                object.remove("chatHistory");
                for field in crate::runtime::message_results::RESULT_FIELDS {
                    object.remove(field);
                }
            }
            value["appMessageType"] = Value::Null;
            value["mentions"] =
                json!({"state":"known","userIds":[],"self":false,"all":false,"source":null});
            value["media"] = json!([]);
            value["recall"] = public_recall(&marker);
            if let Some(notice) = notice {
                value["recall"]["replacementText"] = json!(notice);
            }
        } else if quoted_recalled {
            if let Some(quote) = value["quote"].as_object_mut() {
                quote.retain(|key, _| matches!(key.as_str(), "serverId" | "type"));
                quote.insert("state".into(), json!("recalled"));
            }
        }
        Ok(value)
    }
    pub(crate) fn quote_is_recalled(
        &self,
        account: &str,
        thread: &str,
        server: &str,
        reader: &wechat_profile::ProfileReader,
        own: Option<&str>,
    ) -> Result<bool> {
        if self.store.recall_marker(account, thread, server)?.is_some() {
            return Ok(true);
        }
        for mut original in reader.messages_by_server_id(thread, server, own)? {
            original.peer = Some(thread.into());
            if self.observe_profile_recall(account, &original)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod summary_recall_tests {
    use super::*;
    use wechat_profile::{DecodeState, DecodedField, Message, SourceMessageId};

    fn make_message(server_id: &str, message_type: i64, content: &str) -> Message {
        Message {
            id: SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_synthetic".into(),
                local_id: server_id.into(),
            },
            server_message_id: Some(server_id.into()),
            server_id_signed: None,
            peer: Some("peer".into()),
            sender: Some("peer".into()),
            outgoing: Some(false),
            message_type,
            local_type: message_type.to_string(),
            create_time: 1_700_000_000,
            sort_seq: None,
            content: DecodedField {
                text: Some(content.into()),
                state: DecodeState::Utf8,
                compression_flag: None,
            },
            source: DecodedField {
                text: None,
                state: DecodeState::Null,
                compression_flag: None,
            },
            raw_fields: Default::default(),
        }
    }

    #[test]
    fn direct_and_quoted_recalls_strip_message_summaries() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("account");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let store = std::sync::Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.attach("acct", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("acct", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let reader = core.profile_reader("acct").unwrap();
        core.store
            .record_recall(
                "acct",
                "peer",
                "501",
                None,
                Some(1_700_000_000),
                None,
                "profile_import",
            )
            .unwrap();

        let card = make_message("501", 42, "<msg username='wxid_card' nickname='Alice'/>");
        let recalled = core
            .normalize_recalled("acct", card, Some("self"), &reader)
            .unwrap();
        assert_eq!(recalled["body"], RECALLED_BODY);
        assert!(recalled.get("summary").is_none());

        let quote = make_message(
            "503",
            49,
            "<msg><appmsg><type>57</type><title>Nice</title><refermsg><type>42</type><svrid>501</svrid><fromusr>peer</fromusr><content>&lt;msg username=&quot;wxid_card&quot; nickname=&quot;Alice&quot;/&gt;</content></refermsg></appmsg></msg>",
        );
        let with_recalled_quote = core
            .normalize_recalled("acct", quote, Some("self"), &reader)
            .unwrap();
        assert_eq!(with_recalled_quote["quote"]["state"], "recalled");
        assert!(with_recalled_quote["quote"]
            .get("embeddedSummary")
            .is_none());
        assert!(with_recalled_quote["quote"].get("embeddedText").is_none());

        let partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            "secret lunch plan",
            7,
            12,
        )
        .unwrap();
        let partial_quote = make_message(
            "504",
            49,
            &format!(
                "<msg><appmsg><type>57</type><title>Okay</title><refermsg><type>1</type><svrid>501</svrid><fromusr>peer</fromusr><content>secret lunch plan</content><partialtext><start><![CDATA[{}]]></start><end><![CDATA[{}]]></end><startindex>{}</startindex><endindex>{}</endindex><quotemd5>{}</quotemd5></partialtext></refermsg></appmsg></msg>",
                partial.start, partial.end, partial.start_index, partial.end_index, partial.quote_md5
            ),
        );
        let recalled_partial = core
            .normalize_recalled("acct", partial_quote, Some("self"), &reader)
            .unwrap();
        assert_eq!(recalled_partial["quote"]["state"], "recalled");
        assert!(recalled_partial["quote"].get("partial").is_none());
        assert!(recalled_partial["quote"].get("embeddedText").is_none());
    }
}
