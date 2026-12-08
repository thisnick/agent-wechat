//! Contact labels (CGIs 635 to 639) in the shapes `wechat_protocol::contact_labels`
//! builds and decodes. The account's labels and each contact's label IDs are kept
//! in the simulator database. Like WeChat, setting a contact's labels (638), or
//! deleting a label a contact has (636), sends the contact back through sync with
//! its label IDs in ModContact field 61; nothing announces label list changes.
use super::*;

/// The account's labels in list order.
fn list(db: &Connection, account: &str) -> Result<Vec<(u32, String)>> {
    let mut query =
        db.prepare("SELECT id,name FROM contact_labels WHERE account=?1 ORDER BY id")?;
    let rows = query.query_map(params![account], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn labels_reply(labels: &[(u32, String)]) -> Result<Vec<u8>> {
    let mut reply = vec![p::bytes(1, &p::uint(1, 0)), p::uint(2, labels.len() as u64)];
    for (id, name) in labels {
        reply.push(p::bytes(
            3,
            &p::message(&[p::bytes(1, name.as_bytes()), p::uint(2, u64::from(*id))])?,
        ));
    }
    p::message(&reply)
}

fn ack() -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, &p::uint(1, 0))])
}

fn ids(text: &str) -> Result<Vec<u32>> {
    wechat_protocol::contact_labels::parse_label_ids(text)
}

/// A contact's saved label IDs as WeChat sends them in field 61; `None` when
/// the contact has no labels, because WeChat then leaves field 61 out (seen
/// live after clearing a contact's labels).
pub(crate) fn label_set(db: &Connection, account: &str, username: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT ids FROM contact_label_sets WHERE account=?1 AND username=?2",
            params![account, username],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .filter(|ids| !ids.is_empty()))
}

fn save_set(db: &Connection, account: &str, username: &str, ids: &[u32]) -> Result<()> {
    let text = wechat_protocol::contact_labels::join_label_ids(ids)?;
    db.execute(
        "INSERT INTO contact_label_sets(account,username,ids) VALUES(?1,?2,?3) ON CONFLICT(account,username) DO UPDATE SET ids=excluded.ids",
        params![account, username, text],
    )?;
    // WeChat sends the changed contact back through contact sync.
    append(
        db,
        account,
        &SyncCommand {
            id: 2,
            payload: groups::contact(db, account, username)?,
        },
    )?;
    notify(db, account, 1)
}

pub(super) fn mutate(
    db: &Connection,
    account: &str,
    cgi: u16,
    fields: &[p::Field],
) -> Result<Vec<u8>> {
    match cgi {
        639 => labels_reply(&list(db, account)?),
        635 => create(db, account, fields),
        637 => rename(db, account, fields),
        636 => delete(db, account, fields),
        638 => assign(db, account, fields),
        _ => bail!("unsupported_simulator_contact_operation"),
    }
}

/// CGI 635: new IDs follow the largest one used; a name already in the list is refused.
fn create(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let count = usize::try_from(p::scalar(fields, 2)?)?;
    let mut created = Vec::new();
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("invalid_simulator_label_request")
        };
        let pair = p::decode(raw)?;
        ensure!(
            p::scalar(&pair, 2)? == u64::from(u32::MAX),
            "invalid_simulator_label_request"
        );
        let name = std::str::from_utf8(p::data(&pair, 1)?)?.to_owned();
        ensure!(
            !list(db, account)?.iter().any(|(_, saved)| *saved == name),
            "simulator_label_name_taken"
        );
        let id: u32 = db.query_row(
            "SELECT coalesce(max(id),0)+1 FROM contact_labels WHERE account=?1",
            params![account],
            |r| r.get(0),
        )?;
        db.execute(
            "INSERT INTO contact_labels(account,id,name) VALUES(?1,?2,?3)",
            params![account, id, name],
        )?;
        created.push((id, name));
    }
    ensure!(
        count > 0 && created.len() == count,
        "invalid_simulator_label_request"
    );
    labels_reply(&created)
}

/// CGI 637: `{2: {1: name, 2: id}}` for a saved label.
fn rename(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let pair = p::decode(p::data(fields, 2)?)?;
    let name = std::str::from_utf8(p::data(&pair, 1)?)?;
    let id = u32::try_from(p::scalar(&pair, 2)?)?;
    let changed = db.execute(
        "UPDATE contact_labels SET name=?3 WHERE account=?1 AND id=?2",
        params![account, id, name],
    )?;
    ensure!(changed == 1, "unknown_simulator_label");
    ack()
}

/// CGI 636: removes the labels, and from every contact that has them.
fn delete(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let gone = ids(std::str::from_utf8(p::data(fields, 2)?)?)?;
    ensure!(!gone.is_empty(), "invalid_simulator_label_request");
    for id in &gone {
        db.execute(
            "DELETE FROM contact_labels WHERE account=?1 AND id=?2",
            params![account, id],
        )?;
    }
    let sets: Vec<(String, String)> = {
        let mut query =
            db.prepare("SELECT username,ids FROM contact_label_sets WHERE account=?1")?;
        let rows = query.query_map(params![account], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (username, text) in sets {
        let before = ids(&text)?;
        let kept: Vec<u32> = before
            .iter()
            .copied()
            .filter(|id| !gone.contains(id))
            .collect();
        if kept.len() != before.len() {
            save_set(db, account, &username, &kept)?;
        }
    }
    ack()
}

/// CGI 638: each entry replaces one friend's label set with saved label IDs.
fn assign(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    let count = usize::try_from(p::scalar(fields, 2)?)?;
    let saved: Vec<u32> = list(db, account)?.into_iter().map(|(id, _)| id).collect();
    let mut seen = 0;
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("invalid_simulator_label_request")
        };
        let entry = p::decode(raw)?;
        let username = std::str::from_utf8(p::data(&entry, 1)?)?;
        friend(username)?;
        let wanted = ids(std::str::from_utf8(p::data(&entry, 2)?)?)?;
        ensure!(
            wanted.iter().all(|id| saved.contains(id)),
            "unknown_simulator_label"
        );
        save_set(db, account, username, &wanted)?;
        seen += 1;
    }
    ensure!(
        count > 0 && seen == count,
        "invalid_simulator_label_request"
    );
    ack()
}
