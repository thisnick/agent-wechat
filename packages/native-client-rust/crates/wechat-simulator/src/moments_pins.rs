//! Pinned posts in the synthetic service: which of an account's own posts are
//! pinned to the top of its album.
use super::*;

/// `SnsObject` field that is 1 for a pinned post.
const IS_TOP: u32 = 52;

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS moment_pins(
            account TEXT NOT NULL,
            post INTEGER NOT NULL,
            PRIMARY KEY(account, post)
        );",
    )?;
    Ok(())
}

/// Pin one of the account's own posts, or take its pin away. Another author's
/// post is refused.
pub(super) fn pin(db: &Connection, account: &str, id: u64, pinned: bool) -> Result<()> {
    ensure!(
        post_author(db, account, id)? == own(account),
        "invalid_moment_pin"
    );
    let statement = if pinned {
        "INSERT OR IGNORE INTO moment_pins(account, post) VALUES(?1, ?2)"
    } else {
        "DELETE FROM moment_pins WHERE account=?1 AND post=?2"
    };
    db.execute(statement, params![account, id as i64])?;
    Ok(())
}

/// The post's pin as an `SnsObject` field.
pub(super) fn field(db: &Connection, account: &str, id: u64) -> Result<Vec<u8>> {
    let pinned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM moment_pins WHERE account=?1 AND post=?2)",
        params![account, id as i64],
        |r| r.get(0),
    )?;
    Ok(p::uint(IS_TOP, u64::from(pinned)))
}

/// The posts `author` pinned, newest first, as repeated field `number`.
pub(super) fn posts(
    db: &Connection,
    account: &str,
    author: &str,
    number: u32,
) -> Result<Vec<Vec<u8>>> {
    let ids = db
        .prepare(
            "SELECT p.id FROM moment_posts p JOIN moment_pins n ON n.account=p.account AND n.post=p.id \
             WHERE p.account=?1 AND p.author=?2 ORDER BY p.id DESC",
        )?
        .query_map(params![account, author], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut posts = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(post) = object(db, account, id as u64)? {
            posts.push(p::bytes(number, &post));
        }
    }
    Ok(posts)
}
