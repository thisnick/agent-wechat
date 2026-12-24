//! A simulator group's administrators and join approval.
use super::*;

/// A member's flags outside and inside the administrator role.
const MEMBER: u64 = 0x1;
const ADMINISTRATOR: u64 = 0x800;

pub(super) fn upgrade(db: &Connection) -> Result<()> {
    let present: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='administrators')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        db.execute_batch(
            "ALTER TABLE groups ADD COLUMN administrators TEXT NOT NULL DEFAULT '[]';
            ALTER TABLE groups ADD COLUMN join_approval INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

pub(super) fn administrators(db: &Connection, account: &str, room: &str) -> Result<Vec<String>> {
    let saved: String = db.query_row(
        "SELECT administrators FROM groups WHERE account=?1 AND room=?2",
        params![account, room],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&saved)?)
}

pub(super) fn member_flags(administrators: &[String], member: &str) -> Vec<u8> {
    let administrator = administrators.iter().any(|id| id == member);
    p::uint(6, MEMBER | if administrator { ADMINISTRATOR } else { 0 })
}

/// WeChat sends the list only when the group has administrators.
pub(super) fn administrator_list(administrators: &[String]) -> Vec<Vec<u8>> {
    if administrators.is_empty() {
        return vec![];
    }
    let ids = administrators
        .iter()
        .map(|id| p::bytes(9, &p::bytes(1, id.as_bytes())));
    std::iter::once(p::uint(8, 1)).chain(ids).collect()
}

/// CGI 889 (add) and 259 (remove). Someone who isn't a member is accepted and ignored.
pub(super) fn set_administrators(
    db: &Connection,
    account: &str,
    fields: &[p::Field],
    add: bool,
) -> Result<()> {
    let room = text(fields, 2)?;
    validate_destination(db, account, &room)?;
    let members: String = db.query_row(
        "SELECT members FROM groups WHERE account=?1 AND room=?2",
        params![account, room],
        |r| r.get(0),
    )?;
    let members: Vec<String> = serde_json::from_str(&members)?;
    let member = text(fields, 3)?;
    let mut saved = administrators(db, account, &room)?;
    saved.retain(|id| *id != member);
    if add && members.contains(&member) {
        saved.push(member);
    }
    db.execute(
        "UPDATE groups SET administrators=?3,version=version+1 WHERE account=?1 AND room=?2",
        params![account, room, serde_json::to_string(&saved)?],
    )?;
    Ok(())
}

/// The access type (field 56) in a group's contact record.
pub(super) fn access_type(db: &Connection, account: &str, room: &str) -> Result<Vec<u8>> {
    let approval: bool = db.query_row(
        "SELECT join_approval FROM groups WHERE account=?1 AND room=?2",
        params![account, room],
        |r| r.get(0),
    )?;
    Ok(p::uint(56, if approval { 2 } else { 0 }))
}

/// Operation-log command 66.
pub(super) fn set_join_approval(
    db: &Connection,
    account: &str,
    room: &str,
    payload: &[p::Field],
) -> Result<()> {
    let required = match (p::scalar(payload, 2)?, p::scalar(payload, 3)?) {
        (2, 1) => true,
        (0, 0) => false,
        _ => bail!("invalid_simulator_group_request"),
    };
    db.execute(
        "UPDATE groups SET join_approval=?3,version=version+1 WHERE account=?1 AND room=?2",
        params![account, room, required],
    )?;
    Ok(())
}
