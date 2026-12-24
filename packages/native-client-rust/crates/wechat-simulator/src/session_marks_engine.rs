//! Conversation read and unread marks: what this account sends its other
//! devices, and a mark one of them sends back.
use super::*;
use wechat_protocol::{SessionMarkNotification, SessionReadNotification};

/// Answer [`Request::Read`]: record a read that names its last message.
pub(super) fn read(
    db: &Connection,
    session: &Session,
    notification: &SessionReadNotification,
) -> Result<Value> {
    validate_destination(db, &session.account, &notification.peer_username)?;
    ensure!(
        notification.last_message_create_time > 0,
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
    let payload = serde_json::to_string(notification)?;
    record(db, session, &notification.client_message_id, &payload)
}

/// Answer [`Request::SessionMark`]: record a mark that names no message.
pub(super) fn mark(
    db: &Connection,
    session: &Session,
    notification: &SessionMarkNotification,
) -> Result<Value> {
    validate_destination(db, &session.account, &notification.peer_username)?;
    let payload = serde_json::to_string(notification)?;
    record(db, session, &notification.client_message_id, &payload)
}

fn record(db: &Connection, session: &Session, client_id: &str, payload: &str) -> Result<Value> {
    ensure!(
        client_id.len() <= 256 && !client_id.is_empty(),
        "invalid_read_notification"
    );
    let previous: Option<String> = db
        .query_row(
            "SELECT payload FROM read_receipts WHERE account=?1 AND client_id=?2",
            params![session.account, client_id],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        previous.as_ref().is_none_or(|value| value == payload),
        "read_identity_conflict"
    );
    db.execute(
        "INSERT OR IGNORE INTO read_receipts(account,client_id,payload) VALUES(?1,?2,?3)",
        params![session.account, client_id, payload],
    )?;
    Ok(json!({"accepted":true}))
}

/// Answer [`Control::ThreadUnread`] and [`Control::ThreadRead`]: queue another
/// device's mark in the form a phone sends. An unread mark names the chat only
/// as the outer recipient.
pub(super) fn remote_mark(db: &mut Connection, control: Control) -> Result<Value> {
    let (account, peer, notify_now, read) = match control {
        Control::ThreadUnread {
            account,
            peer,
            notify,
        } => (account, peer, notify, false),
        Control::ThreadRead {
            account,
            peer,
            notify,
        } => (account, peer, notify, true),
        _ => bail!("invalid_thread_mark"),
    };
    let (account, peer) = (account.as_str(), peer.as_str());
    validate_account(account)?;
    validate_peer(peer)?;
    seed(db, account)?;
    let tx = db.transaction()?;
    let now = clock(&tx)?;
    // Opening a chat and leaving it are two notices. A phone gives its times in
    // milliseconds, and a zero ID when the chat's last entry has none. The read
    // always uses that form; core tests cover notices with a real ID.
    let time = u64::from(now) * 1000;
    let last_message = |id: &str| {
        let arg = json!({"messageSvrId": id, "MsgCreateTime": time.to_string()});
        format!("<name>lastMessage</name>\n<arg>{arg}</arg>")
    };
    let contents = if read {
        let last_message = last_message("0");
        [2, 5]
            .map(|operation| {
                format!(
                    "<msg>\n<op id='{operation}'>\n<username>{peer}</username>\n{last_message}\n</op>\n</msg>"
                )
            })
            .to_vec()
    } else {
        let last_message = last_message("1234567890123456789");
        vec![format!(
            "<msg>\n<op id='13'>\n{last_message}\n</op>\n</msg>"
        )]
    };
    for content in &contents {
        let (_, command) = store_message(
            &tx,
            account,
            51,
            &own(account),
            peer,
            (content.as_bytes(), "<msgsource/>"),
            now,
        )?;
        append(&tx, account, &command)?;
    }
    if notify_now {
        notify(&tx, account, 1)?;
    }
    tx.commit()?;
    Ok(json!({"ok": true, "clock": clock(db)?}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::login;
    use wechat_protocol::{read_control::RemoteThreadUnread, SessionMark};

    #[test]
    fn marks_are_recorded_once_and_a_remote_mark_parses_as_the_daemon_reads_it() {
        let scratch = wechat_platform::private_tempdir("simulator-marks-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let mark = |mark, peer: &str| {
            engine.request(Request::SessionMark {
                session: session.clone(),
                notification: SessionMarkNotification {
                    peer_username: peer.into(),
                    mark,
                    client_message_id: "sim_mei1700000000".into(),
                },
            })
        };
        assert_eq!(
            mark(SessionMark::Unread, "sim_mei").unwrap()["accepted"],
            true
        );
        // The same ID with another meaning is a different request.
        assert!(mark(SessionMark::Read, "sim_mei").is_err());
        assert!(mark(SessionMark::Unread, "nobody").is_err());

        engine
            .control(Control::ThreadUnread {
                account: "personal".into(),
                peer: "sim_mei".into(),
                notify: true,
            })
            .unwrap();
        let batch: SyncBatch = serde_json::from_value(
            engine
                .request(Request::Sync {
                    session: session.clone(),
                    cursor: vec![],
                })
                .unwrap(),
        )
        .unwrap();
        let marks: Vec<_> = batch
            .commands
            .iter()
            .filter(|command| command.id == 5)
            .map(|command| {
                wechat_protocol::wire::decode_add_message(&command.payload, "sim_personal").unwrap()
            })
            .filter_map(|message| {
                wechat_protocol::read_control::parse_remote_thread_unread(&message, "sim_personal")
            })
            .collect();
        assert_eq!(
            marks,
            [RemoteThreadUnread {
                thread: "sim_mei".into()
            }]
        );
    }
}
