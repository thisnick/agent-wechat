//! Status of transfers and red packets after their message arrived.
//!
//! WeChat doesn't change the original message when a transfer or red packet
//! expires. It sends a `paymsg` system control, and the official client saves
//! the new status in its `general.db` tables and may add a notice to the chat.
//! Mapped from Linux 4.1.13.26 and checked against received transfer controls
//! (25 and 45). A red packet control (70) has not been observed. A form this
//! module doesn't recognize is skipped like any unsupported control.
use crate::downloads::MSG_TYPE_APP;
use crate::quotes::{child, leaf};
use crate::{message_id, Core, MessageSummary, RedPacketStatus, TransferStatus};
use anyhow::Result;
use serde_json::json;
use wechat_profile::{
    Message, ProfileError, ProfileReader, RedPacketRecord, RedPacketUpdate, TransferRecord,
};
use wechat_protocol::wire::AddMessage;

const MAX_XML_BYTES: usize = 128 * 1024;
const MAX_NOTICE_BYTES: usize = 8 * 1024;

fn document(text: &str) -> Option<roxmltree::Document<'_>> {
    if text.len() > MAX_XML_BYTES {
        return None;
    }
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()
}
/// A direct child's text. Missing is empty, as the official client reads it;
/// a repeated or nested element is refused.
fn field(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    if !node.children().any(|n| n.tag_name().name() == name) {
        return Some(String::new());
    }
    child(node, name).and_then(leaf)
}
fn number(node: roxmltree::Node<'_, '_>, name: &str) -> Option<i64> {
    let text = field(node, name)?;
    match text.trim() {
        "" => Some(0),
        text => text.parse().ok(),
    }
}

/// A supported `paymsg` control.
#[derive(Debug, PartialEq)]
pub(crate) enum PaymentControl {
    /// PayMsgType 25 and 45.
    Transfer {
        transfer_id: String,
        /// False for a type 45 control that only carries a notice.
        expired: bool,
        /// Type 25 shows its notice to the payer only.
        payer_only: bool,
        notice: String,
        chats: Vec<String>,
    },
    /// PayMsgType 70.
    RedPacket {
        send_id: String,
        status: i64,
        kind: i64,
        receive_status: i64,
    },
}

pub(crate) fn parse_control(message: &AddMessage) -> Option<PaymentControl> {
    if message.message_type != 10002 {
        return None;
    }
    let text = std::str::from_utf8(&message.content).ok()?;
    // An incoming group control can carry the ordinary "sender:\n" envelope.
    let text = if text.trim_start().starts_with('<') {
        text.trim_start()
    } else if message.peer.ends_with("@chatroom") {
        text.split_once(":\n")?.1.trim_start()
    } else {
        return None;
    };
    let doc = document(text)?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some("paymsg")
    {
        return None;
    }
    let pay = child(root, "paymsg")?;
    match number(pay, "PayMsgType")? {
        kind @ (25 | 45) => {
            let transfer_id = field(pay, "transferid")?.trim().to_owned();
            let expired = kind == 25 || number(pay, "transfer_msg_type")? == 0;
            if transfer_id.is_empty() && expired {
                return None;
            }
            Some(PaymentControl::Transfer {
                transfer_id,
                expired,
                payer_only: kind == 25,
                notice: field(pay, "content")?,
                chats: ["fromusername", "tousername"]
                    .into_iter()
                    .filter_map(|name| field(pay, name))
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect(),
            })
        }
        70 => Some(PaymentControl::RedPacket {
            send_id: field(pay, "SendId")?.trim().to_owned(),
            status: number(pay, "HbStatus")?,
            kind: number(pay, "HbType")?,
            receive_status: number(pay, "ReceiveStatus")?,
        }),
        _ => None,
    }
}

/// The row the official client saves for a transfer notice.
pub(crate) fn notice_row(text: &str) -> Option<String> {
    (!text.trim().is_empty()
        && text.len() <= MAX_NOTICE_BYTES
        && !text.contains("]]>")
        && notice_text(text).is_some())
    .then(|| {
        let mut w = crate::xml_writer::XmlWriter::new();
        w.decl_1_0();
        w.raw("\n");
        w.element("sysmsg", &[("type", "paymsg")], |w| {
            w.cdata_element_xml_1_0("content", text);
        });
        w.into_string()
    })
}
/// A notice's plain text, without the link and icon tags WeChat puts in notices.
pub(crate) fn notice_text(text: &str) -> Option<String> {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let tag = &rest[start + 1..];
        plain.push_str(&rest[..start]);
        if !tag.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '_' | '!')) {
            return None;
        }
        rest = &tag[tag.find('>')? + 1..];
    }
    plain.push_str(rest);
    crate::profile::plain_system_notice(plain.trim()).map(str::to_owned)
}
/// The text of a stored payment notice (type 10000, `<sysmsg type="paymsg">`).
pub(crate) fn stored_notice(content: &str) -> Option<String> {
    let doc = document(content.trim_start())?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some("paymsg")
    {
        return None;
    }
    notice_text(&leaf(child(root, "content")?)?)
}

#[derive(Debug)]
pub(crate) struct TransferFields {
    pub(crate) id: String,
    transaction_id: String,
    pub(crate) status: i64,
    pub(crate) payer: String,
    pub(crate) receiver: String,
    begin: i64,
    pub(crate) invalid: i64,
    /// `<attach>`, which the service wants back when the transfer is queried
    /// or accepted.
    pub(crate) attach: String,
}
#[derive(Debug)]
pub(crate) struct RedPacketFields {
    pub(crate) native_url: String,
    pub(crate) send_id: String,
    pub(crate) channel_id: String,
    pub(crate) scene: i64,
}
#[derive(Debug)]
enum PaymentFields {
    Transfer(TransferFields),
    RedPacket(RedPacketFields),
}
/// A payment found in a message by `Core::payment_in`.
pub(crate) struct PaymentMessage(PaymentFields);
fn payment_fields(body: &str) -> Option<PaymentFields> {
    if !body.contains("<wcpayinfo") {
        return None;
    }
    let doc = document(body.trim_start())?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" {
        return None;
    }
    let app = child(root, "appmsg")?;
    let pay = child(app, "wcpayinfo")?;
    let text = |name| field(pay, name).map(|value| value.trim().to_owned());
    match leaf(child(app, "type")?)?.trim() {
        "2000" => {
            let id = text("transferid")?;
            (!id.is_empty()).then_some(())?;
            Some(PaymentFields::Transfer(TransferFields {
                id,
                transaction_id: text("transcationid")?,
                status: number(pay, "paysubtype")?,
                payer: text("payer_username")?,
                receiver: text("receiver_username")?,
                begin: number(pay, "begintransfertime")?,
                invalid: number(pay, "invalidtime")?,
                attach: text("attach")?,
            }))
        }
        "2001" => {
            let native_url = text("nativeurl")?;
            let query = native_url.split_once('?')?.1;
            let send_id = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("sendid="))
                .filter(|id| !id.is_empty())?
                .to_owned();
            let channel_id = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("channelid="))
                .unwrap_or_default()
                .to_owned();
            Some(PaymentFields::RedPacket(RedPacketFields {
                send_id,
                channel_id,
                scene: number(pay, "sceneid")?,
                native_url,
            }))
        }
        _ => None,
    }
}
fn transfer_record(
    fields: TransferFields,
    session: &str,
    sender: &str,
    to: &str,
    server: u64,
    time: i64,
) -> TransferRecord {
    // A direct transfer doesn't name its payer. A request comes from the
    // payer; a receipt or refund comes from the receiver.
    let (payer, receiver) = if !fields.payer.is_empty() {
        (fields.payer, fields.receiver)
    } else if matches!(fields.status, 1 | 2 | 7) {
        (sender.to_owned(), to.to_owned())
    } else {
        (to.to_owned(), sender.to_owned())
    };
    let first = payer == sender;
    TransferRecord {
        transfer_id: fields.id,
        transaction_id: fields.transaction_id,
        message_server_id: if first { server } else { 0 },
        second_message_server_id: if first { 0 } else { server },
        session: session.to_owned(),
        status: fields.status,
        receiver,
        payer,
        begin_time: fields.begin,
        modified_time: time,
        invalid_time: fields.invalid,
    }
}

fn message_body(message: &Message) -> Option<&str> {
    Some(crate::message_summary::strip_group_sender_prefix(
        message.peer.as_deref(),
        message.sender.as_deref(),
        message.content.text.as_deref()?,
    ))
}
fn red_packet_status(record: &RedPacketRecord, group: bool, own: bool) -> Option<RedPacketStatus> {
    let received = record.receive_status == 2;
    match record.status {
        6 => Some(RedPacketStatus::Expired),
        5 if !received => Some(RedPacketStatus::Expired),
        3 | 5 if received => Some(RedPacketStatus::Opened),
        4 if received || (!group && !own) => Some(RedPacketStatus::Opened),
        4 => Some(RedPacketStatus::AllOpened),
        // The initial status only says the message arrived.
        _ => None,
    }
}
/// The saved statuses of the payment messages on one page, read with one
/// query per table instead of one per message.
#[derive(Default)]
pub(crate) struct PaymentStatuses {
    transfers: std::collections::BTreeMap<String, TransferRecord>,
    red_packets: std::collections::BTreeMap<u64, RedPacketRecord>,
}

impl PaymentStatuses {
    /// Read the saved statuses of the payment messages among `messages`. A
    /// table that can't be read leaves those messages with their XML status.
    pub(crate) fn load(reader: &ProfileReader, messages: &[Message]) -> Self {
        let mut transfers = std::collections::BTreeSet::new();
        let mut red_packets = std::collections::BTreeSet::new();
        for message in messages.iter().filter(|message| payment_message(message)) {
            match message_body(message).and_then(payment_fields) {
                Some(PaymentFields::Transfer(fields)) => {
                    transfers.insert(fields.id);
                }
                Some(PaymentFields::RedPacket(_)) => {
                    if let Some(server) = message.server_message_id.as_deref() {
                        red_packets.extend(server.parse::<u64>().ok());
                    }
                }
                None => {}
            }
        }
        let transfers: Vec<_> = transfers.into_iter().collect();
        let red_packets: Vec<_> = red_packets.into_iter().collect();
        Self {
            transfers: reader.transfer_records(&transfers).unwrap_or_default(),
            red_packets: reader.red_packet_records(&red_packets).unwrap_or_default(),
        }
    }
}

impl PaymentStatuses {
    /// The saved status of one message, read with the single-row readers.
    fn for_message(reader: &ProfileReader, message: &Message) -> Self {
        let mut statuses = Self::default();
        match message_body(message).and_then(payment_fields) {
            Some(PaymentFields::Transfer(fields)) => {
                if let Ok(Some(record)) = reader.transfer_record(&fields.id) {
                    statuses.transfers.insert(fields.id, record);
                }
            }
            Some(PaymentFields::RedPacket(_)) => {
                let server = message.server_message_id.as_deref();
                if let Some(server) = server.and_then(|server| server.parse::<u64>().ok()) {
                    if let Ok(Some(record)) = reader.red_packet_record(server) {
                        statuses.red_packets.insert(server, record);
                    }
                }
            }
            None => {}
        }
        statuses
    }
}

/// Replace a payment message's status with the saved one, from a page's batch
/// when there is one, or read for this message alone.
pub(crate) fn add_saved_status(
    reader: &ProfileReader,
    page: Option<&PaymentStatuses>,
    message: &Message,
    value: &mut serde_json::Value,
) {
    if !payment_message(message) {
        return;
    }
    match page {
        Some(statuses) => apply_saved_status(statuses, message, value),
        None => apply_saved_status(
            &PaymentStatuses::for_message(reader, message),
            message,
            value,
        ),
    }
}

/// The saved status of a payment message, when it's newer evidence than the
/// message's own XML. A saved pending status adds nothing to the XML.
fn saved_status(
    statuses: &PaymentStatuses,
    message: &Message,
    summary: &mut MessageSummary,
) -> Option<()> {
    let server: u64 = message.server_message_id.as_deref()?.parse().ok()?;
    match summary {
        MessageSummary::Transfer { status, .. } => {
            let PaymentFields::Transfer(fields) = payment_fields(message_body(message)?)? else {
                return None;
            };
            let record = statuses.transfers.get(&fields.id)?;
            if ![record.message_server_id, record.second_message_server_id].contains(&server) {
                return None;
            }
            *status = match record.status {
                2 => TransferStatus::Expired,
                3 => TransferStatus::Accepted,
                4 => TransferStatus::Rejected,
                5 => TransferStatus::AcceptedDelayed,
                _ => return None,
            };
            Some(())
        }
        MessageSummary::RedPacket { status, .. } => {
            let record = statuses.red_packets.get(&server)?;
            *status = red_packet_status(
                record,
                message
                    .peer
                    .as_deref()
                    .is_some_and(|peer| peer.ends_with("@chatroom")),
                message.outgoing == Some(true),
            )?;
            Some(())
        }
        _ => None,
    }
}
/// The transfer a stored transfer message carries.
pub(crate) fn stored_transfer(message: &Message) -> Option<TransferFields> {
    if message.message_type != MSG_TYPE_APP || message.local_type.parse::<u64>().ok()? >> 32 != 2000
    {
        return None;
    }
    match payment_fields(message_body(message)?)? {
        PaymentFields::Transfer(fields) => Some(fields),
        PaymentFields::RedPacket(_) => None,
    }
}
/// The red packet a stored `49/2001` message carries.
pub(crate) fn stored_red_packet(message: &Message) -> Option<RedPacketFields> {
    if message.message_type != MSG_TYPE_APP || message.local_type.parse::<u64>().ok()? >> 32 != 2001
    {
        return None;
    }
    match payment_fields(message_body(message)?)? {
        PaymentFields::RedPacket(fields) => Some(fields),
        PaymentFields::Transfer(_) => None,
    }
}
/// Whether a message row is a transfer or red packet.
pub(crate) fn payment_message(message: &Message) -> bool {
    message.message_type == MSG_TYPE_APP
        && matches!(
            message.local_type.parse::<u64>().map(|value| value >> 32),
            Ok(2000 | 2001)
        )
}
/// Replace a payment message's status with the saved one.
fn apply_saved_status(
    statuses: &PaymentStatuses,
    message: &Message,
    value: &mut serde_json::Value,
) {
    let Ok(mut summary) = serde_json::from_value::<MessageSummary>(value["summary"].clone()) else {
        return;
    };
    if saved_status(statuses, message, &mut summary).is_some() {
        value["body"] = json!(summary.fallback_body());
        value["summary"] = json!(summary);
    }
}

pub(crate) enum PaymentOutcome {
    /// Nothing more to do.
    Done,
    /// Save this content as a type 10000 notice with the control's envelope.
    Notice(String),
    /// Part of the control can't be applied; skip it, keeping its bytes.
    Unsupported,
}
/// The result of saving a payment status, or None after a profile problem. The
/// status is an addition to messages that are already saved, so it must not
/// hold the sync batch; a later receipt or expiry recovers it from the saved
/// messages. Announcing a transfer and saving a notice use the ordinary message
/// databases and keep their errors, so the batch retries.
fn recorded<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error)
            if error
                .chain()
                .any(|cause| cause.is::<ProfileError>() || cause.is::<std::io::Error>()) =>
        {
            Ok(None)
        }
        result => result.map(Some),
    }
}

impl Core {
    /// The payment an app message carries, for `record_payment_message`.
    /// Other messages carry none.
    pub(crate) fn payment_in(message: &AddMessage, body: &[u8]) -> Option<PaymentMessage> {
        if i64::from(message.message_type) != MSG_TYPE_APP {
            return None;
        }
        let fields = std::str::from_utf8(body).ok().and_then(payment_fields)?;
        Some(PaymentMessage(fields))
    }
    /// Save a projected transfer or red packet message's initial status.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_payment_message(
        &self,
        account: &str,
        message: &AddMessage,
        sender: &str,
        payment: PaymentMessage,
        own: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        let PaymentMessage(fields) = payment;
        let saved =
            recorded(self.save_payment_message(account, message, sender, fields, own, receipt))?;
        if let Some(Some((saved, server))) = saved {
            self.announce_transfer(account, &saved, Some(server), own, receipt, origin)?;
        }
        Ok(())
    }
    /// Returns a transfer whose other message may show a new status, and this
    /// message's server ID.
    fn save_payment_message(
        &self,
        account: &str,
        message: &AddMessage,
        sender: &str,
        fields: PaymentFields,
        own: &str,
        receipt: &str,
    ) -> Result<Option<(TransferRecord, u64)>> {
        let Some(server) = message
            .server_message_id
            .as_deref()
            .and_then(|id| id.parse().ok())
        else {
            return Ok(None);
        };
        match fields {
            PaymentFields::Transfer(fields) => {
                let expired_pending = matches!(fields.status, 0 | 1 | 5 | 7)
                    && fields.invalid <= chrono::Utc::now().timestamp();
                if expired_pending {
                    return Ok(None);
                }
                let record = transfer_record(
                    fields,
                    &message.peer,
                    sender,
                    if message.outgoing { &message.peer } else { own },
                    server,
                    message.created_at as i64,
                );
                self.ensure_request_database(account, receipt)?;
                let (location, keys) = self.profile_location_keys(account)?;
                let options = self.write_options(account, receipt)?;
                if let Some(mut saved) =
                    wechat_profile::apply_transfer_record(&location, &keys, &record, &options)?
                {
                    if saved.message_server_id == 0 {
                        // The request was saved without a status: before this
                        // was recorded, or already past its deadline.
                        saved = self
                            .recover_transfer(
                                account,
                                &saved.transfer_id,
                                std::slice::from_ref(&message.peer),
                                own,
                                receipt,
                            )?
                            .unwrap_or(saved);
                    }
                    return Ok(Some((saved, server)));
                }
            }
            PaymentFields::RedPacket(fields) => {
                let group = message.peer.ends_with("@chatroom");
                if fields.scene != 1002
                    || (!group && (message.peer.contains('@') || message.peer.starts_with("gh_")))
                {
                    return Ok(None);
                }
                self.ensure_request_database(account, receipt)?;
                let (location, keys) = self.profile_location_keys(account)?;
                wechat_profile::apply_red_packet_record(
                    &location,
                    &keys,
                    &RedPacketRecord {
                        message_server_id: server,
                        session: message.peer.clone(),
                        sender: sender.to_owned(),
                        native_url: fields.native_url,
                        send_id: fields.send_id,
                        scene: fields.scene,
                        status: 1,
                        kind: 0,
                        receive_status: 0,
                    },
                    &self.write_options(account, receipt)?,
                )?;
            }
        }
        Ok(None)
    }

    /// Apply a `paymsg` control's status and notice. The status of a red
    /// packet this account sent follows the official client, which can read
    /// a repeated update differently from the first.
    pub(crate) fn apply_payment_control(
        &self,
        account: &str,
        message: &AddMessage,
        control: PaymentControl,
        own: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<PaymentOutcome> {
        match control {
            PaymentControl::RedPacket {
                send_id,
                status,
                kind,
                receive_status,
            } => {
                let update = || {
                    self.ensure_request_database(account, receipt)?;
                    let (location, keys) = self.profile_location_keys(account)?;
                    Ok(wechat_profile::apply_red_packet_update(
                        &location,
                        &keys,
                        &send_id,
                        own,
                        RedPacketUpdate {
                            status,
                            kind,
                            receive_status,
                        },
                        &self.write_options(account, receipt)?,
                    )?)
                };
                let Some(saved) = recorded(update())? else {
                    return Ok(PaymentOutcome::Unsupported);
                };
                if let Some(saved) = saved {
                    // A profile error here isn't retried: a second update of
                    // this account's own red packet can be read differently
                    // from the first. A failing sidecar store also can't save
                    // the receipt, so that retry is unavoidable.
                    recorded(self.announce_payment(
                        account,
                        &saved.session,
                        saved.message_server_id,
                        saved.sender == own,
                        receipt,
                        origin,
                    ))?;
                }
                Ok(PaymentOutcome::Done)
            }
            PaymentControl::Transfer {
                transfer_id,
                expired,
                payer_only,
                notice,
                mut chats,
            } => {
                let mut saved = None;
                if expired {
                    chats.insert(0, message.peer.clone());
                    chats.retain(|chat| chat != own);
                    chats.dedup();
                    let Some(row) = recorded(self.expire_transfer(
                        account,
                        &transfer_id,
                        &chats,
                        own,
                        receipt,
                    ))?
                    else {
                        return Ok(PaymentOutcome::Unsupported);
                    };
                    saved = row;
                    if let Some(saved) = &saved {
                        self.announce_transfer(account, saved, None, own, receipt, origin)?;
                    }
                }
                if payer_only && saved.is_none_or(|saved| saved.payer != own) {
                    return Ok(PaymentOutcome::Done);
                }
                if notice.trim().is_empty() {
                    return Ok(PaymentOutcome::Done);
                }
                let (Some(row), Some(server), Some(sequence)) = (
                    notice_row(&notice),
                    message.server_message_id.as_deref(),
                    message.server_sequence,
                ) else {
                    // The status above is applied; keep the notice's bytes.
                    return Ok(PaymentOutcome::Unsupported);
                };
                self.clear_unsafe_projection_for_sync_lookup(
                    account,
                    receipt,
                    &message.peer,
                    server,
                    Some(own),
                )?;
                let (location, keys) = self.profile_location_keys(account)?;
                let options = self.write_options(account, receipt)?;
                let Some(source) = wechat_profile::find_projected_message(
                    &location,
                    &keys,
                    &message.peer,
                    server,
                    &options,
                )?
                else {
                    return Ok(PaymentOutcome::Notice(row));
                };
                let stored = self
                    .profile_reader_owned(account)?
                    .message(&source, Some(own))?;
                let text = stored.content.text.as_deref().unwrap_or_default();
                let started = self
                    .store
                    .runtime(account, &format!("{receipt}:message-started"))?
                    .is_some();
                if started && text == row && stored.create_time == message.created_at as i64 {
                    return Ok(PaymentOutcome::Notice(row));
                }
                // One transfer's reminders and expiry notice (type 45) share a
                // message ID. The official client keeps the first and drops
                // the rest; by owner decision (2026-11-30) the row here takes
                // the latest notice's text, in its original place.
                if stored.message_type == 10000
                    && stored_notice(text).is_some()
                    && wechat_profile::apply_payment_notice_update(
                        &location,
                        &keys,
                        &source,
                        &message.peer,
                        sequence.into(),
                        &row,
                        &stored_notice(&row).unwrap_or_default(),
                        &options,
                    )?
                {
                    let id = message_id(&source)?;
                    self.store.append_event_once(
                        account,
                        &format!("payment-updated:{receipt}:{id}"),
                        &crate::MessageUpdatedEvent {
                            change: Some(crate::MessageChange::PaymentStatusChanged),
                            direction: crate::MessageDirection::of(message.outgoing),
                            message_id: id.clone(),
                            origin: origin.to_owned(),
                            thread_id: message.peer.clone(),
                        },
                    )?;
                }
                Ok(PaymentOutcome::Done)
            }
        }
    }
    /// Mark a transfer expired, recording it from its own messages if needed.
    fn expire_transfer(
        &self,
        account: &str,
        transfer_id: &str,
        chats: &[String],
        own: &str,
        receipt: &str,
    ) -> Result<Option<TransferRecord>> {
        self.ensure_request_database(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        let expire =
            || wechat_profile::apply_transfer_expired(&location, &keys, transfer_id, &options);
        let saved = expire()?;
        if saved.as_ref().is_some_and(|row| row.message_server_id != 0) {
            return Ok(saved);
        }
        // A transfer received already past its deadline isn't recorded. The
        // official client records it when its bubble is shown, after asking
        // the server; here its own messages are enough.
        self.recover_transfer(account, transfer_id, chats, own, receipt)?;
        Ok(expire()?)
    }
    /// Record a transfer from its own saved messages.
    pub(crate) fn recover_transfer(
        &self,
        account: &str,
        transfer_id: &str,
        chats: &[String],
        own: &str,
        receipt: &str,
    ) -> Result<Option<TransferRecord>> {
        for chat in chats {
            // Read first: the reader is released before the profile is written.
            let records: Vec<_> = self
                .profile_reader_owned(account)?
                .recent_transfer_messages(chat, Some(own))?
                .iter()
                .rev()
                .filter_map(|message| {
                    let PaymentFields::Transfer(fields) =
                        message_body(message).and_then(payment_fields)?
                    else {
                        return None;
                    };
                    (fields.id == transfer_id).then_some(())?;
                    Some(transfer_record(
                        fields,
                        chat,
                        message.sender.as_deref()?,
                        if message.outgoing == Some(true) {
                            chat
                        } else {
                            own
                        },
                        message.server_message_id.as_deref()?.parse().ok()?,
                        message.create_time,
                    ))
                })
                .collect();
            let mut saved = None;
            for record in records {
                let (location, keys) = self.profile_location_keys(account)?;
                let row = wechat_profile::apply_transfer_record(
                    &location,
                    &keys,
                    &record,
                    &self.write_options(account, receipt)?,
                )?;
                saved = row.or(saved);
            }
            if saved.is_some() {
                return Ok(saved);
            }
        }
        Ok(None)
    }
    /// Tell clients the transfer's saved messages show a new status.
    pub(crate) fn announce_transfer(
        &self,
        account: &str,
        saved: &TransferRecord,
        except: Option<u64>,
        own: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        for (server, outgoing) in [
            (saved.message_server_id, saved.payer == own),
            (saved.second_message_server_id, saved.payer != own),
        ] {
            if server != 0 && except != Some(server) {
                self.announce_payment(account, &saved.session, server, outgoing, receipt, origin)?;
            }
        }
        Ok(())
    }
    pub(crate) fn announce_payment(
        &self,
        account: &str,
        session: &str,
        server: u64,
        outgoing: bool,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let found = wechat_profile::find_projected_message(
            &location,
            &keys,
            session,
            &server.to_string(),
            &self.write_options(account, receipt)?,
        );
        let source = match found {
            Ok(Some(source)) => source,
            // The saved row names no usable chat or an ambiguous message.
            Ok(None) | Err(ProfileError::InvalidMetadata) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let id = message_id(&source)?;
        self.store.append_event_once(
            account,
            &format!("payment-updated:{receipt}:{id}"),
            &crate::MessageUpdatedEvent {
                change: Some(crate::MessageChange::PaymentStatusChanged),
                direction: crate::MessageDirection::of(outgoing),
                message_id: id.clone(),
                origin: origin.to_owned(),
                thread_id: session.to_owned(),
            },
        )?;
        Ok(())
    }
}
