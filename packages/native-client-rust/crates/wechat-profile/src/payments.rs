//! Payment status kept by the official client in `general.db`: `transferTable`
//! for transfers and `redEnvelopeTable` for red packets. Message rows keep the
//! XML they arrived with; these tables hold what later notices changed.
use crate::{
    writer::{find_database, open_write},
    KeyFile, Message, ProfileError, ProfileLocation, ProfileReader, Result, SourceMessageId,
    WriteOptions,
};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::BTreeMap;

const TRANSFER_COLUMNS: &[(&str, &str)] = &[
    ("transfer_id", "TEXT"),
    ("transcation_id", "TEXT"),
    ("message_server_id", "INTEGER"),
    ("second_message_server_id", "INTEGER"),
    ("session_name", "TEXT"),
    ("pay_sub_type", "INTEGER"),
    ("pay_receiver", "TEXT"),
    ("pay_payer", "TEXT"),
    ("begin_transfer_time", "INTEGER"),
    ("last_modified_time", "INTEGER"),
    ("invalid_time", "INTEGER"),
    ("last_update_time", "INTEGER"),
    ("delay_confirm_flag", "INTEGER"),
    ("bubble_clicked_flag", "INTEGER"),
];
const RED_PACKET_COLUMNS: &[(&str, &str)] = &[
    ("message_server_id", "INTEGER"),
    ("session_name", "TEXT"),
    ("sender_user_name", "TEXT"),
    ("native_url", "TEXT"),
    ("send_id", "TEXT"),
    ("scene_id", "INTEGER"),
    ("hb_status", "INTEGER"),
    ("hb_type", "INTEGER"),
    ("receive_status", "INTEGER"),
];
/// Stored transfer status that means the transfer expired.
pub const TRANSFER_EXPIRED: i64 = 2;
const TRANSFER_LOCAL_TYPE: i64 = (2000 << 32) | 49;
const MAX_TRANSFER_LOOKBACK: usize = 200;
/// The most transfers or red packets one batch read takes or returns.
pub const MAX_PAYMENT_BATCH: usize = 500;
/// Stored statuses of a transfer still waiting for its receiver: the set the
/// official client counts as pending. Status 5 (accepted, the money arrives
/// later) is already accepted, so it isn't pending.
const PENDING_TRANSFER_STATUSES: &str = "(0,1,7)";

/// Which of an account's transfers to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferSide {
    /// Transfers the account sent.
    Sent,
    /// Transfers sent to the account.
    Received,
    /// Both.
    Either,
}

/// A transfer's stored status and the messages it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferRecord {
    /// Transfer identity shared by the request and its receipt. Private.
    pub transfer_id: String,
    /// Payment transaction identity. Private.
    pub transaction_id: String,
    /// Unsigned server ID of the payer's message, or 0 when not known.
    pub message_server_id: u64,
    /// Unsigned server ID of the receiver's receipt or refund, or 0 when not known.
    pub second_message_server_id: u64,
    /// Conversation that holds the messages.
    pub session: String,
    /// Stored `paysubtype` status value.
    pub status: i64,
    /// Account the transfer is for.
    pub receiver: String,
    /// Account that sent the money.
    pub payer: String,
    /// Time the transfer was started, in seconds.
    pub begin_time: i64,
    /// Time the status last changed, in seconds.
    pub modified_time: i64,
    /// Time the transfer stops being claimable, in seconds.
    pub invalid_time: i64,
}
/// A red packet's stored status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedPacketRecord {
    /// Unsigned server ID of the red packet message.
    pub message_server_id: u64,
    /// Conversation that holds the message.
    pub session: String,
    /// Account that sent the red packet.
    pub sender: String,
    /// Red packet link from the message. Private.
    pub native_url: String,
    /// Red packet identity from that link. Private.
    pub send_id: String,
    /// Scene value from the message.
    pub scene: i64,
    /// Server status of the red packet.
    pub status: i64,
    /// Red packet type reported with a status update, or 0 before one.
    pub kind: i64,
    /// This account's receive status.
    pub receive_status: i64,
}
/// Status values carried by a red packet update.
#[derive(Clone, Copy, Debug)]
pub struct RedPacketUpdate {
    /// Server status of the red packet.
    pub status: i64,
    /// Red packet type.
    pub kind: i64,
    /// This account's receive status.
    pub receive_status: i64,
}

fn check(db: &Connection, relative: &str, table: &str, expected: &[(&str, &str)]) -> Result<bool> {
    let Some(schema) = crate::schema::inspect_named_table(db, table)? else {
        return Ok(false);
    };
    if schema.columns.len() != expected.len()
        || !schema.triggers.is_empty()
        || !expected.iter().enumerate().all(|(index, (name, kind))| {
            schema.columns.iter().any(|column| {
                column.name == *name
                    && column.declared_type.eq_ignore_ascii_case(kind)
                    && column.primary_key_position == i64::from(index == 0)
                    && !column.not_null
                    && column.hidden == 0
                    && column.default_sql.is_none()
            })
        })
    {
        return Err(ProfileError::UnsupportedSchema(relative.into()));
    }
    Ok(true)
}
fn open(location: &ProfileLocation, keys: &KeyFile, options: &WriteOptions) -> Result<Connection> {
    crate::projection::ownership(location, keys, options)?;
    let relative = find_database(location, "general.db")?;
    let db = open_write(location, &relative, keys, options.allow_plaintext)?;
    let tables = [
        ("transferTable", TRANSFER_COLUMNS),
        ("redEnvelopeTable", RED_PACKET_COLUMNS),
    ];
    let mut present = true;
    for (table, columns) in tables {
        present &= check(&db, &relative, table, columns)?;
    }
    if !present {
        // The official client creates both tables with this exact layout when
        // it opens the database. Profiles created here before agent-wechat
        // recorded payment status don't have them yet. Only add them beside
        // the friend-request table this build knows.
        if crate::schema::inspect_named_table(&db, "FMessageTable")?.is_none() {
            return Err(ProfileError::UnsupportedSchema(relative));
        }
        db.execute_batch(&format!(
            "BEGIN IMMEDIATE;{}COMMIT;",
            include_str!("layout/general_payments.sql")
        ))?;
    }
    Ok(db)
}
fn private_id(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(())
}
const TRANSFER_SELECT: &str = "SELECT transfer_id,transcation_id,message_server_id,second_message_server_id,session_name,pay_sub_type,pay_receiver,pay_payer,begin_transfer_time,last_modified_time,invalid_time FROM transferTable WHERE ";
fn transfer_row(row: &Row<'_>) -> rusqlite::Result<TransferRecord> {
    let text =
        |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(index)?.unwrap_or_default());
    let number = |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(index)?.unwrap_or(0));
    Ok(TransferRecord {
        transfer_id: text(0)?,
        transaction_id: text(1)?,
        message_server_id: number(2)? as u64,
        second_message_server_id: number(3)? as u64,
        session: text(4)?,
        status: number(5)?,
        receiver: text(6)?,
        payer: text(7)?,
        begin_time: number(8)?,
        modified_time: number(9)?,
        invalid_time: number(10)?,
    })
}
fn read_transfer(db: &Connection, transfer_id: &str) -> Result<Option<TransferRecord>> {
    Ok(db
        .query_row(
            &format!("{TRANSFER_SELECT}transfer_id=?1"),
            [transfer_id],
            transfer_row,
        )
        .optional()?)
}
const RED_PACKET_SELECT: &str = "SELECT message_server_id,session_name,sender_user_name,native_url,send_id,scene_id,hb_status,hb_type,receive_status FROM redEnvelopeTable WHERE ";
fn red_packet_row(row: &Row<'_>) -> rusqlite::Result<RedPacketRecord> {
    let text =
        |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(index)?.unwrap_or_default());
    let number = |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(index)?.unwrap_or(0));
    Ok(RedPacketRecord {
        message_server_id: number(0)? as u64,
        session: text(1)?,
        sender: text(2)?,
        native_url: text(3)?,
        send_id: text(4)?,
        scene: number(5)?,
        status: number(6)?,
        kind: number(7)?,
        receive_status: number(8)?,
    })
}

/// Record a transfer message's status, as the official client does when it
/// saves the message: a new transfer is inserted, the other side's message
/// completes the row, and anything else leaves it alone. Returns the row when
/// it holds this message, including on a replay, or None when another message
/// holds its place. The caller decides whether an
/// already invalid pending transfer is recorded.
pub fn apply_transfer_record(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &TransferRecord,
    options: &WriteOptions,
) -> Result<Option<TransferRecord>> {
    private_id(&input.transfer_id)?;
    crate::projection::identity(&input.session)?;
    let first = input.message_server_id != 0;
    if first == (input.second_message_server_id != 0) {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    match read_transfer(&tx, &input.transfer_id)? {
        None => {
            tx.execute(
                "INSERT INTO transferTable(transfer_id,transcation_id,message_server_id,second_message_server_id,session_name,pay_sub_type,pay_receiver,pay_payer,begin_transfer_time,last_modified_time,invalid_time,last_update_time,delay_confirm_flag,bubble_clicked_flag) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?10,0,0)",
                params![
                    input.transfer_id,
                    input.transaction_id,
                    input.message_server_id as i64,
                    input.second_message_server_id as i64,
                    input.session,
                    input.status,
                    input.receiver,
                    input.payer,
                    input.begin_time,
                    input.modified_time,
                    input.invalid_time
                ],
            )?;
        }
        Some(old) if old.second_message_server_id == 0 && !first => {
            tx.execute(
                "UPDATE transferTable SET second_message_server_id=?2,pay_sub_type=?3,last_modified_time=?4,last_update_time=?4 WHERE transfer_id=?1",
                params![
                    input.transfer_id,
                    input.second_message_server_id as i64,
                    input.status,
                    input.modified_time
                ],
            )?;
        }
        Some(old) if old.message_server_id == 0 && first => {
            tx.execute(
                "UPDATE transferTable SET message_server_id=?2 WHERE transfer_id=?1",
                params![input.transfer_id, input.message_server_id as i64],
            )?;
        }
        Some(old)
            if if first {
                old.message_server_id == input.message_server_id
            } else {
                old.second_message_server_id == input.second_message_server_id
            } => {}
        Some(_) => return Ok(None),
    }
    let row = read_transfer(&tx, &input.transfer_id)?;
    tx.commit()?;
    Ok(row)
}
/// Mark a recorded transfer expired. Returns None when it isn't recorded; no
/// row is created. Only the status column changes.
pub fn apply_transfer_expired(
    location: &ProfileLocation,
    keys: &KeyFile,
    transfer_id: &str,
    options: &WriteOptions,
) -> Result<Option<TransferRecord>> {
    private_id(transfer_id)?;
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE transferTable SET pay_sub_type=?2 WHERE transfer_id=?1",
        params![transfer_id, TRANSFER_EXPIRED],
    )?;
    let row = read_transfer(&tx, transfer_id)?;
    tx.commit()?;
    Ok(row)
}
/// A transfer's status as the WeChat Pay service reported it to a query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferQueryUpdate {
    /// Stored `paysubtype` status value for the reported status.
    pub status: i64,
    /// Time the service says the status last changed, in seconds.
    pub modified_time: i64,
    /// Time of the query, in seconds.
    pub updated_time: i64,
    /// The service's delayed-arrival flag.
    pub delay_confirm_flag: i64,
}

/// Save a transfer's queried status as the official client does after
/// opening a transfer, accepting or refusing it: the status, both times and
/// the delayed-arrival flag, and the transfer marked as opened. Returns None
/// when the transfer isn't recorded; no row is created.
pub fn apply_transfer_query(
    location: &ProfileLocation,
    keys: &KeyFile,
    transfer_id: &str,
    update: TransferQueryUpdate,
    options: &WriteOptions,
) -> Result<Option<TransferRecord>> {
    private_id(transfer_id)?;
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE transferTable SET pay_sub_type=?2,last_modified_time=?3,last_update_time=?4,delay_confirm_flag=?5,bubble_clicked_flag=1 WHERE transfer_id=?1",
        params![
            transfer_id,
            update.status,
            update.modified_time,
            update.updated_time,
            update.delay_confirm_flag
        ],
    )?;
    let row = read_transfer(&tx, transfer_id)?;
    tx.commit()?;
    Ok(row)
}
/// Record a received or sent red packet message with the official initial
/// status. An existing row is left alone.
pub fn apply_red_packet_record(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &RedPacketRecord,
    options: &WriteOptions,
) -> Result<()> {
    private_id(&input.send_id)?;
    crate::projection::identity(&input.session)?;
    if input.message_server_id == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let db = open(location, keys, options)?;
    db.execute(
        "INSERT OR IGNORE INTO redEnvelopeTable(message_server_id,session_name,sender_user_name,native_url,send_id,scene_id,hb_status,hb_type,receive_status) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            input.message_server_id as i64,
            input.session,
            input.sender,
            input.native_url,
            input.send_id,
            input.scene,
            input.status,
            input.kind,
            input.receive_status
        ],
    )?;
    Ok(())
}
/// Apply a red packet status update to the recorded message with this send
/// ID. Returns the updated row, or None when it isn't recorded.
pub fn apply_red_packet_update(
    location: &ProfileLocation,
    keys: &KeyFile,
    send_id: &str,
    own: &str,
    update: RedPacketUpdate,
    options: &WriteOptions,
) -> Result<Option<RedPacketRecord>> {
    private_id(send_id)?;
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    let Some(old) = tx
        .query_row(
            &format!("{RED_PACKET_SELECT}send_id=?1 LIMIT 1"),
            [send_id],
            red_packet_row,
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut receive = update.receive_status;
    if old.kind == 0 && old.sender == own {
        receive = 1;
    }
    if receive == 0 {
        receive = old.receive_status;
    }
    // A fully claimed red packet stays claimed.
    let status = if old.status == 4 { 4 } else { update.status };
    tx.execute(
        "UPDATE redEnvelopeTable SET hb_status=?2,hb_type=?3,receive_status=?4 WHERE message_server_id=?1",
        params![old.message_server_id as i64, status, update.kind, receive],
    )?;
    tx.commit()?;
    Ok(Some(RedPacketRecord {
        status,
        kind: update.kind,
        receive_status: receive,
        ..old
    }))
}
/// Save a red packet status returned by `receivewxhb`, `openwxhb` or
/// `qrydetailwxhb` in `general.db`'s `redEnvelopeTable`, inserting the
/// message's row if it was not yet recorded.
///
/// Follows the official client's CGI writeback merge while guarding against
/// partial replies that omit status fields: a direct (`kind == 0`) red packet
/// sent by `own` records `receive_status = 1`, a stored `receive_status == 2`
/// (claimed) is never downgraded, a non-zero stored `receive_status` is not
/// overwritten by `0`, a positive stored `status` or `kind` is not cleared by
/// `0`, and a stored `status == 4` (all claimed) stays `4`. Replaying the same
/// update is idempotent in one transaction. The caller holds exclusive write
/// access to the profile and supplies the verified message metadata.
pub fn apply_red_packet_action_update(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &RedPacketRecord,
    own: &str,
    options: &WriteOptions,
) -> Result<RedPacketRecord> {
    private_id(&input.send_id)?;
    crate::projection::identity(&input.session)?;
    if input.message_server_id == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    let existing = tx
        .query_row(
            &format!("{RED_PACKET_SELECT}message_server_id=?1"),
            [input.message_server_id as i64],
            red_packet_row,
        )
        .optional()?;
    let saved = match existing {
        Some(old) => {
            let sender = if old.sender.is_empty() {
                input.sender.as_str()
            } else {
                old.sender.as_str()
            };
            let kind = if input.kind > 0 { input.kind } else { old.kind };
            let status = if old.status == 4 {
                4
            } else if input.status > 0 {
                input.status
            } else {
                old.status
            };
            let receive = if old.receive_status == 2 {
                2
            } else {
                let mut value = input.receive_status;
                if kind == 0 && sender == own {
                    value = 1;
                }
                if value == 0 {
                    old.receive_status
                } else {
                    value
                }
            };
            tx.execute(
                "UPDATE redEnvelopeTable SET hb_status=?2,hb_type=?3,receive_status=?4 \
                 WHERE message_server_id=?1",
                params![old.message_server_id as i64, status, kind, receive],
            )?;
            RedPacketRecord {
                status,
                kind,
                receive_status: receive,
                ..old
            }
        }
        None => {
            let mut receive = input.receive_status;
            if input.kind == 0 && input.sender == own {
                receive = 1;
            }
            tx.execute(
                "INSERT INTO redEnvelopeTable(\
                 message_server_id,session_name,sender_user_name,native_url,\
                 send_id,scene_id,hb_status,hb_type,receive_status) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    input.message_server_id as i64,
                    input.session,
                    input.sender,
                    input.native_url,
                    input.send_id,
                    input.scene,
                    input.status,
                    input.kind,
                    receive
                ],
            )?;
            RedPacketRecord {
                receive_status: receive,
                ..input.clone()
            }
        }
    };
    tx.commit()?;
    Ok(saved)
}
/// Replace a stored payment notice's text with a later one that arrived under
/// the same server ID, keeping the row's identity, time and position. The
/// official client refuses the later notice instead.
///
/// Changes `message_content` and `server_seq` of one type 10000 row in the
/// message database, only when `server_seq` is newer than the stored one, and
/// then `SessionTable.summary` when that row is still the chat's latest. The
/// two databases commit separately; replaying the same update finishes both.
/// Returns whether the row holds this notice. The caller checks that the
/// stored row is a payment notice.
#[allow(clippy::too_many_arguments)]
pub fn apply_payment_notice_update(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    peer: &str,
    server_seq: i64,
    content: &str,
    summary: &str,
    options: &WriteOptions,
) -> Result<bool> {
    crate::projection::ownership(location, keys, options)?;
    crate::projection::identity(peer)?;
    if content.len() > 1024 * 1024 || content.contains('\0') || summary.contains('\0') {
        return Err(ProfileError::InvalidMetadata);
    }
    if source.table != format!("Msg_{:x}", Md5::digest(peer.as_bytes())) {
        return Err(ProfileError::InvalidQuery);
    }
    let local = source
        .local_id
        .parse::<i64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let mut messages = open_write(location, &source.database, keys, options.allow_plaintext)?;
    crate::writer::exact_columns(
        &messages,
        &source.database,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let session_db = find_database(location, "session.db")?;
    let mut sessions = open_write(location, &session_db, keys, options.allow_plaintext)?;
    crate::projection::check_known_table(&sessions, "SessionTable")?;
    let table = crate::schema::quote_identifier(&source.table);
    let tx = messages.transaction()?;
    tx.execute(
        &format!("UPDATE {table} SET message_content=?2,WCDB_CT_message_content=0,server_seq=?3 WHERE local_id=?1 AND local_type=10000 AND server_seq<?3"),
        params![local, content, server_seq],
    )?;
    let row: Option<(Option<i64>, Option<i64>)> = tx
        .query_row(
            &format!("SELECT create_time,sort_seq FROM {table} WHERE local_id=?1 AND local_type=10000 AND server_seq=?2 AND message_content=?3 AND WCDB_CT_message_content=0"),
            params![local, server_seq, content],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    tx.commit()?;
    let Some((created, sort)) = row else {
        return Ok(false);
    };
    let superseded = match (created, sort) {
        (Some(created), Some(sort)) => crate::projection::shards::paired_shard_has_newer_row(
            location, keys, peer, source, local, created, sort, options,
        )?,
        _ => false,
    };
    if !superseded {
        let tx = sessions.transaction()?;
        tx.execute(
            "UPDATE SessionTable SET summary=?4 WHERE username=?1 AND last_msg_locald_id=?2 AND last_timestamp=?3 AND last_msg_type=10000",
            params![peer, local, created, summary],
        )?;
        tx.commit()?;
    }
    Ok(true)
}

impl ProfileReader {
    fn payment_database(
        &self,
        table: &str,
        columns: &[(&str, &str)],
    ) -> Result<Option<crate::snapshot::ReadConnection<'_>>> {
        let databases: Vec<_> = self
            .inventory()
            .iter()
            .filter(|d| d.relative_path.rsplit('/').next() == Some("general.db"))
            .collect();
        let [database] = databases.as_slice() else {
            return Ok(None);
        };
        let db = self.snapshot.open(&database.relative_path)?;
        Ok(check(&db, &database.relative_path, table, columns)?.then_some(db))
    }
    /// Read one transfer's stored status. None when it isn't recorded.
    pub fn transfer_record(&self, transfer_id: &str) -> Result<Option<TransferRecord>> {
        match self.payment_database("transferTable", TRANSFER_COLUMNS)? {
            Some(db) => read_transfer(&db, transfer_id),
            None => Ok(None),
        }
    }
    /// Read one red packet message's stored status. None when it isn't recorded.
    pub fn red_packet_record(&self, message_server_id: u64) -> Result<Option<RedPacketRecord>> {
        let Some(db) = self.payment_database("redEnvelopeTable", RED_PACKET_COLUMNS)? else {
            return Ok(None);
        };
        Ok(db
            .query_row(
                &format!("{RED_PACKET_SELECT}message_server_id=?1"),
                [message_server_id as i64],
                red_packet_row,
            )
            .optional()?)
    }
    /// Read the stored status of several transfers at once, keyed by transfer
    /// ID. Transfers that aren't recorded are left out. At most
    /// [`MAX_PAYMENT_BATCH`] IDs.
    pub fn transfer_records(
        &self,
        transfer_ids: &[String],
    ) -> Result<BTreeMap<String, TransferRecord>> {
        if transfer_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        if transfer_ids.len() > MAX_PAYMENT_BATCH {
            return Err(ProfileError::ResourceLimit);
        }
        let Some(db) = self.payment_database("transferTable", TRANSFER_COLUMNS)? else {
            return Ok(BTreeMap::new());
        };
        let marks = vec!["?"; transfer_ids.len()].join(",");
        let mut query = db.prepare(&format!("{TRANSFER_SELECT}transfer_id IN ({marks})"))?;
        let rows = query.query_map(rusqlite::params_from_iter(transfer_ids), transfer_row)?;
        rows.map(|row| {
            row.map(|record| (record.transfer_id.clone(), record))
                .map_err(Into::into)
        })
        .collect()
    }
    /// Read the stored status of several red packet messages at once, keyed by
    /// server ID. At most [`MAX_PAYMENT_BATCH`] IDs.
    pub fn red_packet_records(&self, server_ids: &[u64]) -> Result<BTreeMap<u64, RedPacketRecord>> {
        if server_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        if server_ids.len() > MAX_PAYMENT_BATCH {
            return Err(ProfileError::ResourceLimit);
        }
        let Some(db) = self.payment_database("redEnvelopeTable", RED_PACKET_COLUMNS)? else {
            return Ok(BTreeMap::new());
        };
        let marks = vec!["?"; server_ids.len()].join(",");
        let ids: Vec<i64> = server_ids.iter().map(|id| *id as i64).collect();
        let mut query = db.prepare(&format!(
            "{RED_PACKET_SELECT}message_server_id IN ({marks})"
        ))?;
        let rows = query.query_map(rusqlite::params_from_iter(ids), red_packet_row)?;
        rows.map(|row| {
            row.map(|record| (record.message_server_id, record))
                .map_err(Into::into)
        })
        .collect()
    }
    /// Transfers `own` sent or received (as `side` asks) that still wait for
    /// the receiver, whose deadline is after `now` or unknown, newest first,
    /// at most `limit` (and never more than [`MAX_PAYMENT_BATCH`]).
    pub fn pending_transfers(
        &self,
        own: &str,
        side: TransferSide,
        now: i64,
        limit: usize,
    ) -> Result<Vec<TransferRecord>> {
        let limit = limit.min(MAX_PAYMENT_BATCH);
        let Some(db) = self.payment_database("transferTable", TRANSFER_COLUMNS)? else {
            return Ok(Vec::new());
        };
        let party = match side {
            TransferSide::Sent => "pay_payer=?2",
            TransferSide::Received => "pay_receiver=?2",
            TransferSide::Either => "(pay_payer=?2 OR pay_receiver=?2)",
        };
        let mut query = db.prepare(&format!(
            "{TRANSFER_SELECT}pay_sub_type IN {PENDING_TRANSFER_STATUSES} AND {party} \
             AND (invalid_time IS NULL OR invalid_time<=0 OR invalid_time>?1) \
             ORDER BY begin_transfer_time DESC LIMIT {limit}"
        ))?;
        let rows = query.query_map(params![now, own], transfer_row)?;
        rows.map(|row| row.map_err(Into::into)).collect()
    }
    /// The conversation's latest transfer messages, newest first, up to a
    /// fixed limit. Used to find a transfer recorded before its status was.
    pub fn recent_transfer_messages(&self, chat: &str, own: Option<&str>) -> Result<Vec<Message>> {
        let table = format!("Msg_{:x}", Md5::digest(chat.as_bytes()));
        let mut messages = Vec::new();
        for schema in &self.schemas {
            if !crate::reader::shard(&schema.database)
                || !schema.tables.iter().any(|t| t.name == table)
            {
                continue;
            }
            let ids = {
                let db = self.snapshot.open(&schema.database)?;
                let mut query = db.prepare(&format!(
                    "SELECT local_id FROM {} WHERE local_type=?1 ORDER BY sort_seq DESC LIMIT ?2",
                    crate::schema::quote_identifier(&table)
                ))?;
                let rows = query
                    .query_map(
                        params![TRANSFER_LOCAL_TYPE, MAX_TRANSFER_LOOKBACK as i64],
                        |row| row.get::<_, i64>(0),
                    )?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            };
            let ids: Vec<_> = ids
                .into_iter()
                .map(|local| SourceMessageId {
                    database: schema.database.clone(),
                    table: table.clone(),
                    local_id: local.to_string(),
                })
                .collect();
            for mut message in self.messages_by_ids(&ids, own)? {
                message.peer = Some(chat.into());
                messages.push(message);
            }
        }
        messages.sort_by_key(|message| std::cmp::Reverse(message.create_time));
        messages.truncate(MAX_TRANSFER_LOOKBACK);
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_and_red_packets_are_read_in_batches_and_pending_ones_listed() {
        let temporary = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(temporary.path().join("account"), &[7; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "test".into(),
        };
        let reader = || {
            ProfileReader::open(
                location.clone(),
                keys.clone(),
                crate::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let record = |id: &str, server: u64, status: i64, invalid: i64| TransferRecord {
            transfer_id: id.into(),
            transaction_id: "tx".into(),
            message_server_id: server,
            second_message_server_id: 0,
            session: "peer".into(),
            status,
            receiver: "self".into(),
            payer: "peer".into(),
            begin_time: server as i64,
            modified_time: 2,
            invalid_time: invalid,
        };
        for input in [
            record("open", 1, 1, 200),
            record("later", 2, 7, 0),
            record("done", 3, 3, 200),
            record("past", 4, 1, 50),
        ] {
            apply_transfer_record(&location, &keys, &input, &options).unwrap();
        }
        let found = reader()
            .transfer_records(&["open".into(), "done".into(), "missing".into()])
            .unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["done", "open"]);
        assert_eq!(found["done"].status, 3);
        let pending: Vec<_> = reader()
            .pending_transfers("self", TransferSide::Either, 100, 10)
            .unwrap()
            .into_iter()
            .map(|record| record.transfer_id)
            .collect();
        assert_eq!(pending, ["later", "open"]);
        assert!(reader()
            .pending_transfers("self", TransferSide::Sent, 100, 10)
            .unwrap()
            .is_empty());
        let too_many = vec![String::new(); MAX_PAYMENT_BATCH + 1];
        assert!(reader().transfer_records(&too_many).is_err());
        apply_red_packet_record(
            &location,
            &keys,
            &RedPacketRecord {
                message_server_id: 9,
                session: "peer".into(),
                sender: "peer".into(),
                native_url: "wxpay://synthetic?sendid=s1".into(),
                send_id: "s1".into(),
                scene: 1002,
                status: 1,
                kind: 0,
                receive_status: 0,
            },
            &options,
        )
        .unwrap();
        let packets = reader().red_packet_records(&[9, 10]).unwrap();
        assert_eq!(packets.keys().collect::<Vec<_>>(), [&9]);
    }

    #[test]
    fn earlier_profiles_gain_the_official_tables_and_unknown_layouts_are_refused() {
        let temporary = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(temporary.path().join("account"), &[7; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "test".into(),
        };
        let raw = || open_write(&location, "general/general.db", &keys, false).unwrap();
        let reader = || {
            ProfileReader::open(
                location.clone(),
                keys.clone(),
                crate::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        raw()
            .execute_batch("DROP TABLE transferTable;DROP TABLE redEnvelopeTable;")
            .unwrap();
        assert_eq!(reader().transfer_record("tr1").unwrap(), None);
        assert_eq!(reader().red_packet_record(1).unwrap(), None);
        let record = TransferRecord {
            transfer_id: "tr1".into(),
            transaction_id: "tx1".into(),
            message_server_id: u64::MAX,
            second_message_server_id: 0,
            session: "peer".into(),
            status: 1,
            receiver: "self".into(),
            payer: "peer".into(),
            begin_time: 1,
            modified_time: 2,
            invalid_time: 3,
        };
        apply_transfer_record(&location, &keys, &record, &options).unwrap();
        // Another message on the same side leaves the row alone, and a replay
        // returns the row without undoing an expiry.
        let mut other = record.clone();
        other.message_server_id = 5;
        assert_eq!(
            apply_transfer_record(&location, &keys, &other, &options).unwrap(),
            None
        );
        apply_transfer_expired(&location, &keys, "tr1", &options).unwrap();
        assert_eq!(
            apply_transfer_record(&location, &keys, &record, &options)
                .unwrap()
                .unwrap()
                .status,
            TRANSFER_EXPIRED
        );
        let saved = reader().transfer_record("tr1").unwrap().unwrap();
        assert_eq!(saved.status, TRANSFER_EXPIRED);
        assert_eq!(saved.message_server_id, u64::MAX);
        // A query result replaces the status and times and marks it opened.
        let update = TransferQueryUpdate {
            status: 3,
            modified_time: 10,
            updated_time: 11,
            delay_confirm_flag: 0,
        };
        let queried = apply_transfer_query(&location, &keys, "tr1", update, &options)
            .unwrap()
            .unwrap();
        assert_eq!((queried.status, queried.modified_time), (3, 10));
        assert_eq!(
            apply_transfer_query(&location, &keys, "missing", update, &options).unwrap(),
            None
        );
        // Columns the official tables leave nullable can hold NULL.
        raw()
            .execute_batch("INSERT INTO transferTable(transfer_id) VALUES('sparse')")
            .unwrap();
        assert_eq!(
            reader().transfer_record("sparse").unwrap().unwrap().status,
            0
        );
        raw()
            .execute_batch("ALTER TABLE transferTable ADD COLUMN unknown TEXT")
            .unwrap();
        assert!(matches!(
            apply_transfer_expired(&location, &keys, "tr1", &options),
            Err(ProfileError::UnsupportedSchema(_))
        ));
        assert!(reader().transfer_record("tr1").is_err());
    }

    #[test]
    fn red_packet_action_update_inserts_merges_and_preserves_own_group_claim() {
        let temporary = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(temporary.path().join("account"), &[7; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "test".into(),
        };
        let reader = || {
            ProfileReader::open(
                location.clone(),
                keys.clone(),
                crate::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        // Pre-existing group red packet sent by self (initial row has kind=0).
        apply_red_packet_record(
            &location,
            &keys,
            &RedPacketRecord {
                message_server_id: 21,
                session: "room@chatroom".into(),
                sender: "self".into(),
                native_url: "wxpay://synthetic?sendid=g1&channelid=1".into(),
                send_id: "g1".into(),
                scene: 1002,
                status: 1,
                kind: 0,
                receive_status: 0,
            },
            &options,
        )
        .unwrap();
        // Self opening own group lucky-draw (kind=1) must keep receive_status=2.
        let claimed = apply_red_packet_action_update(
            &location,
            &keys,
            &RedPacketRecord {
                message_server_id: 21,
                session: "room@chatroom".into(),
                sender: "self".into(),
                native_url: "wxpay://synthetic?sendid=g1&channelid=1".into(),
                send_id: "g1".into(),
                scene: 1002,
                status: 4,
                kind: 1,
                receive_status: 2,
            },
            "self",
            &options,
        )
        .unwrap();
        assert_eq!(
            (claimed.status, claimed.kind, claimed.receive_status),
            (4, 1, 2)
        );
        // A later update with status=3 and receive_status=0 preserves sticky 4 and 2.
        let merged = apply_red_packet_action_update(
            &location,
            &keys,
            &RedPacketRecord {
                status: 3,
                receive_status: 0,
                ..claimed.clone()
            },
            "self",
            &options,
        )
        .unwrap();
        assert_eq!((merged.status, merged.receive_status), (4, 2));
        // Missing direct red packet sent by self inserts and forces receive_status=1.
        let direct = apply_red_packet_action_update(
            &location,
            &keys,
            &RedPacketRecord {
                message_server_id: 22,
                session: "peer".into(),
                sender: "self".into(),
                native_url: "wxpay://synthetic?sendid=d1&channelid=1".into(),
                send_id: "d1".into(),
                scene: 1002,
                status: 2,
                kind: 0,
                receive_status: 0,
            },
            "self",
            &options,
        )
        .unwrap();
        assert_eq!(
            (direct.status, direct.kind, direct.receive_status),
            (2, 0, 1)
        );
        assert_eq!(reader().red_packet_record(22).unwrap().unwrap(), direct);
        // Partial detail reply omitting status/kind (0, 0, 1) never clobbers a claimed group row.
        let partial = apply_red_packet_action_update(
            &location,
            &keys,
            &RedPacketRecord {
                status: 0,
                kind: 0,
                receive_status: 1,
                ..claimed.clone()
            },
            "self",
            &options,
        )
        .unwrap();
        assert_eq!(
            (partial.status, partial.kind, partial.receive_status),
            (4, 1, 2)
        );
    }
}
