//! Messages pinned in the simulator's groups, in the reply layouts the
//! protocol crate reads.
use super::*;
use wechat_protocol::{GroupPinAction, GroupPinChange};

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS group_message_pins(
            account TEXT NOT NULL, room TEXT NOT NULL, id INTEGER NOT NULL,
            server_id TEXT NOT NULL, type INTEGER NOT NULL, summary TEXT NOT NULL,
            sender TEXT NOT NULL, pinned_by TEXT NOT NULL,
            PRIMARY KEY(account,room,id), UNIQUE(account,room,server_id));",
    )?;
    Ok(())
}

/// The pin list inside a group's details, newest first. Empty when nothing is
/// pinned.
pub(super) fn list(db: &Connection, account: &str, room: &str) -> Result<Vec<u8>> {
    let mut statement = db.prepare(
        "SELECT id,pinned_by,server_id,type,summary,sender FROM group_message_pins
        WHERE account=?1 AND room=?2 ORDER BY id DESC",
    )?;
    let mut rows = statement.query(params![account, room])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let item = p::message(&[
            p::int32(1, row.get(0)?),
            p::bytes(2, row.get::<_, String>(1)?.as_bytes()),
            p::uint(3, row.get::<_, String>(2)?.parse()?),
            p::int32(4, row.get(3)?),
            p::bytes(5, row.get::<_, String>(4)?.as_bytes()),
            p::bytes(6, row.get::<_, String>(5)?.as_bytes()),
            p::bytes(7, &[]),
        ])?;
        items.push(p::bytes(1, &item));
    }
    p::message(&items)
}

/// Pin or unpin a message. The reply carries the pin's number, as WeChat's does.
pub(super) fn change(
    db: &Connection,
    session: &Session,
    room: &str,
    change: &GroupPinChange,
) -> Result<Vec<u8>> {
    check_session(db, session)?;
    validate_destination(db, &session.account, room)?;
    ensure!(
        room.ends_with("@chatroom"),
        "invalid_simulator_group_request"
    );
    let server_id = change.server_id.to_string();
    let current: Option<i32> = db
        .query_row(
            "SELECT id FROM group_message_pins WHERE account=?1 AND room=?2 AND server_id=?3",
            params![session.account, room, server_id],
            |row| row.get(0),
        )
        .optional()?;
    let id = match (change.action, current) {
        (GroupPinAction::Pin, Some(id)) => id,
        (GroupPinAction::Pin, None) => {
            let id: i32 = db.query_row(
                "SELECT COALESCE(MAX(id),0)+1 FROM group_message_pins WHERE account=?1 AND room=?2",
                params![session.account, room],
                |row| row.get(0),
            )?;
            db.execute(
                "INSERT INTO group_message_pins(
                    account,room,id,server_id,type,summary,sender,pinned_by)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    session.account,
                    room,
                    id,
                    server_id,
                    change.message_type,
                    change.summary,
                    change.sender,
                    own(&session.account)
                ],
            )?;
            id
        }
        (GroupPinAction::Unpin, current) => {
            db.execute(
                "DELETE FROM group_message_pins WHERE account=?1 AND room=?2 AND server_id=?3",
                params![session.account, room, server_id],
            )?;
            current.unwrap_or_default()
        }
    };
    p::message(&[p::bytes(1, &p::int32(1, 0)), p::int32(2, id)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_pinned_once_listed_and_unpinned() {
        let scratch = wechat_platform::private_tempdir("simulator-group-pins-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = super::super::tests::login(&engine, "personal");
        let room = "simroom_pins@chatroom";
        let db = engine.db.lock().unwrap();
        db.execute(
            "INSERT INTO groups(account,room,name,members) VALUES('personal',?1,'Pins','[]')",
            [room],
        )
        .unwrap();
        let pins = || {
            let detail = groups::detail(&db, &session, room).unwrap();
            wechat_protocol::decode_group_pins(&detail).unwrap()
        };
        let send = |request: &GroupPinChange| {
            let reply = change(&db, &session, room, request).unwrap();
            wechat_protocol::decode_group_pin_change(&reply).unwrap();
            pins()
        };
        assert!(pins().is_empty());
        let pin = GroupPinChange::pin(u64::MAX, 1, "Bring water".into(), "sim_mei".into(), 1);
        let listed = send(&pin);
        assert_eq!(send(&pin), listed);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].server_id, u64::MAX);
        assert_eq!(listed[0].summary, "Bring water");
        assert_eq!(listed[0].sender, "sim_mei");
        assert_eq!(listed[0].pinned_by, own("personal"));
        assert!(send(&GroupPinChange::unpin(&listed[0], 1)).is_empty());
        assert!(change(&db, &session, "sim_mei", &pin).is_err());
    }
}
