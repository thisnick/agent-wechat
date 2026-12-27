//! Fills a stopped hub's own signed-in profile with the people, groups, chats
//! and messages of a very large account.
use anyhow::{ensure, Context, Result};
use md5::{Digest, Md5};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::json;
use std::path::{Path, PathBuf};
use wechat_simulator::large_account::{open_encrypted, Databases, LargeAccount};

/// The database password of every simulator account.
const PASSWORD: [u8; 32] = [42; 32];
/// Saved messages in each chat but the huge one.
const CHAT_MESSAGES: u32 = 3;
/// Server IDs of seeded messages count up from here, below the simulator's.
const SERVER_IDS: i64 = 5_000_000_000_000;

/// How much to add.
pub(crate) struct Size {
    pub(crate) people: u32,
    pub(crate) friends: u32,
    pub(crate) groups: u32,
    /// Friends with a chat, besides the chat of each group.
    pub(crate) friend_chats: u32,
    /// A chat with a saved text message, which gets `messages` older ones.
    pub(crate) peer: String,
    pub(crate) messages: u32,
}

/// Adds the rows and prints what was added as JSON.
pub(crate) fn fill(hub: &Path, account: &str, size: &Size) -> Result<()> {
    let storage = storage_folder(&hub.join("accounts").join(account))?;
    let open = |name: &str| open_encrypted(&storage.join(name), &PASSWORD);
    let people = LargeAccount {
        people: size.people,
        friends: size.friends,
        groups: size.groups,
        friend_chats: size.friend_chats,
        messages: 0,
        name_index: true,
    };
    let mut messages = open("message/message_0.db")?;
    people.fill(Databases {
        contact: &mut open("contact/contact.db")?,
        session: &mut open("session/session.db")?,
        messages: &mut messages,
    })?;
    let tx = messages.transaction()?;
    let template = Template::of(&tx, &size.peer)?;
    let groups = (1..=size.groups).map(LargeAccount::group);
    let friends = (1..=size.friend_chats).map(|number| people.person(number));
    let mut chats = 0;
    for chat in groups.chain(friends) {
        template.add_chat(&tx, &chat, SERVER_IDS + i64::from(chats * CHAT_MESSAGES))?;
        chats += 1;
    }
    let first = SERVER_IDS + i64::from(chats * CHAT_MESSAGES);
    template.add_older(&tx, &size.peer, first, size.messages)?;
    tx.commit()?;
    messages.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    println!(
        "{}",
        json!({
            "people": size.people,
            "friends": size.friends,
            "groups": size.groups,
            "chats": chats,
            "messages": size.messages,
            "firstFriend": people.person(1),
            "lastPerson": people.person(size.people),
            "firstGroup": LargeAccount::group(1),
        })
    );
    Ok(())
}

/// The message table the hub made for one chat, and the text message in it,
/// from which the seeded tables and rows are copied.
struct Template {
    table: String,
    /// `CREATE` statements of the table and its indexes.
    schema: Vec<String>,
    created: i64,
}

impl Template {
    fn of(tx: &Transaction<'_>, peer: &str) -> Result<Self> {
        let table = message_table(peer);
        let schema = tx
            .prepare(
                "SELECT sql FROM sqlite_master WHERE tbl_name=?1 AND sql IS NOT NULL \
                 ORDER BY type DESC",
            )?
            .query_map([&table], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        ensure!(schema.len() == 5, "the hub saved no message from {peer}");
        let created = tx
            .query_row(
                &format!("SELECT min(create_time) FROM {table} WHERE local_type=1"),
                [],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .context("the chat has no text message")?;
        Ok(Self {
            table,
            schema,
            created,
        })
    }

    /// Add a chat's message table with a few messages from the chat itself.
    fn add_chat(&self, tx: &Transaction<'_>, chat: &str, first_server_id: i64) -> Result<()> {
        let table = message_table(chat);
        for sql in &self.schema {
            tx.execute_batch(&sql.replace(&self.table, &table))?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO Name2Id(user_name,is_session) VALUES(?1,1)",
            [chat],
        )?;
        let id = |name: &str| -> Result<i64> {
            tx.query_row(
                "SELECT rowid FROM Name2Id WHERE user_name=?1",
                [name],
                |row| row.get(0),
            )
            .optional()?
            .with_context(|| format!("no ID for {name}"))
        };
        // `packed_info_data` names the sender (1) and the receiver (2) by ID.
        let from = id(chat)?;
        let mut packed = vec![0x08];
        varint(u64::try_from(from)?, &mut packed);
        packed.push(0x10);
        let to: i64 = tx.query_row(
            "SELECT rowid FROM Name2Id WHERE user_name LIKE 'sim_%' AND is_session=0 \
             ORDER BY rowid LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(from);
        varint(u64::try_from(to)?, &mut packed);
        self.copy(tx, &table, first_server_id, CHAT_MESSAGES)?;
        tx.execute(
            &format!("UPDATE {table} SET real_sender_id=?1,packed_info_data=?2"),
            params![from, packed],
        )?;
        Ok(())
    }

    /// Add `count` messages to the template's own chat, one a minute, all older
    /// than its first.
    fn add_older(
        &self,
        tx: &Transaction<'_>,
        peer: &str,
        first_server_id: i64,
        count: u32,
    ) -> Result<()> {
        ensure!(message_table(peer) == self.table, "not the template's chat");
        self.copy(tx, &self.table, first_server_id, count)
    }

    fn copy(&self, tx: &Transaction<'_>, table: &str, first: i64, count: u32) -> Result<()> {
        let source = &self.table;
        tx.execute(
            &format!(
                "WITH RECURSIVE seeded(n) AS \
                 (SELECT 0 UNION ALL SELECT n+1 FROM seeded WHERE n+1<?1) \
                 INSERT INTO {table}(server_id,local_type,sort_seq,real_sender_id,create_time,\
                 status,upload_status,download_status,server_seq,origin_source,source,\
                 message_content,compress_content,packed_info_data,WCDB_CT_message_content,\
                 WCDB_CT_source) \
                 SELECT ?2+n,1,(?3+n*60)*1000,real_sender_id,?3+n*60,status,upload_status,\
                 download_status,server_seq,origin_source,source,\
                 CASE n%1000 WHEN 500 THEN 'Seeded landmark '||n ELSE 'Seeded message '||n END,\
                 compress_content,packed_info_data,0,WCDB_CT_source \
                 FROM seeded,(SELECT * FROM {source} WHERE local_type=1 \
                 ORDER BY create_time,local_id LIMIT 1) ORDER BY n"
            ),
            params![count, first, self.created - i64::from(count) * 60],
        )?;
        Ok(())
    }
}

fn message_table(chat: &str) -> String {
    format!("Msg_{:x}", Md5::digest(chat))
}

fn varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// The database folder of the account's only profile.
fn storage_folder(root: &Path) -> Result<PathBuf> {
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let storage = folder.join("db_storage");
        if storage.join("message/message_0.db").is_file() {
            return Ok(storage);
        }
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    anyhow::bail!("no profile under {}", root.display())
}
