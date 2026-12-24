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
#[path = "favorites_engine.rs"]
mod favorites;
#[path = "group_engine.rs"]
mod groups;
#[path = "media_engine.rs"]
mod media;
#[path = "moments_engine.rs"]
mod moments;
#[path = "own_profile_engine.rs"]
mod own_profile;
#[path = "pat_engine.rs"]
mod pats;
#[path = "red_packet_engine.rs"]
mod red_packets;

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
        CREATE TABLE IF NOT EXISTS thread_folds(account TEXT NOT NULL, username TEXT NOT NULL, folded INTEGER NOT NULL, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS group_faults(account TEXT PRIMARY KEY, fault TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS saved_login_faults(account TEXT PRIMARY KEY, code INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS contact_settings(account TEXT NOT NULL, username TEXT NOT NULL, remark TEXT NOT NULL DEFAULT '', privacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS contact_notes(
            account TEXT NOT NULL, username TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
            image BLOB, upload_id TEXT, upload BLOB, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS contact_labels(account TEXT NOT NULL, id INTEGER NOT NULL, name TEXT NOT NULL, PRIMARY KEY(account,id));
        CREATE TABLE IF NOT EXISTS contact_label_sets(account TEXT NOT NULL, username TEXT NOT NULL, ids TEXT NOT NULL, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS metadata_faults(account TEXT NOT NULL, kind TEXT NOT NULL, remaining INTEGER NOT NULL, PRIMARY KEY(account,kind));
        CREATE TABLE IF NOT EXISTS typing_events(sequence INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, receiver TEXT NOT NULL, status TEXT NOT NULL);
        INSERT OR IGNORE INTO groups(account,room,name,members) SELECT account,room,name,members FROM group_creations;")?;
        moments::create(&db)?;
        own_profile::create(&db)?;
        contacts::openim::create(&db)?;
        favorites::create(&db)?;
        red_packets::init(&db)?;
        // Member and detail versions advance when another member changes a group.
        let versioned: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='version')",
            [],
            |r| r.get(0),
        )?;
        if !versioned {
            db.execute_batch("ALTER TABLE groups ADD COLUMN version INTEGER NOT NULL DEFAULT 1")?;
        }
        // This account's private remark and save-to-contacts setting per group.
        let remarked: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='remark')",
            [],
            |r| r.get(0),
        )?;
        if !remarked {
            db.execute_batch(
                "ALTER TABLE groups ADD COLUMN remark TEXT NOT NULL DEFAULT '';
                ALTER TABLE groups ADD COLUMN saved INTEGER NOT NULL DEFAULT 0;",
            )?;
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
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?;
        *self
            .requests
            .lock()
            .map_err(|_| anyhow::anyhow!("simulator_unavailable"))?
            .entry(request.op())
            .or_default() += 1;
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
            Request::GroupQrCode { session, room } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &room)?;
                Ok(serde_json::to_value(groups::qr_code(&room)?)?)
            }
            Request::OwnProfile { session } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::get_profile_raw(
                    &db,
                    &session.account,
                )?)?)
            }
            Request::OwnProfileOplog { session, ops } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::apply_oplogs_raw(
                    &db,
                    &session.account,
                    &ops,
                )?)?)
            }
            Request::UploadOwnAvatar {
                session,
                jpeg_bytes,
            } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::upload_avatar(
                    &db,
                    &session.account,
                    &jpeg_bytes,
                )?)?)
            }
            Request::OwnQrCode {
                session,
                style,
                reset,
            } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::qr_code_raw(
                    &db,
                    &session.account,
                    style,
                    reset,
                )?)?)
            }
            Request::DownloadOwnCover { session } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::download_cover(
                    &db,
                    &session.account,
                )?)?)
            }
            Request::UploadOwnCover {
                session,
                cover_bytes,
            } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(own_profile::upload_cover(
                    &db,
                    &session.account,
                    &cover_bytes,
                )?)?)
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
            Request::MomentNoticesRead {
                session,
                notification,
            } => moments::read_notices(&db, &session, &notification),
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
            Request::OpenImContact { session, username } => {
                check_session(&db, &session)?;
                Ok(serde_json::to_value(contacts::openim::lookup(
                    &db,
                    &session.account,
                    &username,
                )?)?)
            }
            Request::ContactRemarkImage { session, username } => {
                check_session(&db, &session)?;
                let image = contacts::notes::image(&db, &session.account, &username)?;
                Ok(serde_json::to_value(image)?)
            }
            Request::Avatar { session, username } => {
                check_session(&db, &session)?;
                validate_destination(&db, &session.account, &username)?;
                if let Some(custom) =
                    own_profile::avatar_bytes_if_own(&db, &session.account, &username)?
                {
                    return Ok(serde_json::to_value(custom)?);
                }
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
            Request::Moments { session, request } => moments::request(&mut db, &session, request),
            Request::Favorites { session, request } => {
                favorites::request(&mut db, &session, request)
            }
            Request::SyncTypingTickets {
                session,
                synckey,
                scene: _,
            } => sync_typing_tickets_rpc(&db, &session, synckey),
            Request::SendTyping {
                session,
                receiver,
                status,
            } => send_typing_rpc(&db, &session, &receiver, status),
            Request::StartLogin {
                account,
                device,
                computer_name,
                saved,
            } => {
                let computer_name = wechat_core::Core::check_computer_name(&computer_name)?;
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
            Request::PollLogin { challenge } => Ok(serde_json::to_value(read_challenge(
                &db, &challenge, false,
            )?)?),
            Request::RefreshLogin { challenge } => {
                let (account, device, computer): (String, String, String) = db.query_row(
                    "SELECT account,device,computer FROM challenges WHERE id=?1",
                    [&challenge],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                ensure!(
                    read_challenge(&db, &challenge, false)?.status == LoginStatus::Expired,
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
                let current = read_challenge(&db, &challenge, false)?;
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
                let mut selector = if head > sequence { 1 } else { 0 };
                if contacts::openim::has_pending(&db, &session.account, &cursor)? {
                    selector |= wechat_protocol::openim::OPENIM_SELECTOR;
                }
                Ok(serde_json::to_value(Heartbeat {
                    next_interval: 30,
                    selector,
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
            Request::SendPat {
                session,
                chat,
                patted,
                client_id,
            } => pats::send(&mut db, &session, &chat, &patted, &client_id),
            Request::RedPacket { session, request } => {
                red_packets::handle(&mut db, &session, request)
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
                    [&session.account],
                    |r| r.get(0),
                )?;
                let notified = sequence > after;
                let moments = moments::take_notice(&db, &session.account)?;
                let openim = if !notified && !moments {
                    contacts::openim::take_notice(&db, &session.account)?
                } else {
                    false
                };
                let favorites = if !notified && !moments && !openim {
                    favorites::take_notice(&db, &session.account)?
                } else {
                    false
                };
                Ok(serde_json::to_value(PollReply {
                    sequence,
                    notified,
                    moments,
                    openim,
                    favorites,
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
            Control::Pat {
                account,
                peer,
                sender,
                patted,
            } => pats::receive(
                &mut db,
                &account,
                &peer,
                sender.as_deref(),
                patted.as_deref(),
            )?,
            Control::MomentPost {
                account,
                author,
                text,
                notify,
                location,
                media,
                share,
                content_style,
            } => {
                let seed = moments::SeedPost {
                    location: location.as_deref(),
                    media: &media,
                    share: share.as_deref(),
                    content_style,
                };
                return moments::publish(
                    &mut db,
                    &account,
                    author.as_deref(),
                    &text,
                    notify,
                    &seed,
                );
            }
            Control::MomentAlbumNotice {
                account,
                author,
                notice,
            } => {
                moments::set_album_notice(&mut db, &account, &author, notice.as_deref())?;
            }
            Control::MomentAction {
                account,
                post,
                from,
                kind,
                text,
                comment,
                reply_to,
                image_count,
                sticker_count,
                notify,
            } => {
                let action = moments::Action {
                    post: &post,
                    from: &from,
                    kind,
                    text: text.as_deref(),
                    comment,
                    reply_to,
                    image_count,
                    sticker_count,
                };
                return moments::act(&mut db, &account, action, notify);
            }
            Control::MomentNoticesRead {
                account,
                up_to,
                notify,
            } => return moments::remote_notices_read(&mut db, &account, up_to, notify),
            Control::MomentFeedRead {
                account,
                up_to,
                notify,
            } => return moments::remote_feed_read(&mut db, &account, up_to, notify),
            Control::SeedFavorites {
                account,
                notify,
                include_media,
            } => {
                return favorites::seed_favorites(&mut db, &account, notify, include_media);
            }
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
            Control::SeedWecom { account } => {
                return contacts::openim::seed_contact(&mut db, &account);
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
                reply_to,
                self_sent,
            } => media::receive(
                &mut db,
                media::ReceiveMediaParams {
                    account: &account,
                    peer: &peer,
                    kind: &kind,
                    sender: sender.as_deref(),
                    reply_to: reply_to.as_deref(),
                    self_sent,
                },
            )?,
            Control::ReceiveMediaGroup {
                account,
                peer,
                items,
                sender,
                group_id,
                count,
                self_sent,
                reply_to,
            } => {
                return media::receive_group(
                    &mut db,
                    media::ReceiveGroupParams {
                        account: &account,
                        peer: &peer,
                        items: &items,
                        sender: sender.as_deref(),
                        group_id: group_id.as_deref(),
                        count,
                        self_sent,
                        reply_to: reply_to.as_deref(),
                    },
                );
            }
            Control::RecallMessage {
                account,
                peer,
                server_id,
                replacement_text,
                sender,
            } => media::recall_message(
                &mut db,
                &account,
                &peer,
                &server_id,
                replacement_text.as_deref(),
                sender.as_deref(),
            )?,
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
                    read_challenge(&db, &id, false)?.status != LoginStatus::Expired,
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
            if let Some(last) = accounts.last_mut() {
                last["moments"] = moments::snapshot(&db, &id)?;
            }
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

fn sync_typing_tickets_rpc(db: &Connection, session: &Session, synckey: u64) -> Result<Value> {
    check_session(db, session)?;
    let items = if synckey == 0 {
        ["sim_mei", "sim_daniel"]
            .into_iter()
            .map(|peer| {
                let mut ticket = vec![0x5a; 129];
                let name = peer.as_bytes();
                ticket[..name.len()].copy_from_slice(name);
                wechat_protocol::typing::TypingTicketItem {
                    username: peer.to_owned(),
                    ticket,
                    sub_type: 0,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(serde_json::to_value(
        wechat_protocol::typing::TypingTicketSyncReply {
            continue_flag: 0,
            synckey: synckey.max(1),
            reset: false,
            items,
        },
    )?)
}

fn send_typing_rpc(
    db: &Connection,
    session: &Session,
    receiver: &str,
    status: wechat_protocol::typing::TypingStatus,
) -> Result<Value> {
    check_session(db, session)?;
    ensure!(
        matches!(receiver, "sim_mei" | "sim_daniel"),
        "unknown_synthetic_peer"
    );
    let status_text = serde_json::to_value(status)?
        .as_str()
        .unwrap_or("typing")
        .to_owned();
    db.execute(
        "INSERT INTO typing_events(account, receiver, status) VALUES(?1, ?2, ?3)",
        params![session.account, receiver, status_text],
    )?;
    Ok(json!({ "accepted": true }))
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
    if validate_peer(peer).is_ok() || contacts::openim::is_contact(db, account, peer)? {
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
        let mut fields = vec![
            p::bytes(1, &p::bytes(1, id.as_bytes())),
            p::bytes(2, &p::bytes(1, name.as_bytes())),
            p::bytes(3, &p::bytes(1, initials.as_bytes())),
            p::bytes(4, &p::bytes(1, quan_pin.as_bytes())),
            p::uint(7, u32::MAX.into()),
            p::uint(8, if id == "filehelper" { 0 } else { 1 }),
        ];
        fields.extend(groups::profile_fields(&id));
        append(
            &tx,
            account,
            &SyncCommand {
                id: 2,
                payload: p::message(&fields)?,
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
    read_challenge(db, &id, true)
}
fn read_challenge(db: &Connection, id: &str, include_qr: bool) -> Result<Challenge> {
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
        qr_png: if saved || !include_qr {
            vec![]
        } else {
            qr_png(id)?
        },
        expires_at: expires,
        status,
    })
}
fn qr_png(id: &str) -> Result<Vec<u8>> {
    // A valid QR with a non-network synthetic payload, never a WeChat login URL.
    wechat_core::qr_png(&format!("agentwechat-simulator:login:{id}"))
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
/// The message stream's value (key ID 1) in a sync key. The hub merges the
/// Moments stream's key into the same key.
fn decode_cursor(cursor: &[u8]) -> Result<u64> {
    if cursor.is_empty() || cursor == [0] {
        return Ok(0);
    }
    let keys = wechat_protocol::wire::decode_cursor(cursor).context("invalid_simulator_cursor")?;
    ensure!(
        keys.iter()
            .all(|(id, _)| *id == 1 || *id == moments::KEY_ID || *id == contacts::openim::KEY_ID),
        "invalid_simulator_cursor"
    );
    Ok(keys
        .into_iter()
        .find(|(id, _)| *id == 1)
        .map_or(0, |(_, value)| value.into()))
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
#[path = "openim_engine_tests.rs"]
mod openim_tests;
#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
