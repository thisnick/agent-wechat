//! Messages pinned in the simulator's groups, in the reply layouts the
//! protocol crate reads.
use super::*;
use wechat_protocol::GroupPinChange;

/// WeChat keeps five pins for a group.
const MAX_PINS: i64 = 5;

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
            p::uint(1, row.get::<_, u32>(0)?.into()),
            p::bytes(2, row.get::<_, String>(1)?.as_bytes()),
            p::uint(3, row.get::<_, String>(2)?.parse()?),
            p::uint(4, row.get::<_, u32>(3)?.into()),
            p::bytes(5, row.get::<_, String>(4)?.as_bytes()),
            p::bytes(6, row.get::<_, String>(5)?.as_bytes()),
            p::bytes(7, &[]),
        ])?;
        items.push(p::bytes(1, &item));
    }
    p::message(&items)
}

/// Pin or unpin a message. A sixth pin removes the earliest one. The reply carries the pin's number, as WeChat's does.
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
    let server_id = change.server_id().to_string();
    let current: Option<u32> = db
        .query_row(
            "SELECT id FROM group_message_pins WHERE account=?1 AND room=?2 AND server_id=?3",
            params![session.account, room, server_id],
            |row| row.get(0),
        )
        .optional()?;
    let id = match (change, current) {
        (GroupPinChange::Pin { .. }, Some(id)) => id,
        (
            GroupPinChange::Pin {
                message_type,
                summary,
                sender,
                ..
            },
            None,
        ) => {
            let id: u32 = db.query_row(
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
                    message_type,
                    summary,
                    sender,
                    own(&session.account)
                ],
            )?;
            db.execute(
                "DELETE FROM group_message_pins WHERE account=?1 AND room=?2 AND id NOT IN(
                    SELECT id FROM group_message_pins WHERE account=?1 AND room=?2
                    ORDER BY id DESC LIMIT ?3)",
                params![session.account, room, MAX_PINS],
            )?;
            id
        }
        (_, current) => {
            db.execute(
                "DELETE FROM group_message_pins WHERE account=?1 AND room=?2 AND server_id=?3",
                params![session.account, room, server_id],
            )?;
            current.unwrap_or_default()
        }
    };
    p::message(&[p::bytes(1, &p::int32(1, 0)), p::uint(2, id.into())])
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
        let pin_message = |server_id| GroupPinChange::Pin {
            server_id,
            message_type: 1,
            summary: "Bring water".into(),
            sender: "sim_mei".into(),
        };
        let pin = pin_message(u64::MAX);
        let listed = send(&pin);
        assert_eq!(send(&pin), listed);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].server_id, u64::MAX);
        assert_eq!(listed[0].summary, "Bring water");
        assert_eq!(listed[0].sender, "sim_mei");
        assert_eq!(listed[0].pinned_by, own("personal"));
        let unpin = GroupPinChange::Unpin {
            server_id: u64::MAX,
        };
        assert!(send(&unpin).is_empty());
        for server_id in 1..=5 {
            send(&pin_message(server_id));
        }
        // The sixth pin replaces the first.
        let servers: Vec<_> = send(&pin_message(6)).iter().map(|p| p.server_id).collect();
        assert_eq!(servers, [6, 5, 4, 3, 2]);
        assert!(change(&db, &session, "sim_mei", &pin).is_err());
    }
}
