//! Moments in the synthetic service: posts with their likes and comments, and
//! the Moments sync stream. A post reaches the account as a sync object
//! (command 45) and a contact's like, comment or comment deletion as an action
//! group (command 46), both under the stream's own ID in the account's shared
//! sync key. The account can also publish and delete its own posts and read
//! feed and album pages; a post it published is stored as the post XML the
//! hub sent, with the ID the service assigns in its `<id>`. Replies are the
//! raw responses the native client decodes. Their layout follows the protocol
//! crate's decoders, and all values are synthetic.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use wechat_protocol::moments::{SnsActionKind, SyncItem, SYNC_CMD_ACTION_GROUP, SYNC_CMD_OBJECT};

#[path = "moments_media_fixture.rs"]
mod media_fixture;

pub(super) use media_fixture::{render_jpeg, render_png, SeedPost};

/// The Moments stream's ID in the shared sync key. WeChat assigns Moments key
/// IDs; this one is synthetic.
pub(super) const KEY_ID: u32 = 1001;
/// Post IDs count up from here: above what a JavaScript number holds exactly,
/// below what SQLite stores as a signed integer.
const FIRST_POST: u64 = 9_000_000_000_000_000_001;
/// Most sync commands in one reply; the rest wait for the next sync.
const PAGE: u32 = 32;
/// An action that concerns the account, as a post of its own.
const RELATED: u64 = 0x20000;
const LIKE: u32 = 1;
const COMMENT: u32 = 2;
/// Posts per feed or album page.
const PAGE_POSTS: u32 = 10;
/// The XML a post starts with before the service gives it an ID.
const UNASSIGNED: &str = "<TimelineObject><id>0</id>";
const MAX_XML: usize = 64 * 1024;

pub(super) fn create(db: &Connection) -> Result<()> {
    pins::create(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS moment_posts(account TEXT NOT NULL, id INTEGER NOT NULL,
            author TEXT NOT NULL, created INTEGER NOT NULL, text TEXT NOT NULL,
            comments INTEGER NOT NULL DEFAULT 0, seed_xml TEXT, PRIMARY KEY(account,id));
        CREATE TABLE IF NOT EXISTS moment_reactions(account TEXT NOT NULL, post INTEGER NOT NULL,
            kind INTEGER NOT NULL, comment INTEGER NOT NULL, username TEXT NOT NULL,
            text TEXT NOT NULL, created INTEGER NOT NULL, client_id TEXT NOT NULL,
            reply_comment INTEGER NOT NULL DEFAULT 0, reply_username TEXT NOT NULL DEFAULT '',
            image_count INTEGER NOT NULL DEFAULT 0, sticker_count INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(account,post,kind,comment,username));
        CREATE TABLE IF NOT EXISTS moment_changes(account TEXT NOT NULL, sequence INTEGER NOT NULL,
            command TEXT NOT NULL, PRIMARY KEY(account,sequence));
        CREATE TABLE IF NOT EXISTS moment_published(account TEXT NOT NULL, id INTEGER NOT NULL,
            client_id TEXT NOT NULL, xml TEXT NOT NULL, PRIMARY KEY(account,id),
            UNIQUE(account,client_id));
        CREATE TABLE IF NOT EXISTS moment_streams(account TEXT PRIMARY KEY,
            waiting INTEGER NOT NULL DEFAULT 0, notices INTEGER NOT NULL DEFAULT 0,
            returned INTEGER NOT NULL DEFAULT 0, repeats INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS moment_notice_reads(account TEXT PRIMARY KEY,
            last_cutoff INTEGER NOT NULL DEFAULT 0, count INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS moment_album_notices(account TEXT NOT NULL, author TEXT NOT NULL,
            notice TEXT NOT NULL, PRIMARY KEY(account,author));",
    )?;
    // Upgrade persisted `--data-dir` workspaces created before rich Moments seed/reply columns existed.
    for (table, column, sql) in [
        (
            "moment_posts",
            "seed_xml",
            "ALTER TABLE moment_posts ADD COLUMN seed_xml TEXT",
        ),
        (
            "moment_reactions",
            "reply_comment",
            "ALTER TABLE moment_reactions ADD COLUMN reply_comment INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "moment_reactions",
            "reply_username",
            "ALTER TABLE moment_reactions ADD COLUMN reply_username TEXT NOT NULL DEFAULT ''",
        ),
        (
            "moment_reactions",
            "image_count",
            "ALTER TABLE moment_reactions ADD COLUMN image_count INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "moment_reactions",
            "sticker_count",
            "ALTER TABLE moment_reactions ADD COLUMN sticker_count INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        let present: bool = db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name=?1)"),
            params![column],
            |r| r.get(0),
        )?;
        if !present {
            db.execute_batch(sql)?;
        }
    }
    Ok(())
}

/// Answer [`Request::Moments`] with the raw response.
pub(super) fn request(db: &mut Connection, session: &Session, rpc: MomentsRpc) -> Result<Value> {
    check_session(db, session)?;
    let account = &session.account;
    let raw = match rpc {
        MomentsRpc::Sync { key } => sync(db, account, &key)?,
        MomentsRpc::Post { id } => p::message(&[
            ok()?,
            object(db, account, id)?.map_or_else(Vec::new, |post| p::bytes(2, &post)),
        ])?,
        MomentsRpc::Comment {
            id,
            client_id,
            text,
            reply_comment_id,
            reply_username,
        } => {
            let reply = reply_comment_id.map(|cid| (cid, reply_username.as_deref().unwrap_or("")));
            react(db, account, id, &client_id, text.as_deref(), reply)?;
            let post = object(db, account, id)?.context("unknown_synthetic_moment")?;
            p::message(&[ok()?, p::bytes(2, &post)])?
        }
        MomentsRpc::ObjectOp { id, comment } => {
            post_author(db, account, id)?;
            let own = own(account);
            match comment {
                None => db.execute(
                    "DELETE FROM moment_reactions WHERE account=?1 AND post=?2 AND kind=?3 AND username=?4",
                    params![account, id as i64, LIKE, own],
                )?,
                Some(comment) => db.execute(
                    "DELETE FROM moment_reactions WHERE account=?1 AND post=?2 AND kind=?3 AND comment=?4 \
                     AND username=?5",
                    params![account, id as i64, COMMENT, comment, own],
                )?,
            };
            p::message(&[ok()?])?
        }
        MomentsRpc::Publish {
            client_id,
            create_time,
            xml,
        } => {
            let id = publish_own(db, account, &client_id, create_time, &xml)?;
            let post = object(db, account, id)?.context("unknown_synthetic_moment")?;
            p::message(&[ok()?, p::bytes(2, &post)])?
        }
        MomentsRpc::Pin { id, pinned } => {
            pins::pin(db, account, id, pinned)?;
            p::message(&[ok()?])?
        }
        MomentsRpc::PinnedPosts { username } => {
            let posts = pins::posts(db, account, &username, 2)?;
            p::message(&[vec![ok()?], posts].concat())?
        }
        MomentsRpc::DeletePost { id } => {
            delete_own(db, account, id)?;
            p::message(&[ok()?])?
        }
        MomentsRpc::Feed { max_id } => {
            let (posts, _) = page(db, account, None, max_id)?;
            p::message(&[vec![ok()?], posts].concat())?
        }
        MomentsRpc::Album { username, max_id } => {
            let (posts, total) = page(db, account, Some(&username), max_id)?;
            let notice = album_notice(db, account, &username)?;
            let is_end = posts.len() < PAGE_POSTS as usize;
            let mut fields = vec![if is_end && notice.is_some() {
                p::bytes(1, &p::uint(1, 2003))
            } else {
                ok()?
            }];
            fields.extend(posts);
            fields.push(p::uint(5, total));
            if is_end {
                if let Some(tip) = notice {
                    fields.push(p::bytes(12, tip.as_bytes()));
                }
            }
            if max_id == 0 {
                fields.extend(pins::posts(db, account, &username, 19)?);
            }
            p::message(&fields)?
        }
        MomentsRpc::Media { url, thumb, video } => {
            let bytes = media_fixture::media_bytes(&url, thumb, video)?;
            return Ok(json!(STANDARD.encode(bytes)));
        }
    };
    Ok(serde_json::to_value(raw)?)
}

/// Store a post the account published and return its ID. A client ID already
/// used returns the post it published.
fn publish_own(
    db: &mut Connection,
    account: &str,
    client_id: &str,
    create_time: u32,
    xml: &str,
) -> Result<u64> {
    let author = format!("{UNASSIGNED}<username>{}</username>", own(account));
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 64
            && xml.len() <= MAX_XML
            && xml.starts_with(&author),
        "invalid_moment_post"
    );
    let tx = db.transaction()?;
    let known: Option<i64> = tx
        .query_row(
            "SELECT id FROM moment_published WHERE account=?1 AND client_id=?2",
            params![account, client_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = known {
        return Ok(id as u64);
    }
    let id = next_post_id(&tx, account)?;
    tx.execute(
        "INSERT INTO moment_posts(account,id,author,created,text) VALUES(?1,?2,?3,?4,'')",
        params![account, id as i64, own(account), create_time],
    )?;
    let xml = format!("<TimelineObject><id>{id}</id>{}", &xml[UNASSIGNED.len()..]);
    tx.execute(
        "INSERT INTO moment_published(account,id,client_id,xml) VALUES(?1,?2,?3,?4)",
        params![account, id as i64, client_id, xml],
    )?;
    tx.commit()?;
    Ok(id)
}

/// The next post ID: above every post stored or published, deleted ones
/// included, as WeChat never gives an ID twice.
fn next_post_id(db: &Connection, account: &str) -> Result<u64> {
    let last: Option<i64> = db.query_row(
        "SELECT MAX(id) FROM (SELECT id FROM moment_posts WHERE account=?1 \
         UNION ALL SELECT id FROM moment_published WHERE account=?1)",
        [account],
        |r| r.get(0),
    )?;
    Ok(last.map_or(FIRST_POST, |last| last as u64 + 1))
}

/// Delete one of the account's own posts with its likes and comments. A post
/// that is gone is not an error; another author's post is refused.
fn delete_own(db: &mut Connection, account: &str, id: u64) -> Result<()> {
    let tx = db.transaction()?;
    let author: Option<String> = tx
        .query_row(
            "SELECT author FROM moment_posts WHERE account=?1 AND id=?2",
            params![account, id as i64],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(author) = author {
        ensure!(author == own(account), "invalid_moment_delete");
        // Its published XML stays, so its ID is never given again.
        tx.execute(
            "DELETE FROM moment_posts WHERE account=?1 AND id=?2",
            params![account, id as i64],
        )?;
        tx.execute(
            "DELETE FROM moment_reactions WHERE account=?1 AND post=?2",
            params![account, id as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// One feed page, or with `author` one album page: posts older than `max_id`
/// (the newest when it is 0), newest first, each as an `ObjectList` entry
/// (field 4), with the album's total post count.
fn page(
    db: &Connection,
    account: &str,
    author: Option<&str>,
    max_id: u64,
) -> Result<(Vec<Vec<u8>>, u64)> {
    let below = if max_id == 0 { i64::MAX } else { max_id as i64 };
    let ids = db
        .prepare(
            "SELECT id FROM moment_posts WHERE account=?1 AND id<?2 AND (?3 IS NULL OR author=?3) \
             ORDER BY id DESC LIMIT ?4",
        )?
        .query_map(params![account, below, author, PAGE_POSTS], |r| {
            r.get::<_, i64>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total: u64 = db.query_row(
        "SELECT count(*) FROM moment_posts WHERE account=?1 AND (?2 IS NULL OR author=?2)",
        params![account, author],
        |r| r.get(0),
    )?;
    let mut posts = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(post) = object(db, account, id as u64)? {
            posts.push(p::bytes(4, &post));
        }
    }
    Ok((posts, total))
}

/// A `BaseResponse` with code 0.
fn ok() -> Result<Vec<u8>> {
    Ok(p::bytes(1, &p::uint(1, 0)))
}

/// The commands after the stream's value in `key`, and a key with the last
/// one's sequence. A key behind what was already returned is counted.
fn sync(db: &Connection, account: &str, key: &[u8]) -> Result<Vec<u8>> {
    let after = key_value(key)?;
    stream(db, account)?;
    db.execute(
        "UPDATE moment_streams SET repeats=repeats+1 WHERE account=?1 AND returned>?2",
        params![account, after],
    )?;
    ensure!(after <= head(db, account)?, "simulator_cursor_ahead");
    let rows = db
        .prepare(
            "SELECT sequence,command FROM moment_changes WHERE account=?1 AND sequence>?2 \
             ORDER BY sequence LIMIT ?3",
        )?
        .query_map(params![account, after, PAGE], |r| {
            Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = rows.last().map_or(after, |row| row.0);
    let mut list = vec![p::uint(1, rows.len() as u64)];
    for (_, command) in rows {
        let item: SyncItem = serde_json::from_str(&command)?;
        list.push(p::bytes(
            2,
            &p::message(&[p::int32(1, item.id), p::bytes(2, &p::buffer(&item.payload))])?,
        ));
    }
    db.execute(
        "UPDATE moment_streams SET returned=?2 WHERE account=?1",
        params![account, next],
    )?;
    let key = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::uint(1, KEY_ID.into()), p::uint(2, next)])?,
        ),
    ])?;
    p::message(&[
        ok()?,
        p::bytes(2, &p::message(&list)?),
        p::uint(3, 0),
        p::bytes(4, &p::buffer(&key)),
    ])
}

/// The stream's value in a sync key, 0 when the key does not hold it.
pub(super) fn key_value(key: &[u8]) -> Result<u64> {
    if key.is_empty() || key == [0] {
        return Ok(0);
    }
    Ok(wechat_protocol::wire::decode_cursor(key)?
        .into_iter()
        .find(|(id, _)| *id == KEY_ID)
        .map_or(0, |(_, value)| value.into()))
}

fn head(db: &Connection, account: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM moment_changes WHERE account=?1",
        [account],
        |r| r.get(0),
    )?)
}

/// The account's stream row, created on first use.
fn stream(db: &Connection, account: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO moment_streams(account) VALUES(?1)",
        [account],
    )?;
    Ok(())
}

/// Add a command to the stream and, with `notify`, leave a Moments notice for
/// the next poll.
fn append(db: &Connection, account: &str, id: i32, payload: Vec<u8>, notify: bool) -> Result<()> {
    stream(db, account)?;
    let command = serde_json::to_string(&SyncItem { id, payload })?;
    db.execute(
        "INSERT INTO moment_changes(account,sequence,command) VALUES(?1,?2,?3)",
        params![account, head(db, account)? + 1, command],
    )?;
    if notify {
        db.execute(
            "UPDATE moment_streams SET waiting=1,notices=notices+1 WHERE account=?1",
            [account],
        )?;
    }
    Ok(())
}

/// Take the account's waiting Moments notice, if any.
pub(super) fn take_notice(db: &Connection, account: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE moment_streams SET waiting=0 WHERE account=?1 AND waiting=1",
        [account],
    )? == 1)
}

/// The account's Moments counts for the state report: the stream's head, the
/// notices raised, the syncs whose key was behind one already returned, and
/// outbound Moments notice read notifications recorded for this account.
pub(super) fn snapshot(db: &Connection, account: &str) -> Result<Value> {
    let (notices, repeats): (u64, u64) = db
        .query_row(
            "SELECT notices,repeats FROM moment_streams WHERE account=?1",
            [account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let (last_read_cutoff, read_notifications): (u32, u64) = db
        .query_row(
            "SELECT last_cutoff,count FROM moment_notice_reads WHERE account=?1",
            [account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    Ok(json!({
        "head": head(db, account)?,
        "notices": notices,
        "repeats": repeats,
        "lastReadCutoff": last_read_cutoff,
        "readNotifications": read_notifications,
    }))
}

/// Answer [`Request::MomentNoticesRead`]: record the outbound `StatusNotify`
/// opcode 7 (`MomentsUnreadMsgStatus`) notification for this session.
pub(super) fn read_notices(
    db: &Connection,
    session: &Session,
    notification: &wechat_protocol::MomentNoticesReadNotification,
) -> Result<Value> {
    check_session(db, session)?;
    ensure!(
        notification.max_create_time > 0
            && !notification.client_message_id.is_empty()
            && notification.client_message_id.len() <= 256
            && !notification.client_message_id.chars().any(char::is_control),
        "invalid_moment_notices_read_notification"
    );
    db.execute(
        "INSERT INTO moment_notice_reads(account,last_cutoff,count) VALUES(?1,?2,1)
         ON CONFLICT(account) DO UPDATE SET
           last_cutoff = MAX(last_cutoff, excluded.last_cutoff),
           count = count + 1",
        params![session.account, notification.max_create_time],
    )?;
    Ok(json!({"accepted": true}))
}

/// Answer [`Control::MomentNoticesRead`]: queue an incoming `AddMsg` type 51
/// (`StatusNotify` opcode 7, `MomentsUnreadMsgStatus`) on the account's main
/// sync stream so another device's mark-read syncs into `sns/sns.db`.
pub(super) fn remote_notices_read(
    db: &mut Connection,
    account: &str,
    up_to: Option<u32>,
    notify_now: bool,
) -> Result<Value> {
    let arg = up_to.map_or_else(String::new, |cutoff| cutoff.to_string());
    let xml =
        format!("<msg><op id=\"7\"><name>MomentsUnreadMsgStatus</name><arg>{arg}</arg></op></msg>");
    queue_self_status_control(db, account, &xml, notify_now)
}

/// Answer [`Control::MomentFeedRead`]: queue an incoming `AddMsg` type 51
/// (`StatusNotify` opcode 9, `MomentsTimelineStatus`) on the account's main
/// sync stream so another device's feed read syncs into `sns/sns.db`.
pub(super) fn remote_feed_read(
    db: &mut Connection,
    account: &str,
    up_to: Option<u32>,
    notify_now: bool,
) -> Result<Value> {
    let arg = up_to.map_or_else(String::new, |cutoff| format!("{cutoff},{cutoff}"));
    let xml =
        format!("<msg><op id=\"9\"><name>MomentsTimelineStatus</name><arg>{arg}</arg></op></msg>");
    queue_self_status_control(db, account, &xml, notify_now)
}

fn queue_self_status_control(
    db: &mut Connection,
    account: &str,
    xml: &str,
    notify_now: bool,
) -> Result<Value> {
    validate_account(account)?;
    seed(db, account)?;
    let tx = db.transaction()?;
    let self_user = own(account);
    let (_, command) = store_message(
        &tx,
        account,
        51,
        &self_user,
        &self_user,
        (xml.as_bytes(), "<msgsource/>"),
        clock(&tx)?,
    )?;
    super::append(&tx, account, &command)?;
    if notify_now {
        super::notify(&tx, account, 1)?;
    }
    tx.commit()?;
    Ok(json!({"ok": true, "clock": clock(db)?}))
}

fn post_author(db: &Connection, account: &str, id: u64) -> Result<String> {
    db.query_row(
        "SELECT author FROM moment_posts WHERE account=?1 AND id=?2",
        params![account, id as i64],
        |r| r.get(0),
    )
    .optional()?
    .context("unknown_synthetic_moment")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Read an album's configured visibility footer notice, if any.
fn album_notice(db: &Connection, account: &str, author: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT notice FROM moment_album_notices WHERE account=?1 AND author=?2",
            params![account, author],
            |r| r.get(0),
        )
        .optional()?)
}

/// Answer [`Control::MomentAlbumNotice`]: set or clear the album visibility footer.
pub(super) fn set_album_notice(
    db: &mut Connection,
    account: &str,
    author: &str,
    notice: Option<&str>,
) -> Result<()> {
    validate_account(account)?;
    validate_peer(author)?;
    match notice.filter(|v| !v.is_empty()) {
        Some(text) => {
            ensure!(text.len() <= 512, "invalid_moment_text");
            db.execute(
                "INSERT OR REPLACE INTO moment_album_notices(account,author,notice) VALUES(?1,?2,?3)",
                params![account, author, text],
            )?;
        }
        None => {
            db.execute(
                "DELETE FROM moment_album_notices WHERE account=?1 AND author=?2",
                params![account, author],
            )?;
        }
    }
    Ok(())
}

/// The post as an `SnsObject`, with its likes and comments, or `None`.
fn object(db: &Connection, account: &str, id: u64) -> Result<Option<Vec<u8>>> {
    let Some((author, created, text, seed_xml)) = db
        .query_row(
            "SELECT author,created,text,seed_xml FROM moment_posts WHERE account=?1 AND id=?2",
            params![account, id as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let published: Option<String> = db
        .query_row(
            "SELECT xml FROM moment_published WHERE account=?1 AND id=?2",
            params![account, id as i64],
            |r| r.get(0),
        )
        .optional()?;
    let xml = published.or(seed_xml).unwrap_or_else(|| {
        format!(
            "<TimelineObject><id>{id}</id><username>{author}</username><createTime>{created}</createTime>\
             <contentDesc>{}</contentDesc><ContentObject><contentStyle>2</contentStyle></ContentObject>\
             </TimelineObject>",
            escape(&text)
        )
    });
    let mut likes = Vec::new();
    let mut comments = Vec::new();
    let mut query = db.prepare(
        "SELECT kind,comment,username,text,created,reply_comment,reply_username,image_count,sticker_count \
         FROM moment_reactions WHERE account=?1 AND post=?2 ORDER BY created,comment",
    )?;
    let rows = query.query_map(params![account, id as i64], |r| {
        Ok((
            r.get::<_, u32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, u32>(4)?,
            r.get::<_, i32>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, u32>(7)?,
            r.get::<_, u32>(8)?,
        ))
    })?;
    for row in rows {
        let (
            kind,
            comment,
            username,
            text,
            created,
            reply_comment,
            reply_username,
            image_count,
            sticker_count,
        ) = row?;
        let mut info_fields = vec![
            p::bytes(1, username.as_bytes()),
            p::bytes(2, username.as_bytes()),
            p::uint(4, kind.into()),
            p::bytes(5, text.as_bytes()),
            p::uint(6, created.into()),
            p::int32(7, comment),
        ];
        if reply_comment != 0 {
            info_fields.push(p::int32(8, reply_comment));
        }
        if !reply_username.is_empty() {
            info_fields.push(p::bytes(9, reply_username.as_bytes()));
        }
        if sticker_count > 0 {
            for idx in 0..sticker_count.min(4) {
                let md5 = format!("{:032x}", idx + 1);
                let emoji = p::message(&[p::bytes(1, md5.as_bytes())])?;
                info_fields.push(p::bytes(15, &emoji));
            }
            info_fields.push(p::uint(16, sticker_count.min(4).into()));
        }
        if image_count > 0 {
            info_fields.push(p::uint(20, image_count.into()));
        }
        let info = p::message(&info_fields)?;
        if kind == LIKE {
            likes.push(p::bytes(9, &info));
        } else {
            comments.push(p::bytes(12, &info));
        }
    }
    let mut fields = vec![
        p::uint(1, id),
        p::bytes(2, author.as_bytes()),
        p::bytes(3, author.as_bytes()),
        p::uint(4, created.into()),
        p::bytes(5, &p::buffer(xml.as_bytes())),
        p::uint(7, likes.len() as u64),
    ];
    fields.extend(likes);
    fields.push(p::uint(10, comments.len() as u64));
    fields.extend(comments);
    fields.push(pins::field(db, account, id)?);
    Ok(Some(p::message(&fields)?))
}

/// Extra metadata for a stored reaction row.
#[derive(Default)]
struct ReactionExtra<'a> {
    reply_comment: i32,
    reply_username: &'a str,
    image_count: u32,
    sticker_count: u32,
}

/// The account's like, or with `text` its comment, on a post. A client ID
/// already used, or a second like, changes nothing.
fn react(
    db: &Connection,
    account: &str,
    id: u64,
    client_id: &str,
    text: Option<&str>,
    reply: Option<(i32, &str)>,
) -> Result<()> {
    post_author(db, account, id)?;
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 256
            && text.is_none_or(|t| !t.is_empty() && t.len() <= 2000),
        "invalid_moment_reaction"
    );
    let known: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM moment_reactions WHERE account=?1 AND client_id=?2)",
        params![account, client_id],
        |r| r.get(0),
    )?;
    if known {
        return Ok(());
    }
    let extra = match reply {
        Some((reply_comment, reply_username)) => ReactionExtra {
            reply_comment,
            reply_username,
            ..Default::default()
        },
        None => ReactionExtra::default(),
    };
    add_reaction(db, account, id, &own(account), text, client_id, &extra)?;
    Ok(())
}

/// Store a like or comment and return its 32-bit comment ID (0 for a like).
/// Comment IDs count up per post and are not reused after a deletion.
fn add_reaction(
    db: &Connection,
    account: &str,
    id: u64,
    username: &str,
    text: Option<&str>,
    client_id: &str,
    extra: &ReactionExtra<'_>,
) -> Result<i32> {
    let (kind, comment) = match text {
        None => (LIKE, 0),
        Some(_) => (
            COMMENT,
            db.query_row(
                "UPDATE moment_posts SET comments=comments+1 WHERE account=?1 AND id=?2 RETURNING comments",
                params![account, id as i64],
                |r| r.get::<_, i32>(0),
            )?,
        ),
    };
    db.execute(
        "INSERT OR IGNORE INTO moment_reactions(\
            account,post,kind,comment,username,text,created,client_id,\
            reply_comment,reply_username,image_count,sticker_count\
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![
            account,
            id as i64,
            kind,
            comment,
            username,
            text.unwrap_or_default(),
            clock(db)?,
            client_id,
            extra.reply_comment,
            extra.reply_username,
            extra.image_count,
            extra.sticker_count,
        ],
    )?;
    Ok(comment)
}

/// Answer [`Control::MomentPost`]: store the post and add it to the stream.
pub(super) fn publish(
    db: &mut Connection,
    account: &str,
    author: Option<&str>,
    text: &str,
    notify: bool,
    seed: &SeedPost<'_>,
) -> Result<Value> {
    validate_account(account)?;
    let author = match author {
        Some(author) => {
            validate_peer(author)?;
            author.to_owned()
        }
        None => own(account),
    };
    ensure!(
        text.len() <= 2000 && (!text.is_empty() || !seed.is_plain_text()),
        "invalid_moment_text"
    );
    let tx = db.transaction()?;
    let id = next_post_id(&tx, account)?;
    let created = clock(&tx)?;
    let seed_xml = if seed.is_plain_text() {
        None
    } else {
        Some(media_fixture::build_timeline_xml(
            id, &author, created, text, seed,
        )?)
    };
    tx.execute(
        "INSERT INTO moment_posts(account,id,author,created,text,seed_xml) VALUES(?1,?2,?3,?4,?5,?6)",
        params![account, id as i64, author, created, text, seed_xml],
    )?;
    let post = object(&tx, account, id)?.context("unknown_synthetic_moment")?;
    append(&tx, account, SYNC_CMD_OBJECT, post, notify)?;
    tx.commit()?;
    Ok(json!({"id": id.to_string()}))
}

/// A contact's action on a post, from [`Control::MomentAction`].
pub(super) struct Action<'a> {
    pub post: &'a str,
    pub from: &'a str,
    pub kind: MomentActionKind,
    pub text: Option<&'a str>,
    pub comment: Option<i32>,
    pub reply_to: Option<i32>,
    pub image_count: u32,
    pub sticker_count: u32,
}

/// Answer [`Control::MomentAction`]: a contact's like, comment or comment
/// deletion, stored and added to the stream as an action group.
pub(super) fn act(
    db: &mut Connection,
    account: &str,
    action: Action<'_>,
    notify: bool,
) -> Result<Value> {
    let Action {
        post,
        from,
        kind,
        text,
        comment,
        reply_to,
        image_count,
        sticker_count,
    } = action;
    validate_account(account)?;
    validate_peer(from)?;
    let id: u64 = post.parse().context("unknown_synthetic_moment")?;
    let tx = db.transaction()?;
    let author = post_author(&tx, account, id)?;
    let created = clock(&tx)?;
    let sequence = head(&tx, account)? + 1;
    let client_id = format!("sim_moment:{id}:{sequence}");
    let reply_user: String = match reply_to {
        Some(target_comment) => tx
            .query_row(
                "SELECT username FROM moment_reactions WHERE account=?1 AND post=?2 AND kind=?3 AND comment=?4",
                params![account, id as i64, COMMENT, target_comment],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default(),
        None => String::new(),
    };
    let (action, comment_id, text) = match kind {
        MomentActionKind::Like => {
            add_reaction(
                &tx,
                account,
                id,
                from,
                None,
                &client_id,
                &ReactionExtra::default(),
            )?;
            (SnsActionKind::Like, 0, "")
        }
        MomentActionKind::Comment => {
            let text = text.filter(|t| !t.is_empty() && t.len() <= 2000);
            let text = text.context("invalid_moment_text")?;
            let extra = ReactionExtra {
                reply_comment: reply_to.unwrap_or(0),
                reply_username: &reply_user,
                image_count,
                sticker_count,
            };
            let comment = add_reaction(&tx, account, id, from, Some(text), &client_id, &extra)?;
            (SnsActionKind::Comment, comment, text)
        }
        MomentActionKind::DeleteComment => {
            let comment = comment.context("unknown_synthetic_comment")?;
            ensure!(
                tx.execute(
                    "DELETE FROM moment_reactions WHERE account=?1 AND post=?2 AND kind=?3 AND comment=?4 \
                     AND username=?5",
                    params![account, id as i64, COMMENT, comment, from],
                )? == 1,
                "unknown_synthetic_comment"
            );
            (SnsActionKind::DeleteComment, comment, "")
        }
    };
    let flag = if author == own(account) { RELATED } else { 0 };
    let mut current_fields = vec![
        p::bytes(1, from.as_bytes()),
        p::bytes(2, author.as_bytes()),
        p::bytes(3, from.as_bytes()),
        p::uint(5, action.wire().into()),
        p::uint(7, created.into()),
        p::bytes(8, text.as_bytes()),
        p::int32(10, comment_id),
        p::uint(15, flag),
    ];
    if let Some(target_comment) = reply_to {
        current_fields.push(p::int32(12, target_comment));
    }
    let current = p::message(&current_fields)?;
    let post_created: u32 = tx.query_row(
        "SELECT created FROM moment_posts WHERE account=?1 AND id=?2",
        params![account, id as i64],
        |r| r.get(0),
    )?;
    let group = p::message(&[
        p::uint(1, id),
        p::bytes(3, &current),
        p::bytes(5, client_id.as_bytes()),
        p::uint(6, post_created.into()),
    ])?;
    append(&tx, account, SYNC_CMD_ACTION_GROUP, group, notify)?;
    tx.commit()?;
    Ok(json!({"commentId": (comment_id != 0).then_some(comment_id)}))
}

#[path = "moments_pins.rs"]
mod pins;

#[cfg(test)]
#[path = "moments_engine_tests.rs"]
mod tests;
