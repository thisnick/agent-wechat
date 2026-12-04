use crate::contract::*;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Cursor, path::Path, sync::Mutex};
use wechat_protocol::{
    protobuf as p,
    wire::{Heartbeat, SyncBatch, SyncCommand},
    AccountState, DeviceProfile, LoginStatus,
};

const INITIAL_TIME: u32 = 1_700_000_000;
const PAGE_SIZE: usize = 32;
const SERVER_ID_BASE: u64 = 9_007_199_254_740_993;

#[path = "contact_engine.rs"]
mod contacts;
#[path = "group_engine.rs"]
mod groups;
#[path = "media_engine.rs"]
mod media;

/// This database is synthetic remote state, never the hub's registry/profile.
pub struct Engine {
    db: Mutex<Connection>,
    /// Requests the hub made since this process started, by `op`.
    requests: Mutex<BTreeMap<&'static str, u64>>,
}
impl Engine {
    pub fn open(path: &Path) -> Result<Self> {
        wechat_platform::private_dir(
            path.parent()
                .context("simulator_database_parent_required")?,
        )?;
        let file = wechat_platform::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(wechat_platform::NOFOLLOW)
            .open(path)?;
        ensure!(
            wechat_platform::private_file(&file)?,
            "simulator_database_must_be_private"
        );
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value INTEGER NOT NULL);
            INSERT OR IGNORE INTO meta VALUES('clock',1700000000);
            INSERT OR IGNORE INTO meta VALUES('challenge',0);
            CREATE TABLE IF NOT EXISTS accounts(
                id TEXT PRIMARY KEY, generation INTEGER NOT NULL, revoked INTEGER NOT NULL,
                fault TEXT NOT NULL, notification INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS challenges(
                id TEXT PRIMARY KEY, account TEXT NOT NULL, device TEXT NOT NULL,
                computer TEXT NOT NULL, status TEXT NOT NULL, expires INTEGER NOT NULL,
                saved INTEGER NOT NULL, authorization TEXT);
            CREATE TABLE IF NOT EXISTS changes(
                account TEXT NOT NULL, sequence INTEGER NOT NULL, command TEXT NOT NULL,
                PRIMARY KEY(account,sequence));
            CREATE TABLE IF NOT EXISTS messages(
                account TEXT NOT NULL, sequence INTEGER NOT NULL, server_id TEXT NOT NULL,
                command TEXT NOT NULL, PRIMARY KEY(account,sequence), UNIQUE(account,server_id));
            CREATE TABLE IF NOT EXISTS sends(
                account TEXT NOT NULL, client_id INTEGER NOT NULL, hash TEXT NOT NULL,
                server_id TEXT, accepted INTEGER NOT NULL, PRIMARY KEY(account,client_id));
            CREATE TABLE IF NOT EXISTS media_objects(account TEXT NOT NULL,id TEXT NOT NULL,quality INTEGER NOT NULL,metadata TEXT NOT NULL,encrypted BLOB NOT NULL,PRIMARY KEY(account,id,quality));
            CREATE TABLE IF NOT EXISTS media_sends(account TEXT NOT NULL,client_id TEXT NOT NULL,hash TEXT NOT NULL,server_id TEXT,accepted INTEGER NOT NULL,PRIMARY KEY(account,client_id));
            CREATE TABLE IF NOT EXISTS voice_objects(account TEXT NOT NULL,server_id TEXT NOT NULL,data BLOB NOT NULL,PRIMARY KEY(account,server_id));
            CREATE TABLE IF NOT EXISTS read_receipts(account TEXT NOT NULL,client_id TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(account,client_id));
            CREATE TABLE IF NOT EXISTS group_creations(account TEXT NOT NULL,key TEXT NOT NULL,hash TEXT NOT NULL,room TEXT NOT NULL,name TEXT NOT NULL,members TEXT NOT NULL,PRIMARY KEY(account,key),UNIQUE(account,room));",
        )?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS groups(account TEXT NOT NULL,room TEXT NOT NULL,name TEXT NOT NULL,members TEXT NOT NULL,my_name TEXT NOT NULL DEFAULT '',muted INTEGER NOT NULL DEFAULT 0,joined INTEGER NOT NULL DEFAULT 1,announcement TEXT NOT NULL DEFAULT '',PRIMARY KEY(account,room));
        CREATE TABLE IF NOT EXISTS contact_notifications(account TEXT NOT NULL, username TEXT NOT NULL, muted INTEGER NOT NULL, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS thread_pins(account TEXT NOT NULL, username TEXT NOT NULL, pinned INTEGER NOT NULL, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS group_faults(account TEXT PRIMARY KEY, fault TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS saved_login_faults(account TEXT PRIMARY KEY, code INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS contact_settings(account TEXT NOT NULL, username TEXT NOT NULL, remark TEXT NOT NULL DEFAULT '', privacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS metadata_faults(account TEXT NOT NULL, kind TEXT NOT NULL, remaining INTEGER NOT NULL, PRIMARY KEY(account,kind));
        INSERT OR IGNORE INTO groups(account,room,name,members) SELECT account,room,name,members FROM group_creations;")?;
        // Member and detail versions advance when another member changes a group.
        let versioned: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='version')",
            [],
            |r| r.get(0),
        )?;
        if !versioned {
            db.execute_batch("ALTER TABLE groups ADD COLUMN version INTEGER NOT NULL DEFAULT 1")?;
        }
        // Upgrade only synthetic fixture snapshots from the earlier UI preview.
        // Existing messages, group identities and membership stay intact.
        if db
            .query_row(
                "SELECT value FROM meta WHERE key='group-fixtures'",
                [],
                |r| r.get::<_, u32>(0),
            )
            .optional()?
            != Some(2)
        {
            let accounts = db
                .prepare("SELECT id FROM accounts")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for account in accounts {
                for username in [
                    own(&account),
                    "sim_mei".into(),
                    "sim_daniel".into(),
                    "filehelper".into(),
                ] {
                    append(
                        &db,
                        &account,
                        &SyncCommand {
                            id: 2,
                            payload: groups::contact(&db, &account, &username)?,
                        },
                    )?;
                }
                let rooms = db
                    .prepare("SELECT room FROM groups WHERE account=?1")?
                    .query_map([&account], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for room in rooms {
                    append(
                        &db,
                        &account,
                        &SyncCommand {
                            id: 2,
                            payload: groups::contact(&db, &account, &room)?,
                        },
                    )?;
                }
                notify(&db, &account, 1)?;
            }
            db.execute("INSERT OR REPLACE INTO meta VALUES('group-fixtures',2)", [])?;
        }
        Ok(Self {
            db: Mutex::new(db),
            requests: Mutex::default(),
        })
    }
    #[expect(clippy::too_many_lines)]
    pub(crate) fn request(&self, request: Request) -> Result<Value> {
        *self
            .requests
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?
            .entry(request.op())
            .or_default() += 1;
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?;
        let send_kind = match &request {
            Request::SendQuote { .. } => 49,
            Request::SendContactCard { msg_type, .. } => *msg_type,
            Request::SendLocation { .. } => 48,
            _ => 1,
        };
        let source = match &request {
            Request::SendTextWithSource { source, .. } => Some(source.clone()),
            Request::SendQuote { source, .. } => source.clone(),
            _ => None,
        };
        match request {
            Request::GroupMutation { session, request } => Ok(serde_json::to_value(
                groups::mutate(&mut db, &session, &request)?,
            )?),
            Request::ContactMutation { session, request } => Ok(serde_json::to_value(
                contacts::mutate(&mut db, &session, &request)?,
            )?),
            Request::GroupDetail { session, room } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &room)?;
                take_metadata_fault(&db, &session.account, MetadataKind::GroupDetail)?;
                Ok(serde_json::to_value(groups::detail(&db, &session, &room)?)?)
            }
            Request::Room { session, room } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &room)?;
                take_metadata_fault(&db, &session.account, MetadataKind::Room)?;
                Ok(serde_json::to_value(groups::roster(&db, &session, &room)?)?)
            }
            Request::Read {
                session,
                notification,
            } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &notification.peer_username)?;
                ensure!(
                    notification.client_message_id.len() <= 256
                        && !notification.client_message_id.is_empty()
                        && notification.last_message_create_time > 0,
                    "invalid_read_notification"
                );
                ensure!(
                    db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM messages WHERE account=?1 AND server_id=?2)",
                        params![session.account, notification.last_message_server_id],
                        |r| r.get::<_, bool>(0)
                    )?,
                    "read_boundary_not_found"
                );
                let payload = serde_json::to_string(&notification)?;
                let previous: Option<String> = db
                    .query_row(
                        "SELECT payload FROM read_receipts WHERE account=?1 AND client_id=?2",
                        params![session.account, notification.client_message_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                ensure!(
                    previous.as_ref().is_none_or(|value| value == &payload),
                    "read_identity_conflict"
                );
                db.execute(
                    "INSERT OR IGNORE INTO read_receipts VALUES(?1,?2,?3)",
                    params![session.account, notification.client_message_id, payload],
                )?;
                Ok(json!({"accepted":true}))
            }
            Request::Contacts { session, ids } => {
                check_session(&db, &session)?;
                ensure!(!ids.is_empty() && ids.len() <= 200, "invalid_contact_batch");
                let self_user = own(&session.account);
                for username in &ids {
                    if username != &self_user {
                        validate_destination(&db, &session.account, username)?;
                    }
                }
                take_metadata_fault(&db, &session.account, MetadataKind::Contacts)?;
                let mut fields = vec![p::bytes(1, &p::uint(1, 0)), p::uint(2, ids.len() as u64)];
                for username in &ids {
                    fields.push(p::bytes(
                        3,
                        &groups::contact(&db, &session.account, username)?,
                    ));
                    fields.push(p::uint(4, 0));
                }
                Ok(serde_json::to_value(p::message(&fields)?)?)
            }
            Request::Avatar { session, username } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &username)?;
                let color = Sha256::digest(username.as_bytes());
                let image = image::RgbImage::from_fn(64, 64, |x, y| {
                    if (x / 12 + y / 12) % 2 == 0 {
                        image::Rgb([color[0], color[1], color[2]])
                    } else {
                        image::Rgb([color[0] / 2, color[1] / 2, color[2] / 2])
                    }
                });
                let mut bytes = Cursor::new(Vec::new());
                image.write_to(&mut bytes, image::ImageFormat::Png)?;
                Ok(serde_json::to_value(bytes.into_inner())?)
            }
            Request::Media { session, request } => media::request(&mut db, &session, request),
            Request::StartLogin {
                account,
                device,
                computer_name,
                saved,
            } => {
                ensure!(computer_name.len() <= 100, "invalid_computer_name");
                device.validate()?;
                seed(&mut db, &account)?;
                if saved {
                    let refusal = db
                        .query_row(
                            "SELECT code FROM saved_login_faults WHERE account=?1",
                            [&account],
                            |r| r.get::<_, i32>(0),
                        )
                        .optional()?;
                    if let Some(code) = refusal {
                        return Err(SavedLoginRefused(code).into());
                    }
                }
                Ok(serde_json::to_value(start_login(
                    &mut db,
                    &account,
                    &device,
                    &computer_name,
                    saved,
                )?)?)
            }
            Request::PollLogin { challenge } => {
                Ok(serde_json::to_value(read_challenge(&db, &challenge)?)?)
            }
            Request::RefreshLogin { challenge } => {
                let (account, device, computer): (String, String, String) = db.query_row(
                    "SELECT account,device,computer FROM challenges WHERE id=?1",
                    [&challenge],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                ensure!(
                    read_challenge(&db, &challenge)?.status == LoginStatus::Expired,
                    "challenge_not_expired"
                );
                Ok(serde_json::to_value(start_login(
                    &mut db,
                    &account,
                    &serde_json::from_str(&device)?,
                    &computer,
                    false,
                )?)?)
            }
            Request::CompleteLogin { challenge } => {
                let current = read_challenge(&db, &challenge)?;
                let (account, device, stored): (String, String, Option<String>) = db.query_row(
                    "SELECT account,device,authorization FROM challenges WHERE id=?1",
                    [&challenge],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                if let Some(stored) = stored {
                    return Ok(serde_json::from_str(&stored)?);
                }
                ensure!(
                    current.status == LoginStatus::Approved,
                    "challenge_not_approved"
                );
                let tx = db.transaction()?;
                tx.execute(
                    "UPDATE accounts SET generation=generation+1,revoked=0 WHERE id=?1",
                    [&account],
                )?;
                let generation: u64 = tx.query_row(
                    "SELECT generation FROM accounts WHERE id=?1",
                    [&account],
                    |r| r.get(0),
                )?;
                let state = authorization(&account, generation, serde_json::from_str(&device)?)?;
                let value = serde_json::to_value(Authorization { state })?;
                tx.execute(
                    "UPDATE challenges SET status='completed',authorization=?2 WHERE id=?1",
                    params![challenge, serde_json::to_string(&value)?],
                )?;
                tx.commit()?;
                Ok(value)
            }
            Request::Logout { session } => {
                check_session(&db, &session)?;
                db.execute(
                    "UPDATE accounts SET revoked=1 WHERE id=?1",
                    [session.account],
                )?;
                Ok(serde_json::to_value(SendReply {
                    accepted: true,
                    server_id: None,
                })?)
            }
            Request::Heartbeat { session, cursor } => {
                check_session(&db, &session)?;
                let sequence = decode_cursor(&cursor)?;
                let head = head(&db, &session.account)?;
                Ok(serde_json::to_value(Heartbeat {
                    next_interval: 30,
                    selector: if head > sequence { 1 } else { 0 },
                })?)
            }
            Request::Sync { session, cursor } => {
                check_session(&db, &session)?;
                let after = decode_cursor(&cursor)?;
                ensure!(
                    after <= head(&db, &session.account)?,
                    "simulator_cursor_ahead"
                );
                let mut q=db.prepare("SELECT sequence,command FROM changes WHERE account=?1 AND sequence>?2 ORDER BY sequence LIMIT ?3")?;
                let rows = q
                    .query_map(params![session.account, after, PAGE_SIZE as u32], |r| {
                        Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut bounded = Vec::new();
                let mut size = 0;
                for row in rows {
                    if !bounded.is_empty() && size + row.1.len() > MAX_BODY / 2 {
                        break;
                    }
                    size += row.1.len();
                    bounded.push(row);
                }
                let next = bounded.last().map_or(after, |r| r.0);
                let more = next < head(&db, &session.account)?;
                let commands = bounded
                    .into_iter()
                    .map(|(_, raw)| serde_json::from_str(&raw))
                    .collect::<serde_json::Result<Vec<SyncCommand>>>()?;
                Ok(serde_json::to_value(SyncBatch {
                    code: 0,
                    flags: if more { 1 } else { 0 },
                    cursor: encode_cursor(next)?,
                    commands,
                    continuation: more,
                })?)
            }
            Request::SendText {
                session,
                destination,
                content,
                created_at,
                client_id,
            }
            | Request::SendTextWithSource {
                session,
                destination,
                content,
                created_at,
                client_id,
                source: _,
            }
            | Request::SendQuote {
                session,
                destination,
                content,
                created_at,
                client_id,
                source: _,
            }
            | Request::SendContactCard {
                session,
                destination,
                content,
                msg_type: _,
                created_at,
                client_id,
            }
            | Request::SendLocation {
                session,
                destination,
                content,
                created_at,
                client_id,
            } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &destination)?;
                ensure!(
                    !content.is_empty()
                        && content.len()
                            <= if send_kind == 49 {
                                128 * 1024
                            } else {
                                64 * 1024
                            }
                        && created_at > 0
                        && client_id > 0,
                    "invalid_send"
                );
                ensure!(
                    send_kind != 49
                        || (content.contains("<type>57</type>") && content.contains("<refermsg>")),
                    "invalid_quote_send"
                );
                ensure!(
                    !matches!(send_kind, 42 | 66 | 67) || content.contains("<msg"),
                    "invalid_contact_card_send"
                );
                ensure!(
                    send_kind != 48 || content.contains("<location"),
                    "invalid_location_send"
                );
                ensure!(
                    matches!(send_kind, 1 | 42 | 48 | 49 | 66 | 67),
                    "invalid_send"
                );
                ensure!(
                    source
                        .as_ref()
                        .is_none_or(|value| value.len() <= 64 * 1024 && !value.contains('\0')),
                    "invalid_message_source"
                );
                let mut hash = Sha256::new();
                hash.update(serde_json::to_vec(&(
                    send_kind,
                    destination.as_str(),
                    content.as_str(),
                    created_at,
                ))?);
                if let Some(source) = &source {
                    hash.update([0]);
                    hash.update(source.as_bytes());
                }
                let hash = format!("{:x}", hash.finalize());
                let old:Option<(String,Option<String>,bool)>=db.query_row("SELECT hash,server_id,accepted FROM sends WHERE account=?1 AND client_id=?2",
                    params![session.account,client_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
                if let Some((old_hash, server_id, accepted)) = old {
                    ensure!(old_hash == hash, "simulator_send_identity_conflict");
                    return Ok(serde_json::to_value(SendReply {
                        accepted,
                        server_id,
                    })?);
                }
                let tx = db.transaction()?;
                let fault: String = tx.query_row(
                    "SELECT fault FROM accounts WHERE id=?1",
                    [&session.account],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE accounts SET fault='none' WHERE id=?1",
                    [&session.account],
                )?;
                let accepted = fault != "reject";
                let server_id = if accepted {
                    let (sid, _) = store_message(
                        &tx,
                        &session.account,
                        send_kind,
                        &own(&session.account),
                        &destination,
                        (
                            content.as_bytes(),
                            source.as_deref().unwrap_or("<msgsource/>"),
                        ),
                        created_at,
                    )?;
                    // A hub-originated send is committed from its receipt. It is
                    // not echoed into this session's sync stream by default.
                    Some(sid)
                } else {
                    None
                };
                tx.execute(
                    "INSERT INTO sends VALUES(?1,?2,?3,?4,?5)",
                    params![session.account, client_id, hash, server_id, accepted],
                )?;
                tx.commit()?;
                if fault == "lost_acknowledgment" {
                    bail!("simulated_lost_acknowledgment");
                }
                Ok(serde_json::to_value(SendReply {
                    accepted,
                    server_id,
                })?)
            }
            Request::SendAppMsg {
                session,
                destination,
                client_id,
                created_at,
                subtype,
                content,
            } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &destination)?;
                ensure!(
                    !client_id.is_empty()
                        && client_id.len() <= 1024
                        && !client_id.chars().any(char::is_control)
                        && !content.is_empty()
                        && content.len() <= wechat_protocol::forward::MAX_FORWARD_APP_MSG_XML_BYTES
                        && !content.contains('\0')
                        && content.contains("<appmsg")
                        && subtype > 0
                        && created_at > 0,
                    "invalid_app_msg_send"
                );
                let hash = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(
                        49u32,
                        subtype,
                        destination.as_str(),
                        content.as_str(),
                        created_at,
                    ))?)
                );
                let old: Option<(String, Option<String>, bool)> = db
                    .query_row(
                        "SELECT hash,server_id,accepted FROM media_sends WHERE account=?1 AND client_id=?2",
                        params![session.account, client_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((old_hash, server_id, accepted)) = old {
                    ensure!(old_hash == hash, "simulator_send_identity_conflict");
                    return Ok(serde_json::to_value(SendReply {
                        accepted,
                        server_id,
                    })?);
                }
                let tx = db.transaction()?;
                let fault: String = tx.query_row(
                    "SELECT fault FROM accounts WHERE id=?1",
                    [&session.account],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE accounts SET fault='none' WHERE id=?1",
                    [&session.account],
                )?;
                let accepted = fault != "reject";
                let server_id = if accepted {
                    let stored_xml = if content.trim_start().starts_with("<msg") {
                        content.clone()
                    } else {
                        format!("<msg>{content}</msg>")
                    };
                    let (sid, _) = store_message(
                        &tx,
                        &session.account,
                        49,
                        &own(&session.account),
                        &destination,
                        (stored_xml.as_bytes(), "<msgsource/>"),
                        created_at,
                    )?;
                    Some(sid)
                } else {
                    None
                };
                tx.execute(
                    "INSERT INTO media_sends VALUES(?1,?2,?3,?4,?5)",
                    params![session.account, client_id, hash, server_id, accepted],
                )?;
                tx.commit()?;
                if fault == "lost_acknowledgment" {
                    bail!("simulated_lost_acknowledgment");
                }
                Ok(serde_json::to_value(SendReply {
                    accepted,
                    server_id,
                })?)
            }
            Request::Poll { session, after } => {
                check_session(&db, &session)?;
                let sequence: u64 = db.query_row(
                    "SELECT notification FROM accounts WHERE id=?1",
                    [session.account],
                    |r| r.get(0),
                )?;
                Ok(serde_json::to_value(PollReply {
                    sequence,
                    notified: sequence > after,
                })?)
            }
        }
    }
    #[expect(clippy::too_many_lines)]
    pub fn control(&self, control: Control) -> Result<Value> {
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?;
        match control {
            Control::GroupFault { account, fault } => {
                seed(&mut db, &account)?;
                db.execute(
                    "INSERT OR REPLACE INTO group_faults VALUES(?1,?2)",
                    params![account, serde_json::to_string(&fault)?],
                )?;
            }

            Control::GroupChange {
                account,
                room,
                name,
                announcement,
            } => {
                ensure!(
                    name.as_ref()
                        .is_none_or(|v| !v.is_empty() && v.len() <= 256)
                        && announcement.as_ref().is_none_or(|v| v.len() <= 4096)
                        && (name.is_some() || announcement.is_some()),
                    "invalid_group_change"
                );
                seed(&mut db, &account)?;
                let tx = db.transaction()?;
                let changed = tx.execute(
                    "UPDATE groups SET name=coalesce(?3,name),announcement=coalesce(?4,announcement),version=version+1 WHERE account=?1 AND room=?2 AND joined=1",
                    params![account, room, name, announcement],
                )?;
                ensure!(changed == 1, "unknown_synthetic_peer");
                append(
                    &tx,
                    &account,
                    &SyncCommand {
                        id: 2,
                        payload: groups::contact(&tx, &account, &room)?,
                    },
                )?;
                notify(&tx, &account, 1)?;
                tx.commit()?;
            }
            Control::SeedGroups { account, count } => {
                ensure!((1..=200).contains(&count), "invalid_group_seed_count");
                seed(&mut db, &account)?;
                let tx = db.transaction()?;
                let existing: u64 = tx.query_row(
                    "SELECT COUNT(*) FROM groups WHERE account=?1",
                    [&account],
                    |r| r.get(0),
                )?;
                let members = serde_json::to_string(&["sim_mei", "sim_daniel"])?;
                let mut rooms = Vec::with_capacity(count as usize);
                for offset in 1..=u64::from(count) {
                    let number = existing + offset;
                    let room = format!("simseed_{number:04}@chatroom");
                    let name = format!("Seeded group {number}");
                    // Version 2 emits member (53) and detail (64) version signals so
                    // the hub queues a background refresh after projecting the sync record.
                    tx.execute(
                        "INSERT INTO groups(account,room,name,members,version) VALUES(?1,?2,?3,?4,2)",
                        params![account, room, name, members],
                    )?;
                    append(
                        &tx,
                        &account,
                        &SyncCommand {
                            id: 2,
                            payload: groups::contact(&tx, &account, &room)?,
                        },
                    )?;
                    rooms.push(room);
                }
                notify(&tx, &account, 1)?;
                tx.commit()?;
                return Ok(json!({"ok":true,"clock":clock(&db)?,"groups":rooms}));
            }
            Control::MetadataFault {
                account,
                kind,
                count,
            } => {
                ensure!(count <= 100, "metadata_fault_limit");
                seed(&mut db, &account)?;
                db.execute(
                    "INSERT OR REPLACE INTO metadata_faults VALUES(?1,?2,?3)",
                    params![account, kind.name(), count],
                )?;
            }
            Control::ReceiveMedia {
                account,
                peer,
                kind,
                sender,
            } => media::receive(&mut db, &account, &peer, &kind, sender.as_deref())?,
            Control::Login { account, status } => {
                ensure!(
                    matches!(
                        status,
                        LoginStatus::Pending
                            | LoginStatus::Scanned
                            | LoginStatus::Approved
                            | LoginStatus::Expired
                            | LoginStatus::Rejected
                            | LoginStatus::Cancelled
                    ),
                    "invalid_control_status"
                );
                let id:String=db.query_row("SELECT id FROM challenges WHERE account=?1 AND authorization IS NULL AND status NOT IN ('expired','rejected','cancelled') ORDER BY rowid DESC LIMIT 1",[&account],|r|r.get(0))?;
                ensure!(
                    read_challenge(&db, &id)?.status != LoginStatus::Expired,
                    "challenge_expired"
                );
                let next = serde_json::to_value(status)?
                    .as_str()
                    .context("invalid_control_status")?
                    .to_owned();
                db.execute(
                    "UPDATE challenges SET status=?2 WHERE id=?1",
                    params![id, next],
                )?;
            }
            Control::Advance { seconds } => {
                ensure!(seconds <= 86400, "simulator_clock_step_limit");
                let now = clock(&db)?
                    .checked_add(seconds)
                    .context("simulator_clock_limit")?;
                db.execute("UPDATE meta SET value=?1 WHERE key='clock'", [now])?;
            }
            Control::Inbound {
                account,
                peer,
                body,
                self_sent,
                notify: notification,
                sender,
            } => {
                let envelope = if self_sent {
                    validate_peer(&peer)?;
                    ensure!(sender.is_none(), "sender_requires_group");
                    String::new()
                } else {
                    group_envelope(&db, &account, &peer, sender.as_deref())?
                };
                ensure!(
                    !body.is_empty() && body.len() <= 64 * 1024,
                    "invalid_message"
                );
                seed(&mut db, &account)?;
                let body = format!("{envelope}{body}");
                let tx = db.transaction()?;
                let time = clock(&tx)?;
                let (from, to) = if self_sent {
                    (own(&account), peer)
                } else {
                    (peer, own(&account))
                };
                let (_, command) = store_message(
                    &tx,
                    &account,
                    1,
                    &from,
                    &to,
                    (body.as_bytes(), "<msgsource/>"),
                    time,
                )?;
                append(&tx, &account, &command)?;
                if notification {
                    notify(&tx, &account, 1)?;
                }
                tx.commit()?;
            }
            Control::SavedLoginFault { account, code } => {
                seed(&mut db, &account)?;
                match code {
                    Some(code) => db.execute(
                        "INSERT OR REPLACE INTO saved_login_faults VALUES(?1,?2)",
                        params![account, code],
                    )?,
                    None => {
                        db.execute("DELETE FROM saved_login_faults WHERE account=?1", [account])?
                    }
                };
            }
            Control::SendFault { account, fault } => {
                seed(&mut db, &account)?;
                db.execute(
                    "UPDATE accounts SET fault=?2 WHERE id=?1",
                    params![
                        account,
                        serde_json::to_value(fault)?
                            .as_str()
                            .context("invalid_fault")?
                    ],
                )?;
            }
            Control::Revoke { account } => {
                db.execute(
                    "UPDATE accounts SET revoked=1,generation=generation+1 WHERE id=?1",
                    [account],
                )?;
            }
            Control::Notify { account, count } => {
                ensure!((1..=10).contains(&count), "notification_limit");
                notify(&db, &account, count)?;
            }
            Control::UnknownSync { account } => {
                seed(&mut db, &account)?;
                let tx = db.transaction()?;
                append(
                    &tx,
                    &account,
                    &SyncCommand {
                        id: 9999,
                        payload: vec![8, 1],
                    },
                )?;
                notify(&tx, &account, 1)?;
                tx.commit()?;
            }
            Control::EchoSend { account, client_id } => {
                let tx = db.transaction()?;
                let server: String = tx.query_row(
                    "SELECT server_id FROM sends WHERE account=?1 AND client_id=?2 AND accepted=1",
                    params![account, client_id],
                    |r| r.get(0),
                )?;
                let raw: String = tx.query_row(
                    "SELECT command FROM messages WHERE account=?1 AND server_id=?2",
                    params![account, server],
                    |r| r.get(0),
                )?;
                append(&tx, &account, &serde_json::from_str(&raw)?)?;
                notify(&tx, &account, 1)?;
                tx.commit()?;
            }
            Control::StatusNotification {
                account,
                operation_id,
            } => {
                ensure!(
                    [2, 11].contains(&operation_id),
                    "unsupported_simulator_status_operation"
                );
                seed(&mut db, &account)?;
                let tx = db.transaction()?;
                let xml=format!("<msg><op id=\"{operation_id}\"><name>filehelper</name><arg>synthetic</arg></op></msg>");
                let (_, command) = store_message(
                    &tx,
                    &account,
                    51,
                    &own(&account),
                    "filehelper",
                    (xml.as_bytes(), "<msgsource/>"),
                    clock(&tx)?,
                )?;
                append(&tx, &account, &command)?;
                notify(&tx, &account, 1)?;
                tx.commit()?;
            }
            Control::AdvertiseImage { account, peer } => {
                validate_peer(&peer)?;
                seed(&mut db, &account)?;
                let tx = db.transaction()?;
                let xml=b"<msg><img aeskey=\"00112233445566778899aabbccddeeff\" cdnmidimgurl=\"synthetic-media-reference\" length=\"100\" md5=\"00112233445566778899aabbccddeeff\"/></msg>";
                let (_, command) = store_message(
                    &tx,
                    &account,
                    3,
                    &peer,
                    &own(&account),
                    (xml, "<msgsource/>"),
                    clock(&tx)?,
                )?;
                append(&tx, &account, &command)?;
                notify(&tx, &account, 1)?;
                tx.commit()?;
            }
        }
        Ok(json!({"ok":true,"clock":clock(&db)?}))
    }
    pub fn snapshot(&self) -> Result<Value> {
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?;
        let mut q =
            db.prepare("SELECT id,generation,revoked,notification FROM accounts ORDER BY id")?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, u64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut accounts = vec![];
        for (id, generation, revoked, notification) in rows {
            let accepted: u64 = db.query_row(
                "SELECT count(*) FROM sends WHERE account=?1 AND accepted=1",
                [&id],
                |r| r.get(0),
            )?;
            let media_accepted: u64 = db.query_row(
                "SELECT count(*) FROM media_sends WHERE account=?1 AND accepted=1",
                [&id],
                |r| r.get(0),
            )?;
            let faults = db
                .prepare("SELECT kind,remaining FROM metadata_faults WHERE account=?1")?
                .query_map([&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            accounts.push(json!({"id":id,"generation":generation,"revoked":revoked,"notifications":notification,"head":head(&db,&id)?,"acceptedSends":accepted,"acceptedMediaSends":media_accepted,"groupCount":db.query_row("SELECT COUNT(*) FROM groups WHERE account=?1",[&id],|r|r.get::<_,u64>(0))?,"metadataFaults":faults}));
        }
        let requests = self
            .requests
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?
            .clone();
        Ok(json!({"scenario":"basic","clock":clock(&db)?,"accounts":accounts,"requests":requests}))
    }
}

pub(super) fn own(account: &str) -> String {
    format!("sim_{account}")
}
fn validate_account(account: &str) -> Result<()> {
    ensure!(
        !account.is_empty()
            && account.len() <= 32
            && account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'),
        "invalid_synthetic_account"
    );
    Ok(())
}
fn validate_peer(peer: &str) -> Result<()> {
    ensure!(
        matches!(peer, "sim_mei" | "sim_daniel" | "filehelper"),
        "unknown_synthetic_peer"
    );
    Ok(())
}
/// A message a group receives names its sender in a `username:\n` prefix, as WeChat
/// delivers it; an unprefixed group message cannot be attributed and stalls the
/// hub's projection. Direct conversations take no sender.
fn group_envelope(
    db: &Connection,
    account: &str,
    peer: &str,
    sender: Option<&str>,
) -> Result<String> {
    if !peer.ends_with("@chatroom") {
        validate_peer(peer)?;
        ensure!(sender.is_none(), "sender_requires_group");
        return Ok(String::new());
    }
    validate_destination(db, account, peer)?;
    let sender = sender.context("group_sender_required")?;
    validate_peer(sender)?;
    Ok(format!("{sender}:\n"))
}
fn validate_destination(db: &Connection, account: &str, peer: &str) -> Result<()> {
    if validate_peer(peer).is_ok() {
        return Ok(());
    }
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM groups WHERE account=?1 AND room=?2 AND joined=1)",
            params![account, peer],
            |r| r.get::<_, bool>(0)
        )?,
        "unknown_synthetic_peer"
    );
    Ok(())
}
fn clock(db: &Connection) -> Result<u32> {
    Ok(db.query_row("SELECT value FROM meta WHERE key='clock'", [], |r| r.get(0))?)
}
fn head(db: &Connection, account: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM changes WHERE account=?1",
        [account],
        |r| r.get(0),
    )?)
}
fn notify(db: &Connection, account: &str, count: u32) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE accounts SET notification=notification+?2 WHERE id=?1",
            params![account, count]
        )? == 1,
        "unknown_synthetic_account"
    );
    Ok(())
}
/// Fail this lookup if a [`Control::MetadataFault`] still has failures left.
fn take_metadata_fault(db: &Connection, account: &str, kind: MetadataKind) -> Result<()> {
    let taken = db.execute(
        "UPDATE metadata_faults SET remaining=remaining-1 WHERE account=?1 AND kind=?2 AND remaining>0",
        params![account, kind.name()],
    )?;
    ensure!(taken == 0, "simulated_metadata_unavailable");
    Ok(())
}
fn append(db: &Connection, account: &str, command: &SyncCommand) -> Result<()> {
    let next = head(db, account)? + 1;
    db.execute(
        "INSERT INTO changes VALUES(?1,?2,?3)",
        params![account, next, serde_json::to_string(command)?],
    )?;
    Ok(())
}
fn store_message(
    db: &Connection,
    account: &str,
    kind: u32,
    from: &str,
    to: &str,
    body: (&[u8], &str),
    time: u32,
) -> Result<(String, SyncCommand)> {
    let next: u64 = db.query_row(
        "SELECT COALESCE(MAX(sequence),0)+1 FROM messages WHERE account=?1",
        [account],
        |r| r.get(0),
    )?;
    let sid = SERVER_ID_BASE
        .checked_add(next)
        .context("simulator_message_limit")?;
    let command = message(kind, from, to, body, sid, time, next)?;
    let sid = sid.to_string();
    db.execute(
        "INSERT INTO messages VALUES(?1,?2,?3,?4)",
        params![account, next, sid, serde_json::to_string(&command)?],
    )?;
    Ok((sid, command))
}
fn seed(db: &mut Connection, account: &str) -> Result<()> {
    validate_account(account)?;
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1)",
        [account],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = db.transaction()?;
    tx.execute("INSERT INTO accounts VALUES(?1,0,0,'none',1)", [account])?;
    for (id, name) in [
        (own(account), "Alex Morgan"),
        ("sim_mei".into(), "Mei Chen"),
        ("sim_daniel".into(), "Daniel Park"),
        ("filehelper".into(), "File Transfer"),
    ] {
        let (initials, quan_pin) = groups::pinyin_fields(name);
        append(
            &tx,
            account,
            &SyncCommand {
                id: 2,
                payload: p::message(&[
                    p::bytes(1, &p::bytes(1, id.as_bytes())),
                    p::bytes(2, &p::bytes(1, name.as_bytes())),
                    p::bytes(3, &p::bytes(1, initials.as_bytes())),
                    p::bytes(4, &p::bytes(1, quan_pin.as_bytes())),
                    p::uint(7, u32::MAX.into()),
                    p::uint(8, if id == "filehelper" { 0 } else { 1 }),
                ])?,
            },
        )?;
    }
    let (_, command) = store_message(
        &tx,
        account,
        1,
        "sim_mei",
        &own(account),
        (b"Synthetic conversation ready.", "<msgsource/>"),
        INITIAL_TIME,
    )?;
    append(&tx, account, &command)?;
    tx.commit()?;
    Ok(())
}
fn check_session(db: &Connection, session: &Session) -> Result<()> {
    validate_account(&session.account)?;
    let current: Option<(u64, bool)> = db
        .query_row(
            "SELECT generation,revoked FROM accounts WHERE id=?1",
            [&session.account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    ensure!(
        current == Some((session.generation, false)) && session.generation > 0,
        "auth_required"
    );
    Ok(())
}
fn start_login(
    db: &mut Connection,
    account: &str,
    device: &DeviceProfile,
    computer: &str,
    saved: bool,
) -> Result<Challenge> {
    let tx = db.transaction()?;
    let number: u64 = tx.query_row("SELECT value FROM meta WHERE key='challenge'", [], |r| {
        r.get(0)
    })?;
    tx.execute("UPDATE meta SET value=value+1 WHERE key='challenge'", [])?;
    let id = format!("challenge-{}", number + 1);
    let expires = clock(&tx)?
        .checked_add(120)
        .context("simulator_clock_limit")?;
    // Only the newest active challenge for an account is actionable.
    tx.execute("UPDATE challenges SET status='cancelled' WHERE account=?1 AND authorization IS NULL AND status IN ('pending','scanned','approved')",[account])?;
    tx.execute("INSERT INTO challenges(id,account,device,computer,status,expires,saved) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![id,account,serde_json::to_string(device)?,computer,if saved {"approved"}else{"pending"},expires,saved])?;
    tx.commit()?;
    read_challenge(db, &id)
}
fn read_challenge(db: &Connection, id: &str) -> Result<Challenge> {
    let (status, expires, saved): (String, u32, bool) = db.query_row(
        "SELECT status,expires,saved FROM challenges WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut status: LoginStatus = serde_json::from_value(json!(status))?;
    if (status == LoginStatus::Pending && clock(db)? >= expires)
        || (matches!(status, LoginStatus::Scanned | LoginStatus::Approved)
            && clock(db)? >= expires.saturating_add(780))
    {
        status = LoginStatus::Expired;
    }
    Ok(Challenge {
        id: id.into(),
        qr_png: if saved { vec![] } else { qr_png(id)? },
        expires_at: expires,
        status,
    })
}
fn qr_png(id: &str) -> Result<Vec<u8>> {
    // A valid QR with a non-network synthetic payload, never a WeChat login URL.
    let payload = format!("agentwechat-simulator:login:{id}");
    let qr = qrcodegen::QrCode::encode_text(&payload, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!("synthetic_qr_encoding_failed"))?;
    let scale = 6;
    let border = 4;
    let size = (qr.size() + border * 2) as u32 * scale;
    let image = image::RgbImage::from_fn(size, size, |x, y| {
        let dark = qr.get_module(
            x as i32 / scale as i32 - border,
            y as i32 / scale as i32 - border,
        );
        image::Rgb(if dark { [0, 0, 0] } else { [255, 255, 255] })
    });
    let mut bytes = Cursor::new(vec![]);
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
fn authorization(account: &str, generation: u64, device: DeviceProfile) -> Result<AccountState> {
    let digest = Sha256::digest(account.as_bytes());
    let key = Sha256::digest(format!("synthetic:{account}:{generation}"));
    let state = AccountState {
        schema: 1,
        device,
        uin: u32::from_le_bytes(digest[..4].try_into()?).max(1),
        own_username: own(account),
        cookie: generation.to_le_bytes().to_vec(),
        session_key: key[..16].to_vec(),
        request_key: key[..24].to_vec(),
        response_key: key[8..].to_vec(),
        auto_auth_key: p::message(&[
            p::bytes(1, &p::buffer(b"synthetic-a")),
            p::bytes(2, &p::buffer(b"synthetic-b")),
        ])?,
        key_info: vec![4; 180],
        database_password: vec![42; 32],
        auth_snapshot: Default::default(),
        long_host: HOST.into(),
        short_host: HOST.into(),
    };
    state.validate()?;
    Ok(state)
}
fn encode_cursor(sequence: u64) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::uint(1, 1), p::uint(2, sequence)])?),
    ])
}
fn decode_cursor(cursor: &[u8]) -> Result<u64> {
    if cursor.is_empty() || cursor == [0] {
        return Ok(0);
    }
    let fields = p::decode(cursor)?;
    if p::scalar(&fields, 1)? == 0 {
        return Ok(0);
    }
    ensure!(p::scalar(&fields, 1)? == 1, "invalid_simulator_cursor");
    let item = p::decode(p::data(&fields, 2)?)?;
    ensure!(p::scalar(&item, 1)? == 1, "invalid_simulator_cursor");
    p::scalar(&item, 2)
}
fn message(
    kind: u32,
    from: &str,
    to: &str,
    body: (&[u8], &str),
    sid: u64,
    time: u32,
    sequence: u64,
) -> Result<SyncCommand> {
    Ok(SyncCommand {
        id: 5,
        payload: p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, from.as_bytes())),
            p::bytes(3, &p::bytes(1, to.as_bytes())),
            p::uint(4, kind.into()),
            p::bytes(5, &p::bytes(1, body.0)),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, time.into()),
            p::bytes(10, body.1.as_bytes()),
            p::uint(12, sid),
            p::uint(13, sequence),
        ])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> DeviceProfile {
        DeviceProfile {
            device_id: vec![b'A'; 16],
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        }
    }
    fn login(engine: &Engine, account: &str) -> Session {
        let challenge = engine
            .request(Request::StartLogin {
                account: account.into(),
                device: device(),
                computer_name: "Synthetic computer".into(),
                saved: false,
            })
            .unwrap();
        engine
            .control(Control::Login {
                account: account.into(),
                status: LoginStatus::Approved,
            })
            .unwrap();
        let reply = engine
            .request(Request::CompleteLogin {
                challenge: challenge["id"].as_str().unwrap().into(),
            })
            .unwrap();
        let reply: Authorization = serde_json::from_value(reply).unwrap();
        Session {
            account: account.into(),
            generation: u64::from_le_bytes(reply.state.cookie.as_slice().try_into().unwrap()),
        }
    }
    fn send(session: &Session, client_id: u32) -> Request {
        Request::SendText {
            session: Session {
                account: session.account.clone(),
                generation: session.generation,
            },
            destination: "sim_mei".into(),
            content: "Synthetic send".into(),
            created_at: INITIAL_TIME,
            client_id,
        }
    }
    fn refreshed_contact(
        engine: &Engine,
        session: &Session,
        username: &str,
    ) -> wechat_protocol::ContactRecord {
        let ids = vec![username.to_owned()];
        let bytes: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::Contacts {
                    session: session.clone(),
                    ids: ids.clone(),
                })
                .unwrap(),
        )
        .unwrap();
        let mut reply = wechat_protocol::wire::decode_contacts(&bytes, &ids).unwrap();
        assert_eq!(reply.contacts.len(), 1);
        reply.contacts.remove(0)
    }
    fn mutate_group(
        engine: &Engine,
        session: &Session,
        request: &wechat_protocol::GroupRpc,
    ) -> wechat_protocol::GroupMutationReply {
        let bytes: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::GroupMutation {
                    session: session.clone(),
                    request: request.clone(),
                })
                .unwrap(),
        )
        .unwrap();
        let requested = if request.cgi == 119 {
            vec!["sim_mei".into(), "sim_daniel".into()]
        } else {
            vec![]
        };
        wechat_protocol::decode_group_mutation(request, &bytes, &requested).unwrap()
    }
    #[test]
    fn group_messages_name_their_sender_and_direct_messages_take_none() {
        let scratch = wechat_platform::private_tempdir("simulator-envelope-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let state = authorization("personal", session.generation, device()).unwrap();
        let create = wechat_protocol::group_mutation_requests(
            &state,
            &wechat_protocol::GroupMutation::Create {
                members: vec!["sim_mei".into(), "sim_daniel".into()],
                name: Some("Envelope regression group".into()),
            },
            false,
        )
        .unwrap();
        let room = mutate_group(&engine, &session, &create[0])
            .group_id
            .unwrap();
        let text = |peer: &str, sender: Option<&str>| {
            engine.control(Control::Inbound {
                account: "personal".into(),
                peer: peer.into(),
                body: "Envelope check".into(),
                self_sent: false,
                notify: true,
                sender: sender.map(Into::into),
            })
        };
        let media = |sender: Option<&str>| {
            engine.control(Control::ReceiveMedia {
                account: "personal".into(),
                peer: room.clone(),
                kind: "image".into(),
                sender: sender.map(Into::into),
            })
        };
        // A group message without a sender would stall the hub's projection.
        assert!(text(&room, None).is_err());
        assert!(text(&room, Some("stranger")).is_err());
        assert!(text("sim_mei", Some("sim_daniel")).is_err());
        assert!(media(None).is_err());
        text(&room, Some("sim_mei")).unwrap();
        text("sim_mei", None).unwrap();
        media(Some("sim_daniel")).unwrap();
        let db = engine.db.lock().unwrap();
        let payloads: Vec<Vec<u8>> = db
            .prepare("SELECT command FROM messages WHERE account='personal' ORDER BY sequence")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|raw| {
                serde_json::from_str::<SyncCommand>(&raw.unwrap())
                    .unwrap()
                    .payload
            })
            .collect();
        let holds = |needle: &[u8]| {
            payloads
                .iter()
                .filter(|payload| payload.windows(needle.len()).any(|part| part == needle))
                .count()
        };
        assert_eq!(holds(b"sim_mei:\nEnvelope check"), 1);
        assert_eq!(holds(b"sim_daniel:\n<msg>"), 1);
        // The direct message carries only its text.
        assert_eq!(holds(b"Envelope check"), 2);
    }
    #[test]
    fn pinning_round_trips_through_contact_refresh_and_preserves_notification_preferences() {
        use wechat_protocol::{contact_notification_request, contact_pinning_requests};

        let scratch = wechat_platform::private_tempdir("simulator-pinning-").unwrap();
        let path = scratch.path().join("remote.sqlite");
        let engine = Engine::open(&path).unwrap();
        let session = login(&engine, "personal");
        let other = login(&engine, "work");
        let state = authorization("personal", session.generation, device()).unwrap();
        let create = wechat_protocol::group_mutation_requests(
            &state,
            &wechat_protocol::GroupMutation::Create {
                members: vec!["sim_mei".into(), "sim_daniel".into()],
                name: Some("Pin regression group".into()),
            },
            false,
        )
        .unwrap();
        let room = mutate_group(&engine, &session, &create[0])
            .group_id
            .unwrap();
        for username in ["sim_mei", room.as_str()] {
            let group = username.ends_with("@chatroom");
            for (muted, pinned) in [(true, false), (false, true)] {
                let contact = refreshed_contact(&engine, &session, username);
                let requests = if group {
                    wechat_protocol::group_mutation_requests(
                        &state,
                        &wechat_protocol::GroupMutation::Mute {
                            thread_id: username.into(),
                            muted,
                        },
                        false,
                    )
                    .unwrap()
                } else {
                    vec![contact_notification_request(&contact, muted).unwrap()]
                };
                for request in requests {
                    assert!(mutate_group(&engine, &session, &request).accepted);
                }
                let contact = refreshed_contact(&engine, &session, username);
                let fields = p::decode(&contact.raw).unwrap();
                assert_eq!(p::scalar(&fields, 82).unwrap(), u64::MAX);
                assert_eq!(p::scalar(&fields, 83).unwrap(), 0);
                assert_eq!(p::scalar(&fields, 8).unwrap() & 0x800 != 0, pinned);
                if group {
                    assert_eq!(p::scalar(&fields, 17).unwrap() == 0, muted);
                } else {
                    assert_eq!(p::scalar(&fields, 8).unwrap() & 0x200 != 0, muted);
                }
                let requests = contact_pinning_requests(&contact, !pinned).unwrap();
                assert_eq!(requests.len(), 1);
                assert!(mutate_group(&engine, &session, &requests[0]).accepted);
                let contact = refreshed_contact(&engine, &session, username);
                let fields = p::decode(&contact.raw).unwrap();
                assert_eq!(p::scalar(&fields, 8).unwrap() & 0x800 != 0, !pinned);
                if group {
                    assert_eq!(p::scalar(&fields, 17).unwrap() == 0, muted);
                } else {
                    assert_eq!(p::scalar(&fields, 8).unwrap() & 0x200 != 0, muted);
                }
            }
        }
        let fields = p::decode(&refreshed_contact(&engine, &other, "sim_mei").raw).unwrap();
        assert_eq!(p::scalar(&fields, 8).unwrap(), 1);

        let contact = refreshed_contact(&engine, &session, "sim_mei");
        let request = contact_pinning_requests(&contact, true).unwrap().remove(0);
        engine
            .control(Control::GroupFault {
                account: "personal".into(),
                fault: GroupFault::LostAcknowledgment,
            })
            .unwrap();
        assert!(engine
            .request(Request::GroupMutation {
                session: session.clone(),
                request
            })
            .is_err());
        drop(engine);
        let engine = Engine::open(&path).unwrap();
        let contact = refreshed_contact(&engine, &session, "sim_mei");
        assert_eq!(
            p::scalar(&p::decode(&contact.raw).unwrap(), 8).unwrap(),
            2049
        );
        let request = contact_pinning_requests(&contact, false).unwrap().remove(0);
        engine
            .control(Control::GroupFault {
                account: "personal".into(),
                fault: GroupFault::Reject,
            })
            .unwrap();
        assert!(!mutate_group(&engine, &session, &request).accepted);
        let contact = refreshed_contact(&engine, &session, "sim_mei");
        assert_eq!(
            p::scalar(&p::decode(&contact.raw).unwrap(), 8).unwrap(),
            2049
        );
    }

    #[test]
    fn saved_login_fault_refuses_only_saved_sign_ins_until_cleared() {
        let scratch = wechat_platform::private_tempdir("simulator-saved-login-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let start = |saved| {
            engine.request(Request::StartLogin {
                account: "personal".into(),
                device: device(),
                computer_name: "Synthetic computer".into(),
                saved,
            })
        };
        engine
            .control(Control::SavedLoginFault {
                account: "personal".into(),
                code: Some(-999),
            })
            .unwrap();
        let error = start(true).unwrap_err();
        assert_eq!(
            error.downcast_ref::<SavedLoginRefused>(),
            Some(&SavedLoginRefused(-999))
        );
        assert_eq!(error.to_string(), SAVED_LOGIN_REFUSED);
        // A QR sign-in still issues a challenge with a code to scan.
        let qr = start(false).unwrap();
        assert!(!qr["qr_png"].as_array().unwrap().is_empty());
        engine
            .control(Control::SavedLoginFault {
                account: "personal".into(),
                code: None,
            })
            .unwrap();
        assert!(start(true).is_ok());
    }

    #[test]
    fn synthetic_qr_png_round_trips_through_an_independent_decoder() {
        for id in ["sim-personal-1", "sim-account-with-a-long-name-100"] {
            let png = qr_png(id).unwrap();
            let image = image::load_from_memory(&png).unwrap().to_luma8();
            assert_eq!(image.width(), image.height());
            let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
                image.width() as usize,
                image.height() as usize,
                |x, y| image.get_pixel(x as u32, y as u32).0[0],
            );
            let grids = prepared.detect_grids();
            assert_eq!(grids.len(), 1);
            assert_eq!(
                grids[0].decode().unwrap().1,
                format!("agentwechat-simulator:login:{id}")
            );
            assert_eq!(image.get_pixel(0, 0).0, [255]);
        }
        assert_ne!(qr_png("first").unwrap(), qr_png("second").unwrap());
    }
    #[test]
    fn remote_acceptance_survives_lost_acknowledgment_and_service_restart() {
        let scratch = wechat_platform::private_tempdir("simulator-persistence-").unwrap();
        let path = scratch.path().join("remote.sqlite");
        let engine = Engine::open(&path).unwrap();
        let session = login(&engine, "personal");
        let initial_head = engine.snapshot().unwrap()["accounts"][0]["head"]
            .as_u64()
            .unwrap();
        engine
            .control(Control::SendFault {
                account: "personal".into(),
                fault: SendFault::LostAcknowledgment,
            })
            .unwrap();
        assert!(engine.request(send(&session, 123)).is_err());
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
            1
        );
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["head"],
            initial_head
        );
        drop(engine);
        let engine = Engine::open(&path).unwrap();
        let replay = engine.request(send(&session, 123)).unwrap();
        assert_eq!(replay["accepted"], true);
        engine
            .control(Control::EchoSend {
                account: "personal".into(),
                client_id: 123,
            })
            .unwrap();
        let echoed = engine
            .request(Request::Sync {
                session: Session {
                    account: session.account.clone(),
                    generation: session.generation,
                },
                cursor: encode_cursor(initial_head).unwrap(),
            })
            .unwrap();
        assert_eq!(echoed["commands"].as_array().unwrap().len(), 1);
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
            1
        );
        engine
            .control(Control::SendFault {
                account: "personal".into(),
                fault: SendFault::Reject,
            })
            .unwrap();
        assert_eq!(
            engine.request(send(&session, 124)).unwrap()["accepted"],
            false
        );
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
            1
        );
    }

    #[test]
    fn text_source_survives_synthetic_echo_and_idempotency_checks() {
        let scratch = wechat_platform::private_tempdir("simulator-mention-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let before = engine.snapshot().unwrap()["accounts"][0]["head"]
            .as_u64()
            .unwrap();
        let source =
            "<msgsource><atuserlist>sim_mei</atuserlist><alnode><fr>1</fr></alnode></msgsource>";
        let content = "😀 Hi @Mei Chen\u{2005}!";
        let send = |source: &str| Request::SendTextWithSource {
            session: session.clone(),
            destination: "sim_mei".into(),
            content: content.into(),
            created_at: INITIAL_TIME,
            client_id: 778,
            source: source.into(),
        };
        let accepted = engine.request(send(source)).unwrap();
        assert_eq!(accepted["accepted"], true);
        assert_eq!(engine.request(send(source)).unwrap(), accepted);
        assert!(engine.request(send("<msgsource/>")).is_err());
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
            1
        );
        engine
            .control(Control::EchoSend {
                account: "personal".into(),
                client_id: 778,
            })
            .unwrap();
        let batch: SyncBatch = serde_json::from_value(
            engine
                .request(Request::Sync {
                    session,
                    cursor: encode_cursor(before).unwrap(),
                })
                .unwrap(),
        )
        .unwrap();
        assert_eq!(batch.commands.len(), 1);
        let message =
            wechat_protocol::wire::decode_add_message(&batch.commands[0].payload, &own("personal"))
                .unwrap();
        assert_eq!(message.message_type, 1);
        assert_eq!(message.content_text.as_deref(), Some(content));
        assert_eq!(message.msgsource.as_deref(), Some(source.as_bytes()));
    }

    #[test]
    fn quoted_sends_keep_application_type_on_echo_and_do_not_replay_as_plain_text() {
        let scratch = wechat_platform::private_tempdir("simulator-quote-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let before = engine.snapshot().unwrap()["accounts"][0]["head"]
            .as_u64()
            .unwrap();
        let xml = "<msg><appmsg><title>A reply</title><type>57</type><refermsg><type>1</type><svrid>123</svrid><content>Original</content></refermsg></appmsg></msg>";
        let quote = || Request::SendQuote {
            session: session.clone(),
            destination: "sim_mei".into(),
            content: xml.into(),
            created_at: INITIAL_TIME,
            client_id: 777,
            source: None,
        };
        let accepted = engine.request(quote()).unwrap();
        assert_eq!(accepted["accepted"], true);
        assert_eq!(engine.request(quote()).unwrap(), accepted);
        assert!(engine
            .request(Request::SendText {
                session: session.clone(),
                destination: "sim_mei".into(),
                content: xml.into(),
                created_at: INITIAL_TIME,
                client_id: 777
            })
            .is_err());
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
            1
        );
        engine
            .control(Control::EchoSend {
                account: "personal".into(),
                client_id: 777,
            })
            .unwrap();
        let batch: SyncBatch = serde_json::from_value(
            engine
                .request(Request::Sync {
                    session,
                    cursor: encode_cursor(before).unwrap(),
                })
                .unwrap(),
        )
        .unwrap();
        assert_eq!(batch.commands.len(), 1);
        let message =
            wechat_protocol::wire::decode_add_message(&batch.commands[0].payload, &own("personal"))
                .unwrap();
        assert_eq!(message.message_type, 49);
        assert_eq!(message.content_text.as_deref(), Some(xml));
    }
    #[test]
    fn named_fixture_ids_timestamps_and_cursors_are_reproducible() {
        let mut snapshots = vec![];
        for _ in 0..2 {
            let scratch = wechat_platform::private_tempdir("simulator-determinism-").unwrap();
            let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
            let session = login(&engine, "personal");
            let batch = engine
                .request(Request::Sync {
                    session,
                    cursor: vec![],
                })
                .unwrap();
            snapshots.push(batch);
        }
        assert_eq!(snapshots[0], snapshots[1]);
    }
    #[test]
    fn clock_expiry_revocation_and_lost_notifications_do_not_need_wall_clock_sleeps() {
        let scratch = wechat_platform::private_tempdir("simulator-clock-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let challenge = engine
            .request(Request::StartLogin {
                account: "personal".into(),
                device: device(),
                computer_name: "Synthetic computer".into(),
                saved: false,
            })
            .unwrap();
        engine.control(Control::Advance { seconds: 121 }).unwrap();
        assert_eq!(
            engine
                .request(Request::PollLogin {
                    challenge: challenge["id"].as_str().unwrap().into()
                })
                .unwrap()["status"],
            "expired"
        );
        let session = login(&engine, "personal");
        let before = engine.snapshot().unwrap()["accounts"][0]["notifications"].clone();
        engine
            .control(Control::Inbound {
                account: "personal".into(),
                peer: "sim_mei".into(),
                body: "Missed notification".into(),
                self_sent: false,
                notify: false,
                sender: None,
            })
            .unwrap();
        assert_eq!(
            engine.snapshot().unwrap()["accounts"][0]["notifications"],
            before
        );
        let batch = engine
            .request(Request::Sync {
                session: Session {
                    account: session.account.clone(),
                    generation: session.generation,
                },
                cursor: vec![],
            })
            .unwrap();
        assert_eq!(batch["commands"].as_array().unwrap().len(), 6);
        engine
            .control(Control::Revoke {
                account: "personal".into(),
            })
            .unwrap();
        assert!(engine
            .request(Request::Heartbeat {
                session,
                cursor: vec![]
            })
            .is_err());
    }

    #[test]
    fn contact_remark_and_privacy_edits_are_served_by_lookups_and_sync() {
        let scratch = wechat_platform::private_tempdir("simulator-contact-edit-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let mutate = |request: &wechat_protocol::ContactRpc| {
            engine
                .request(Request::ContactMutation {
                    session: session.clone(),
                    request: request.clone(),
                })
                .map(|reply| serde_json::from_value::<Vec<u8>>(reply).unwrap())
        };
        let remark = |raw: &[u8]| {
            let fields = p::decode(raw).unwrap();
            let remark = p::decode(p::data(&fields, 10).unwrap()).unwrap();
            String::from_utf8(p::data(&remark, 1).unwrap().to_vec()).unwrap()
        };
        let before = refreshed_contact(&engine, &session, "sim_mei");
        assert_eq!(remark(&before.raw), "");
        let rpc = wechat_protocol::contact_remark_request(&before, "Mei (book club)").unwrap();
        let reply = mutate(&rpc).unwrap();
        let decoded = wechat_protocol::decode_group_mutation(
            &wechat_protocol::GroupRpc {
                cgi: rpc.cgi,
                path: rpc.path.clone(),
                body: rpc.body.clone(),
                opcode: Some(2),
            },
            &reply,
            &[],
        )
        .unwrap();
        assert!(decoded.accepted);
        assert_eq!(
            remark(&refreshed_contact(&engine, &session, "sim_mei").raw),
            "Mei (book club)"
        );

        let state = authorization("personal", session.generation, device()).unwrap();
        let head = engine.snapshot().unwrap()["accounts"][0]["head"]
            .as_u64()
            .unwrap();
        let wanted = wechat_protocol::ContactPrivacySettings {
            chats_only: false,
            hide_my_posts: true,
            hide_their_posts: true,
        };
        let rpc = wechat_protocol::contact_privacy_request(
            &state,
            "sim_mei",
            &Default::default(),
            &wanted,
        )
        .unwrap();
        let reply =
            wechat_protocol::decode_contact_privacy_reply(&rpc, &mutate(&rpc).unwrap()).unwrap();
        assert!(reply.accepted && reply.item_codes == [0, 0]);
        let after = refreshed_contact(&engine, &session, "sim_mei");
        let fields = p::decode(&after.raw).unwrap();
        assert_eq!(p::scalar(&fields, 8).unwrap(), 1 | 0x100 | 0x10000);
        assert_eq!(remark(&after.raw), "Mei (book club)");
        // The change arrives as one full contact update through sync.
        let synced = engine
            .request(Request::Sync {
                session: session.clone(),
                cursor: encode_cursor(head).unwrap(),
            })
            .unwrap();
        assert_eq!(synced["commands"].as_array().unwrap().len(), 1);

        // A remark write copied from a stale record no longer matches the flags.
        let stale = wechat_protocol::contact_remark_request(&before, "Stale").unwrap();
        assert!(mutate(&stale).is_err());
        let cleared = wechat_protocol::contact_remark_request(&after, "").unwrap();
        mutate(&cleared).unwrap();
        assert_eq!(
            remark(&refreshed_contact(&engine, &session, "sim_mei").raw),
            ""
        );
        let group_like = wechat_protocol::contact_remark_request(
            &refreshed_contact(&engine, &session, "filehelper"),
            "No",
        );
        assert!(group_like.map_or(true, |rpc| mutate(&rpc).is_err()));
    }

    #[test]
    fn group_roster_omits_display_name_when_empty_and_includes_it_when_set() {
        let scratch = wechat_platform::private_tempdir("simulator-group-roster-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let state = authorization("personal", session.generation, device()).unwrap();
        let run_group = |action: &wechat_protocol::GroupMutation| -> Vec<u8> {
            let rpcs = wechat_protocol::group_mutation_requests(&state, action, false).unwrap();
            let mut last = vec![];
            for rpc in rpcs {
                let raw = engine
                    .request(Request::GroupMutation {
                        session: session.clone(),
                        request: rpc,
                    })
                    .unwrap();
                last = serde_json::from_value(raw).unwrap();
            }
            last
        };
        let create_reply = run_group(&wechat_protocol::GroupMutation::Create {
            members: vec!["sim_mei".into(), "sim_daniel".into()],
            name: Some("Roster test".into()),
        });
        let room = wechat_protocol::observed_created_group(&create_reply).unwrap();
        let fetch_roster = || {
            let raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::Room {
                        session: session.clone(),
                        room: room.clone(),
                    })
                    .unwrap(),
            )
            .unwrap();
            wechat_protocol::wire::decode_room(&raw, &room).unwrap()
        };

        // Initially no member has a group display name, so wire field 3 is omitted for all.
        let initial = fetch_roster();
        assert!(initial
            .members
            .iter()
            .all(|member| member.room_display_name.is_none()));

        // Setting own display name includes wire field 3 for self only.
        run_group(&wechat_protocol::GroupMutation::MyName {
            group_id: room.clone(),
            display_name: "Team lead".into(),
        });
        let named = fetch_roster();
        let self_member = named
            .members
            .iter()
            .find(|member| member.username == "sim_personal")
            .unwrap();
        assert_eq!(self_member.room_display_name.as_deref(), Some("Team lead"));
        assert!(named
            .members
            .iter()
            .filter(|member| member.username != "sim_personal")
            .all(|member| member.room_display_name.is_none()));

        // Clearing own display name omits wire field 3 again.
        run_group(&wechat_protocol::GroupMutation::MyName {
            group_id: room.clone(),
            display_name: String::new(),
        });
        let cleared = fetch_roster();
        assert!(cleared
            .members
            .iter()
            .all(|member| member.room_display_name.is_none()));
    }

    #[test]
    fn seed_groups_appends_versioned_contacts_and_serves_rosters_and_details() {
        let scratch = wechat_platform::private_tempdir("simulator-seed-groups-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        assert!(engine
            .control(Control::SeedGroups {
                account: "personal".into(),
                count: 0,
            })
            .is_err());
        assert!(engine
            .control(Control::SeedGroups {
                account: "personal".into(),
                count: 201,
            })
            .is_err());
        let seeded = engine
            .control(Control::SeedGroups {
                account: "personal".into(),
                count: 5,
            })
            .unwrap();
        let rooms: Vec<String> = seeded["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(rooms.len(), 5);
        let session = login(&engine, "personal");
        let batch: SyncBatch = serde_json::from_value(
            engine
                .request(Request::Sync {
                    session: session.clone(),
                    cursor: vec![],
                })
                .unwrap(),
        )
        .unwrap();
        // 4 base contacts + 1 initial message + 5 seeded group ModContact records.
        assert_eq!(batch.commands.len(), 10);
        for room in &rooms {
            let contact = refreshed_contact(&engine, &session, room);
            let fields = p::decode(&contact.raw).unwrap();
            assert_eq!(p::scalar(&fields, 53).unwrap(), 2);
            assert_eq!(p::scalar(&fields, 64).unwrap(), 2);
            let roster_raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::Room {
                        session: session.clone(),
                        room: room.clone(),
                    })
                    .unwrap(),
            )
            .unwrap();
            let roster = wechat_protocol::wire::decode_room(&roster_raw, room).unwrap();
            assert_eq!(roster.version, 2);
            assert_eq!(roster.members.len(), 3);
            let detail_raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::GroupDetail {
                        session: session.clone(),
                        room: room.clone(),
                    })
                    .unwrap(),
            )
            .unwrap();
            let detail = wechat_protocol::decode_group_detail(&detail_raw, room).unwrap();
            assert_eq!(detail.version, 2);
        }
    }
}
