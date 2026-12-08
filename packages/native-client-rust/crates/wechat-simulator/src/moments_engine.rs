//! Moments in the synthetic service: this account's own posts, enough for
//! posting (CGI 209), deleting (CGI 218) and the feed, album and single-post
//! reads the hub makes around them. A post is stored as the post XML the hub
//! sent, with the ID the service assigns in its `<id>`.
use super::*;

/// Post IDs count up from here: real ones are unsigned 64-bit values above
/// `i64::MAX`, which the hub stores as negative signed values.
const FIRST_ID: u64 = 14_200_000_000_000_000_000;
/// Posts per feed or album page.
const PAGE: i64 = 10;
/// The XML a post starts with before the service gives it an ID.
const UNASSIGNED: &str = "<TimelineObject><id>0</id>";
const MAX_XML: usize = 64 * 1024;

fn table(db: &Connection) -> Result<()> {
    db.execute_batch(concat!(
        "CREATE TABLE IF NOT EXISTS moments(seq INTEGER PRIMARY KEY AUTOINCREMENT,",
        "account TEXT NOT NULL,client_id TEXT NOT NULL,create_time INTEGER NOT NULL,",
        "xml TEXT NOT NULL,UNIQUE(account,client_id))"
    ))?;
    Ok(())
}

fn moment(account: &str, seq: i64, create_time: u32, xml: String) -> Result<SimMoment> {
    Ok(SimMoment {
        id: FIRST_ID + u64::try_from(seq)?,
        username: own(account),
        create_time,
        xml,
    })
}

/// The row sequence of a post ID, or `None` for an ID the service never gave.
fn seq(id: u64) -> Option<i64> {
    id.checked_sub(FIRST_ID)
        .and_then(|seq| i64::try_from(seq).ok())
}

/// This account's posts older than `max_id` (all when it is 0), newest first.
fn page(db: &Connection, account: &str, max_id: u64) -> Result<Vec<SimMoment>> {
    let below = if max_id == 0 {
        i64::MAX
    } else {
        seq(max_id).unwrap_or(0)
    };
    let mut statement = db.prepare(
        "SELECT seq,create_time,xml FROM moments WHERE account=?1 AND seq<?2 ORDER BY seq DESC LIMIT ?3",
    )?;
    let rows = statement.query_map(params![account, below, PAGE], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, u32>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (seq, time, xml) = row?;
        moment(account, seq, time, xml)
    })
    .collect()
}

fn post(
    db: &mut Connection,
    account: &str,
    client_id: &str,
    create_time: u32,
    xml: &str,
) -> Result<SimMoment> {
    let author = format!("{UNASSIGNED}<username>{}</username>", own(account));
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 64
            && xml.len() <= MAX_XML
            && xml.starts_with(&author),
        "invalid_moment_post"
    );
    let tx = db.transaction()?;
    let present: Option<(i64, u32, String)> = tx
        .query_row(
            "SELECT seq,create_time,xml FROM moments WHERE account=?1 AND client_id=?2",
            params![account, client_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let stored = if let Some((seq, time, xml)) = present {
        moment(account, seq, time, xml)?
    } else {
        tx.execute(
            "INSERT INTO moments(account,client_id,create_time,xml) VALUES(?1,?2,?3,'')",
            params![account, client_id, create_time],
        )?;
        let seq = tx.last_insert_rowid();
        let id = FIRST_ID + u64::try_from(seq)?;
        let xml = format!("<TimelineObject><id>{id}</id>{}", &xml[UNASSIGNED.len()..]);
        tx.execute("UPDATE moments SET xml=?1 WHERE seq=?2", params![xml, seq])?;
        moment(account, seq, create_time, xml)?
    };
    tx.commit()?;
    Ok(stored)
}

/// Answer [`Request::Moments`].
pub(super) fn request(
    db: &mut Connection,
    session: &Session,
    request: MomentsRpc,
) -> Result<Value> {
    check_session(db, session)?;
    table(db)?;
    let account = session.account.as_str();
    Ok(match request {
        MomentsRpc::Post {
            client_id,
            create_time,
            xml,
        } => serde_json::to_value(post(db, account, &client_id, create_time, &xml)?)?,
        MomentsRpc::Delete { id } => {
            if let Some(seq) = seq(id) {
                db.execute(
                    "DELETE FROM moments WHERE account=?1 AND seq=?2",
                    params![account, seq],
                )?;
            }
            Value::Null
        }
        MomentsRpc::Feed { max_id } => serde_json::to_value(page(db, account, max_id)?)?,
        // Other accounts' albums hold no posts here.
        MomentsRpc::Album { username, max_id } if username == own(account) => {
            serde_json::to_value(page(db, account, max_id)?)?
        }
        MomentsRpc::Album { .. } => json!([]),
        MomentsRpc::Detail { id } => {
            let Some(row) = seq(id) else {
                return Ok(Value::Null);
            };
            let found: Option<(u32, String)> = db
                .query_row(
                    "SELECT create_time,xml FROM moments WHERE account=?1 AND seq=?2",
                    params![account, row],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match found {
                Some((time, xml)) => serde_json::to_value(moment(account, row, time, xml)?)?,
                None => Value::Null,
            }
        }
    })
}

#[cfg(test)]
#[path = "moments_engine_tests.rs"]
mod tests;
