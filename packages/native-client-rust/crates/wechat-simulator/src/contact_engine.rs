//! Contact edits the hub sends as contact RPCs: the personal remark (operation-log
//! opcode 2 carrying a full `ModContact`), relationship privacy (CGI 3990) and
//! contact labels (CGIs 635 to 639, in `label_engine.rs`).
//! Replies take the shapes `decode_group_mutation` and
//! `decode_contact_privacy_reply` accept. Core keeps admission, receipts and
//! projection; the simulator only stores the result and serves it in lookups.
use super::*;
use wechat_protocol::ContactRpc;

#[path = "label_engine.rs"]
pub(super) mod labels;
#[path = "contact_notes_engine.rs"]
pub(super) mod notes;
#[path = "openim_engine.rs"]
pub(super) mod openim;

/// Chats Only, Hide My Posts and Hide Their Posts, as contact flag bits.
pub(super) const PRIVACY_MASKS: u64 = 0x800000 | 0x100 | 0x10000;
/// Star and Block, as contact flag bits.
pub(super) const MARK_MASKS: u64 = 0x40 | 0x08;
/// The synthetic friends whose remark and privacy can change.
const FRIENDS: [&str; 2] = ["sim_mei", "sim_daniel"];

fn text(fields: &[p::Field], field: u32) -> Result<String> {
    Ok(std::str::from_utf8(p::data(fields, field)?)?.into())
}
fn sk(fields: &[p::Field], field: u32) -> Result<String> {
    text(&p::decode(p::data(fields, field)?)?, 1)
}
fn friend(username: &str) -> Result<()> {
    ensure!(FRIENDS.contains(&username), "unknown_synthetic_peer");
    Ok(())
}

/// The saved remark and privacy bits for a contact; empty and none by default.
pub(super) fn settings(db: &Connection, account: &str, username: &str) -> Result<(String, u64)> {
    Ok(db
        .query_row(
            "SELECT remark,privacy FROM contact_settings WHERE account=?1 AND username=?2",
            params![account, username],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default())
}

/// The tables that hold contacts' settings, notes, labels and WeCom records.
pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS contact_notifications(
            account TEXT NOT NULL, username TEXT NOT NULL, muted INTEGER NOT NULL,
            PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS contact_settings(
            account TEXT NOT NULL, username TEXT NOT NULL, remark TEXT NOT NULL DEFAULT '',
            privacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS contact_notes(
            account TEXT NOT NULL, username TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '', image BLOB, upload_id TEXT, upload BLOB,
            PRIMARY KEY(account,username));
        CREATE TABLE IF NOT EXISTS contact_labels(
            account TEXT NOT NULL, id INTEGER NOT NULL, name TEXT NOT NULL,
            PRIMARY KEY(account,id));
        CREATE TABLE IF NOT EXISTS contact_label_sets(
            account TEXT NOT NULL, username TEXT NOT NULL, ids TEXT NOT NULL,
            PRIMARY KEY(account,username));",
    )?;
    super::official_accounts::create(db)?;
    openim::create(db)
}

fn save(db: &Connection, account: &str, username: &str, remark: &str, privacy: u64) -> Result<()> {
    db.execute(
        "INSERT INTO contact_settings(account, username, remark, privacy) VALUES(?1,?2,?3,?4)
         ON CONFLICT(account,username) DO UPDATE SET remark=excluded.remark,privacy=excluded.privacy",
        params![account, username, remark, privacy],
    )?;
    Ok(())
}

pub(super) fn mutate(db: &mut Connection, session: &Session, rpc: &ContactRpc) -> Result<Vec<u8>> {
    check_session(db, session)?;
    let fields = p::decode(&rpc.body)?;
    let tx = db.transaction()?;
    let reply = match rpc.cgi {
        106 => super::official_accounts::search(&fields)?,
        137 => super::official_accounts::follow(&tx, &session.account, &fields)?,
        359 => super::official_accounts::click_menu(&tx, &session.account, &fields)?,
        453 => openim::resource(&fields)?,
        681 => mod_contact(&tx, &session.account, &fields)?,
        575 => notes::upload(&tx, &session.account, &fields)?,
        576 => notes::remove_image(&tx, &session.account, &fields)?,
        806 => openim::oplog(&tx, &session.account, &fields)?,
        810 => openim::sync(&tx, &session.account, &fields)?,
        3990 => privacy(&tx, &session.account, &fields)?,
        635..=639 => labels::mutate(&tx, &session.account, rpc.cgi, &fields)?,
        _ => bail!("unsupported_simulator_contact_operation"),
    };
    tx.commit()?;
    Ok(reply)
}

/// Operation-log opcode 54, a private description, or opcode 2: a full `ModContact` replacing the personal remark
/// (fields 10–12) or toggling one mark bit (Star `0x40` or Block `0x08`) in field 8.
fn mod_contact(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let list = p::decode(p::data(fields, 1)?)?;
    ensure!(
        p::scalar(&list, 1)? == 1,
        "invalid_simulator_contact_request"
    );
    let item = p::decode(p::data(&list, 2)?)?;
    let payload = p::unbuffer(p::data(&item, 2)?)?;
    match p::scalar(&item, 1)? {
        2 => {}
        4 => {
            let del = p::decode(&payload)?;
            let username = sk(&del, 1)?;
            ensure!(
                super::official_accounts::is_known(&username),
                "unsupported_simulator_contact_operation"
            );
            super::official_accounts::unfollow(db, account, &username)?;
            return accepted();
        }
        54 => {
            notes::set_description(db, account, &payload)?;
            return accepted();
        }
        _ => bail!("unsupported_simulator_contact_operation"),
    }
    let payload = p::decode(&payload)?;
    let username = sk(&payload, 1)?;
    let is_oa = super::official_accounts::is_known(&username);
    if !is_oa {
        friend(&username)?;
    }
    for n in 1..=14 {
        ensure!(
            p::optional(&payload, n)?.is_some(),
            "incomplete_simulator_contact"
        );
    }
    // The hub copies the record from a fresh lookup, so only the remark or one
    // mark bit in field 8 may differ from the current record.
    let current = p::decode(&groups::contact(db, account, &username)?)?;
    ensure!(
        p::scalar(&payload, 7)? == p::scalar(&current, 7)?,
        "invalid_simulator_contact_flags"
    );
    let current_flag = p::scalar(&current, 8)?;
    let new_flag = p::scalar(&payload, 8)?;
    let diff = current_flag ^ new_flag;
    if is_oa {
        ensure!(
            diff.count_ones() == 1 && diff == 0x40,
            "invalid_simulator_contact_flags"
        );
        super::official_accounts::set_starred(db, account, &username, new_flag & 0x40 != 0)?;
        return accepted();
    }
    let (current_remark, current_bits) = settings(db, account, &username)?;
    if diff == 0 {
        ensure!(
            sk(&payload, 11)?.is_empty() && sk(&payload, 12)?.is_empty(),
            "invalid_simulator_contact_request"
        );
        save(db, account, &username, &sk(&payload, 10)?, current_bits)?;
    } else {
        ensure!(
            diff.count_ones() == 1 && diff & MARK_MASKS == diff,
            "invalid_simulator_contact_flags"
        );
        ensure!(
            sk(&payload, 10)? == current_remark,
            "invalid_simulator_contact_request"
        );
        let next_bits = (current_bits & !diff) | (new_flag & diff);
        save(db, account, &username, &current_remark, next_bits)?;
    }
    accepted()
}

/// The reply to one accepted command. No push follows: the hub confirms
/// remarks and descriptions with an exact lookup and applies accepted
/// star/block flags directly to the profile, as with WeChat.
fn accepted() -> Result<Vec<u8>> {
    p::message(&[
        p::int32(1, 0),
        p::bytes(
            2,
            &p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(0)), p::bytes(3, b"")])?,
        ),
    ])
}

/// CGI 3990: one item per changed mask for a single contact, each echoed with code 0.
fn privacy(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let count = usize::try_from(p::scalar(fields, 2)?)?;
    let mut peer: Option<String> = None;
    let mut flags = 0;
    let mut results = Vec::new();
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("invalid_simulator_privacy_request")
        };
        let item = p::decode(raw)?;
        let username = text(&item, 1)?;
        friend(&username)?;
        if peer.is_none() {
            flags = settings(db, account, &username)?.1;
        }
        ensure!(
            peer.get_or_insert_with(|| username.clone()) == &username,
            "invalid_simulator_privacy_request"
        );
        let mask = p::scalar(&item, 2)?;
        ensure!(
            mask.count_ones() == 1 && mask & PRIVACY_MASKS == mask,
            "invalid_simulator_privacy_request"
        );
        flags = match p::scalar(&item, 3)? {
            1 => flags | mask,
            2 => flags & !mask,
            _ => bail!("invalid_simulator_privacy_request"),
        };
        results.push(p::bytes(
            3,
            &p::message(&[p::uint(1, 0), p::bytes(2, raw)])?,
        ));
    }
    ensure!(
        count > 0 && results.len() == count,
        "invalid_simulator_privacy_request"
    );
    let username = peer.context("invalid_simulator_privacy_request")?;
    let (remark, _) = settings(db, account, &username)?;
    save(db, account, &username, &remark, flags)?;
    // WeChat confirms a relationship change with a full contact update.
    append(
        db,
        account,
        &SyncCommand {
            id: 2,
            payload: groups::contact(db, account, &username)?,
        },
    )?;
    notify(db, account, 1)?;
    let mut reply = vec![p::bytes(1, &p::int32(1, 0)), p::uint(2, count as u64)];
    reply.extend(results);
    p::message(&reply)
}
