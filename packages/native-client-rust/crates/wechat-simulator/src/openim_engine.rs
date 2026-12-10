//! Synthetic WeCom (`@openim`) contacts in the simulator: CGI 806 edits
//! (`openimoplog`), CGI 810 sync (`openimsync`), CGI 453 company labels
//! (`getopenimresource`), and CGI 881 exact lookup (`getopenimcontact`).
//! Seeded only when requested via [`Control::SeedWecom`] so default accounts
//! stay unchanged for existing scenes and tests.
use super::*;
use wechat_protocol::openim::{DEL_CONTACT_COMMAND, MOD_CONTACT_COMMAND};

/// The synthetic WeCom contact identity.
pub(crate) const WECOM_PEER: &str = "sim_wecom@openim";
/// The OpenIM sync stream's key ID in the account's shared SyncKey.
pub(crate) const KEY_ID: u32 = 1002;

const APP_ID: &str = "sim_openim_acme";
const WORDING_ID: &str = "sim_wording_acme";
const COMPANY_NAME: &str = "Acme Corp";
const COMPANY_PINYIN: &str = "AC";
const COMPANY_QUAN_PIN: &str = "AcmeCorp";
const DEFAULT_NICKNAME: &str = "Lin Wu";
const DEFAULT_SEX: u64 = 1;
const DEFAULT_TICKET: &str = "sim_openim_ticket";
const DEFAULT_FINDER: &str = "acme_eng";
const CUSTOM_INFO_JSON: &str = concat!(
    r#"{"custom_info":["#,
    r#"{"title":"Department","detail":[{"action":0,"desc":"Partner Engineering","desc_type":0}]},"#,
    r#"{"title":"Email","detail":[{"action":3,"desc":"lin.wu@acme.example","desc_type":0,"action_param":{"mail_to":"lin.wu@acme.example"}}]},"#,
    r#"{"title":"Website","detail":[{"action":1,"desc":"acme.example","desc_type":0,"action_param":{"url":"https://acme.example"}}]}"#,
    r#"]}"#
);

pub(crate) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS openim_contacts(
            account TEXT NOT NULL, username TEXT NOT NULL, nickname TEXT NOT NULL,
            remark TEXT NOT NULL DEFAULT '', flag INTEGER NOT NULL DEFAULT 1,
            ext_flag INTEGER NOT NULL DEFAULT 0, deleted INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(account, username));
        CREATE TABLE IF NOT EXISTS openim_changes(
            account TEXT NOT NULL, sequence INTEGER NOT NULL, command TEXT NOT NULL,
            PRIMARY KEY(account, sequence));
        CREATE TABLE IF NOT EXISTS openim_streams(
            account TEXT PRIMARY KEY, notice INTEGER NOT NULL DEFAULT 0);",
    )?;
    Ok(())
}

fn head(db: &Connection, account: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(sequence), 0) FROM openim_changes WHERE account=?1",
        [account],
        |r| r.get(0),
    )?)
}

fn append_change(db: &Connection, account: &str, command: &SyncCommand) -> Result<()> {
    let next = head(db, account)? + 1;
    db.execute(
        "INSERT INTO openim_changes(account, sequence, command) VALUES(?1, ?2, ?3)",
        params![account, next, serde_json::to_string(command)?],
    )?;
    db.execute(
        "INSERT INTO openim_streams(account, notice) VALUES(?1, 1)
         ON CONFLICT(account) DO UPDATE SET notice=1",
        [account],
    )?;
    Ok(())
}

/// Whether `username` is a live seeded WeCom contact for `account`.
pub(crate) fn is_contact(db: &Connection, account: &str, username: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM openim_contacts WHERE account=?1 AND username=?2 AND deleted=0)",
        params![account, username],
        |r| r.get(0),
    )?)
}

/// Take a pending OpenIM push notice, delivering it once as a push notice does.
pub(crate) fn take_notice(db: &Connection, account: &str) -> Result<bool> {
    let changed = db.execute(
        "UPDATE openim_streams SET notice=0 WHERE account=?1 AND notice<>0",
        [account],
    )?;
    Ok(changed > 0)
}

/// Whether `account` has unread OpenIM changes past `cursor`.
pub(crate) fn has_pending(db: &Connection, account: &str, cursor: &[u8]) -> Result<bool> {
    let after = openim_cursor(cursor)?;
    Ok(head(db, account)? > after)
}

fn openim_cursor(cursor: &[u8]) -> Result<u64> {
    if cursor.is_empty() || cursor == [0] {
        return Ok(0);
    }
    let keys = wechat_protocol::wire::decode_cursor(cursor).context("invalid_simulator_cursor")?;
    Ok(keys
        .into_iter()
        .find(|(id, _)| *id == KEY_ID)
        .map_or(0, |(_, value)| value.into()))
}

fn encode_key(sequence: u64) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::uint(1, u64::from(KEY_ID)), p::uint(2, sequence)])?,
        ),
    ])
}

struct StoredContact {
    username: String,
    nickname: String,
    remark: String,
    flag: u64,
    ext_flag: u64,
}

fn load_contact(db: &Connection, account: &str, username: &str) -> Result<Option<StoredContact>> {
    db.query_row(
        "SELECT username, nickname, remark, flag, ext_flag
         FROM openim_contacts WHERE account=?1 AND username=?2 AND deleted=0",
        params![account, username],
        |r| {
            Ok(StoredContact {
                username: r.get(0)?,
                nickname: r.get(1)?,
                remark: r.get(2)?,
                flag: r.get(3)?,
                ext_flag: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn encode_record(contact: &StoredContact) -> Result<Vec<u8>> {
    let (nick_init, nick_pin) = groups::pinyin_fields(&contact.nickname);
    let (rem_init, rem_pin) = groups::pinyin_fields(&contact.remark);
    let custom_info = p::message(&[p::uint(1, 1), p::bytes(2, CUSTOM_INFO_JSON.as_bytes())])?;
    p::message(&[
        p::bytes(1, contact.username.as_bytes()),
        p::bytes(2, contact.nickname.as_bytes()),
        p::uint(3, contact.flag),
        p::bytes(4, contact.remark.as_bytes()),
        p::bytes(8, nick_init.as_bytes()),
        p::bytes(9, nick_pin.as_bytes()),
        p::bytes(10, rem_init.as_bytes()),
        p::bytes(11, rem_pin.as_bytes()),
        p::bytes(12, &custom_info),
        p::bytes(13, DEFAULT_TICKET.as_bytes()),
        p::bytes(14, APP_ID.as_bytes()),
        p::uint(15, DEFAULT_SEX),
        p::bytes(16, WORDING_ID.as_bytes()),
        p::bytes(17, DEFAULT_FINDER.as_bytes()),
        p::uint(21, contact.ext_flag),
    ])
}

/// Seed the synthetic WeCom contact for `account` and enqueue a command 400.
pub(crate) fn seed_contact(db: &mut Connection, account: &str) -> Result<Value> {
    super::seed(db, account)?;
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO openim_contacts(account, username, nickname, remark, flag, ext_flag, deleted)
         VALUES(?1, ?2, ?3, '', 1, 0, 0)
         ON CONFLICT(account, username)
         DO UPDATE SET nickname=excluded.nickname, remark='', flag=1, ext_flag=0, deleted=0",
        params![account, WECOM_PEER, DEFAULT_NICKNAME],
    )?;
    let stored = load_contact(&tx, account, WECOM_PEER)?.context("unknown_synthetic_peer")?;
    append_change(
        &tx,
        account,
        &SyncCommand {
            id: MOD_CONTACT_COMMAND,
            payload: encode_record(&stored)?,
        },
    )?;
    tx.commit()?;
    Ok(json!({"ok": true, "clock": clock(db)?, "contact": WECOM_PEER}))
}

fn text_field(fields: &[p::Field], number: u32) -> Result<String> {
    Ok(std::str::from_utf8(p::data(fields, number)?)?.into())
}

fn apply_setting(current: u64, bit: u64, setting: u64) -> Result<u64> {
    match setting {
        1 => Ok(current | bit),
        2 => Ok(current & !bit),
        _ => bail!("invalid_simulator_openim_request"),
    }
}

/// CGI 806 `openimoplog`: apply one WeCom change and queue sync command 400 or 402.
pub(crate) fn oplog(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let op_type = p::scalar(fields, 1)?;
    let body = p::decode(p::data(fields, 2)?)?;
    let username = text_field(&body, 1)?;
    let mut stored = load_contact(db, account, &username)?.context("unknown_synthetic_peer")?;
    match op_type {
        1 => stored.flag = apply_setting(stored.flag, 0x800, p::scalar(&body, 2)?)?,
        2 => stored.flag = apply_setting(stored.flag, 0x08, p::scalar(&body, 2)?)?,
        3 => stored.remark = text_field(&body, 2)?,
        4 => {
            db.execute(
                "UPDATE openim_contacts SET deleted=1 WHERE account=?1 AND username=?2",
                params![account, username],
            )?;
            append_change(
                db,
                account,
                &SyncCommand {
                    id: DEL_CONTACT_COMMAND,
                    payload: p::message(&[p::bytes(1, username.as_bytes())])?,
                },
            )?;
            return p::message(&[p::bytes(1, &p::int32(1, 0))]);
        }
        5 => stored.flag = apply_setting(stored.flag, 0x200, p::scalar(&body, 2)?)?,
        6 => stored.flag = apply_setting(stored.flag, 0x40, p::scalar(&body, 2)?)?,
        17 => stored.ext_flag = apply_setting(stored.ext_flag, 0x80, p::scalar(&body, 2)?)?,
        _ => bail!("unsupported_simulator_contact_operation"),
    }
    db.execute(
        "UPDATE openim_contacts SET remark=?3, flag=?4, ext_flag=?5
         WHERE account=?1 AND username=?2",
        params![
            account,
            username,
            stored.remark,
            stored.flag,
            stored.ext_flag
        ],
    )?;
    append_change(
        db,
        account,
        &SyncCommand {
            id: MOD_CONTACT_COMMAND,
            payload: encode_record(&stored)?,
        },
    )?;
    p::message(&[p::bytes(1, &p::int32(1, 0))])
}

/// CGI 810 `openimsync`: return queued WeCom commands past the OpenIM stream key.
pub(crate) fn sync(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let key = p::unbuffer(p::data(fields, 3)?)?;
    let after = openim_cursor(&key)?;
    let mut query = db.prepare(
        "SELECT sequence, command FROM openim_changes
         WHERE account=?1 AND sequence>?2 ORDER BY sequence LIMIT ?3",
    )?;
    let rows = query
        .query_map(params![account, after, PAGE_SIZE as u32], |r| {
            Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = rows.last().map_or(after, |r| r.0);
    let mut list_fields = vec![p::uint(1, rows.len() as u64)];
    for (_, raw) in &rows {
        let cmd: SyncCommand = serde_json::from_str(raw)?;
        let item = p::message(&[
            p::uint(1, cmd.id as u32 as u64),
            p::bytes(2, &p::buffer(&cmd.payload)),
        ])?;
        list_fields.push(p::bytes(2, &item));
    }
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::message(&list_fields)?),
        p::uint(3, 0),
        p::bytes(4, &p::buffer(&encode_key(next)?)),
    ])
}

/// CGI 453 `getopenimresource`: return the synthetic company wording.
pub(crate) fn resource(fields: &[p::Field]) -> Result<Vec<u8>> {
    let _language = text_field(fields, 1)?;
    let app_id = text_field(fields, 2)?;
    let mut reply = vec![
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::message(&[p::uint(1, 0)])?),
        p::bytes(3, &p::message(&[p::bytes(1, b"wework")])?),
    ];
    let requested: Vec<String> = fields
        .iter()
        .filter(|field| field.number == 3)
        .filter_map(|field| match &field.value {
            p::Value::Bytes(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
            _ => None,
        })
        .collect();
    if app_id == APP_ID && (requested.is_empty() || requested.iter().any(|id| id == WORDING_ID)) {
        let wording = p::message(&[
            p::bytes(1, WORDING_ID.as_bytes()),
            p::bytes(2, COMPANY_NAME.as_bytes()),
            p::bytes(3, COMPANY_PINYIN.as_bytes()),
            p::bytes(4, COMPANY_QUAN_PIN.as_bytes()),
        ])?;
        reply.push(p::bytes(4, &wording));
    }
    p::message(&reply)
}

/// CGI 881 `getopenimcontact`: return the exact WeCom record or ret = -1 when absent.
pub(crate) fn lookup(db: &Connection, account: &str, username: &str) -> Result<Vec<u8>> {
    let Some(stored) = load_contact(db, account, username)? else {
        return p::message(&[p::int32(1, -1)]);
    };
    p::message(&[p::int32(1, 0), p::bytes(2, &encode_record(&stored)?)])
}
