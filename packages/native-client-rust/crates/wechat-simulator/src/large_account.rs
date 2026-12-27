//! Fills an official-format profile with the people, groups and chats of a
//! large account, for measuring and soaking the hub at that size.
//!
//! [`LargeAccount::create`] writes a new encrypted profile, and
//! [`LargeAccount::fill`] adds the same rows to databases that are already
//! open, such as a stopped hub's. All names are made up. The rows follow the
//! checked-in official layouts: no index on `contact.username`, and
//! `name2id.rowid = contact.id`. Column values are about as long as real ones,
//! because the time to scan a table depends on its size in bytes. That length
//! is an estimate, so compare timings between builds and not with a real
//! account.
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use std::path::Path;
use wechat_profile::KeyFile;

/// How much a [`LargeAccount`] holds.
#[derive(Clone, Copy, Debug)]
pub struct LargeAccount {
    /// Saved people, friends included.
    pub people: u32,
    /// How many of them are friends.
    pub friends: u32,
    /// Groups, each with [`MEMBERS`](Self::MEMBERS) of the people and a chat.
    pub groups: u32,
    /// Friends with a chat.
    pub friend_chats: u32,
    /// Text messages in the first group, from its members in turn.
    pub messages: u32,
    /// Whether `name2id` covers the contacts, as the official client keeps it.
    /// Without it, every lookup by username scans the contact table.
    pub name_index: bool,
}

impl Default for LargeAccount {
    /// The size reported in #1560.
    fn default() -> Self {
        Self {
            people: 150_000,
            friends: 3_300,
            groups: 180,
            friend_chats: 70,
            messages: 500,
            name_index: true,
        }
    }
}

/// The databases [`LargeAccount::fill`] writes to.
pub struct Databases<'a> {
    pub contact: &'a mut Connection,
    pub session: &'a mut Connection,
    /// The message shard that gets the first group's messages.
    pub messages: &'a mut Connection,
}

impl LargeAccount {
    /// Members of each group.
    pub const MEMBERS: u32 = 200;

    /// The username of a person, counted from 1. Friends come first.
    pub fn person(&self, number: u32) -> String {
        let kind = if number <= self.friends {
            "friend"
        } else {
            "cached"
        };
        format!("wxid_{kind}_{number:06}")
    }

    /// The room ID of a group, counted from 1.
    pub fn group(number: u32) -> String {
        format!("large_{number:04}@chatroom")
    }

    /// Create an encrypted profile at `path` holding this account.
    pub fn create(&self, path: &Path, password: &[u8; 32]) -> Result<KeyFile> {
        let (_, keys, _) = wechat_profile::initialize_profile(path, password)?;
        let open = |name: &str| open_encrypted(&path.join("db_storage").join(name), password);
        self.fill(Databases {
            contact: &mut open("contact/contact.db")?,
            session: &mut open("session/session.db")?,
            messages: &mut open("message/message_0.db")?,
        })?;
        Ok(keys)
    }

    /// Edit one person of a profile made by [`Self::create`], as a contact sync does.
    pub fn edit_person(&self, path: &Path, password: &[u8; 32], number: u32) -> Result<()> {
        let db = open_encrypted(&path.join("db_storage/contact/contact.db"), password)?;
        let edited = db.execute(
            "UPDATE contact SET description=coalesce(description,'')||'.' WHERE id=\
             (SELECT max(id) FROM contact WHERE username=?1)",
            [self.person(number)],
        )?;
        ensure!(edited == 1, "no person {number}");
        Ok(())
    }

    /// Add this account's rows beside the ones already saved.
    pub fn fill(&self, databases: Databases<'_>) -> Result<()> {
        ensure!(
            self.friend_chats <= self.friends
                && self.friends <= self.people
                && self.people >= Self::MEMBERS,
            "a group needs {} people, and friends are some of the people",
            Self::MEMBERS
        );
        self.fill_contacts(databases.contact)?;
        self.fill_sessions(databases.session)?;
        self.fill_messages(databases.messages)
    }

    fn fill_contacts(&self, db: &mut Connection) -> Result<()> {
        let tx = db.transaction()?;
        // `contact.id`, `chat_room.id` and `name2id.rowid` share one numbering.
        let base: i64 = tx.query_row(
            "SELECT max(coalesce((SELECT max(id) FROM contact),0),\
             coalesce((SELECT max(rowid) FROM name2id),0))",
            [],
            |row| row.get(0),
        )?;
        {
            let mut name = tx.prepare("INSERT INTO name2id(rowid,username) VALUES(?1,?2)")?;
            let mut contact = tx.prepare(
                "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
                 verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,quan_pin,\
                 pin_yin_initial,big_head_url,small_head_url,head_img_md5,chat_room_notify,\
                 is_in_chat_room,description,extra_buffer,chat_room_type) \
                 VALUES(?1,?2,?3,?4,?5,?6,0,0,?7,?8,?9,?10,?11,?12,?13,?14,'',0,?15,?16,?17,0)",
            )?;
            for number in 1..=self.people {
                let id = base + i64::from(number);
                let username = self.person(number);
                let friend = number <= self.friends;
                // One person in twenty who isn't a friend has no saved flags.
                let flag = match number % 20 {
                    _ if friend => Some(3),
                    0 => None,
                    _ => Some(0),
                };
                let (nickname, pinyin, initials) = nickname(number);
                let remark = (friend && number % 4 == 0).then(|| format!("Note {number:06}"));
                let avatar =
                    |size| format!("https://avatar.invalid/mmhead/ver_1/{number:0>86}/{size}");
                if self.name_index {
                    name.execute(params![id, username])?;
                }
                contact.execute(params![
                    id,
                    username,
                    i64::from(friend),
                    (friend && number % 3 == 0).then(|| format!("alias_{number:06}")),
                    format!("v3_{number:0>80}@stranger"),
                    flag,
                    remark,
                    remark.as_ref().map(|remark| remark.replace(' ', "")),
                    remark.as_ref().map(|_| format!("N{number:06}")),
                    nickname,
                    pinyin,
                    initials,
                    avatar(0),
                    avatar(132),
                    0,
                    (friend && number % 5 == 0).then(|| format!("Met at event {number}")),
                    extra_buffer(number),
                ])?;
            }
            let mut room = tx.prepare(
                "INSERT INTO chat_room(id,username,owner,ext_buffer) VALUES(?1,?2,?3,x'')",
            )?;
            let mut member =
                tx.prepare("INSERT INTO chatroom_member(room_id,member_id) VALUES(?1,?2)")?;
            for number in 1..=self.groups {
                let id = base + i64::from(self.people + number);
                let username = Self::group(number);
                if self.name_index {
                    name.execute(params![id, username])?;
                }
                contact.execute(params![
                    id,
                    username,
                    2,
                    None::<String>,
                    "",
                    2,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    format!("Group {number:04}"),
                    format!("Group{number:04}"),
                    format!("G{number:04}"),
                    "",
                    "",
                    1,
                    None::<String>,
                    None::<Vec<u8>>,
                ])?;
                room.execute(params![id, username, self.member(number, 0)])?;
                for index in 0..Self::MEMBERS {
                    let person = self.member_number(number, index);
                    member.execute(params![id, base + i64::from(person)])?;
                }
            }
        }
        tx.commit()?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    fn fill_sessions(&self, db: &mut Connection) -> Result<()> {
        let tx = db.transaction()?;
        {
            let mut session = tx.prepare(
                "INSERT INTO SessionTable(username,unread_count,sort_timestamp,last_timestamp,\
                 is_hidden) VALUES(?1,0,?2,?2,0)",
            )?;
            let chats = (1..=self.groups)
                .map(Self::group)
                .chain((1..=self.friend_chats).map(|number| self.person(number)));
            for (index, chat) in chats.enumerate() {
                session.execute(params![chat, 1_700_000_000 + i64::try_from(index)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn fill_messages(&self, db: &mut Connection) -> Result<()> {
        if self.messages == 0 || self.groups == 0 {
            return Ok(());
        }
        let room = Self::group(1);
        let table = format!("Msg_{:x}", <md5::Md5 as md5::Digest>::digest(&room));
        let tx = db.transaction()?;
        tx.execute_batch(&format!(
            "CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,\
             local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,\
             source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER);"
        ))?;
        {
            let mut name =
                tx.prepare("INSERT OR IGNORE INTO Name2Id(user_name,is_session) VALUES(?1,?2)")?;
            let mut insert = tx.prepare(&format!(
                "INSERT INTO {table}(local_id,server_id,local_type,create_time,real_sender_id,\
                 message_content,source,WCDB_CT_message_content,WCDB_CT_source) \
                 VALUES(?1,?2,1,?3,(SELECT rowid FROM Name2Id WHERE user_name=?4),?5,'',0,0)"
            ))?;
            name.execute(params![room, 1])?;
            for number in 1..=self.messages {
                let sender = self.member(1, number % Self::MEMBERS);
                name.execute(params![sender, 0])?;
                insert.execute(params![
                    number,
                    1_000_000 + i64::from(number),
                    1_700_000_000 + i64::from(number),
                    sender,
                    format!("{sender}:\nMessage {number}"),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A member of a group. Groups take consecutive runs of the people from
    /// the last one down, so most members aren't friends.
    fn member_number(&self, group: u32, index: u32) -> u32 {
        self.people - ((group - 1) * Self::MEMBERS + index) % self.people
    }

    fn member(&self, group: u32, index: u32) -> String {
        self.person(self.member_number(group, index))
    }
}

/// A nickname with its stored pinyin and initials, half of them Chinese.
fn nickname(number: u32) -> (String, String, String) {
    const NAMES: [(&str, &str, &str); 8] = [
        ("张伟", "zhangwei", "ZW"),
        ("Alice ", "Alice", "A"),
        ("李娜", "lina", "LN"),
        ("Bob ", "Bob", "B"),
        ("王强", "wangqiang", "WQ"),
        ("Carol ", "Carol", "C"),
        ("陈明", "chenming", "CM"),
        ("Dave ", "Dave", "D"),
    ];
    let (name, pinyin, initials) = NAMES[number as usize % NAMES.len()];
    (
        format!("{name}{number}"),
        format!("{pinyin}{number}"),
        format!("{initials}{number}"),
    )
}

/// Profile details: gender, signature and country.
fn extra_buffer(number: u32) -> Vec<u8> {
    let signature = format!("Signature of person {number:06}");
    let mut out = vec![0x10, 0x01, 0x22, signature.len() as u8];
    out.extend_from_slice(signature.as_bytes());
    out.extend_from_slice(b"\x2a\x02CN\x50\x01");
    out
}

/// Open a database of an encrypted profile for [`LargeAccount::fill`].
pub fn open_encrypted(path: &Path, password: &[u8; 32]) -> Result<Connection> {
    let db = Connection::open(path)?;
    // SAFETY: the connection is open, and the key outlives the call.
    let code = unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) };
    ensure!(code == 0, "the profile key was refused");
    db.execute_batch(
        "PRAGMA cipher_compatibility=4; PRAGMA cipher_page_size=4096; PRAGMA kdf_iter=256000;",
    )?;
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_core::{CatalogQuery, Core};

    /// The hub reads what the generator wrote as an account of that size, with
    /// and without the username index.
    #[test]
    fn a_generated_account_is_readable_at_its_size() {
        for name_index in [true, false] {
            let account = LargeAccount {
                people: 450,
                friends: 30,
                groups: 3,
                friend_chats: 4,
                messages: 5,
                name_index,
            };
            let temp = wechat_platform::private_tempdir("large-account").unwrap();
            let profile = temp.path().join("account");
            let keys = account.create(&profile, &[42; 32]).unwrap();
            let store = wechat_store::Store::open(&temp.path().join("data")).unwrap();
            store.attach("large", &profile, true).unwrap();
            let key_path = temp.path().join("keys.json");
            keys.write_new(&key_path).unwrap();
            store.set_keys_file("large", &key_path).unwrap();
            let core = Core::new(std::sync::Arc::new(store), None).unwrap();
            let count = |kind: &str, subject: Option<&str>, relation: Option<&str>| {
                let mut q = CatalogQuery {
                    limit: Some(200),
                    relation: relation.map(str::to_owned),
                    ..Default::default()
                };
                let mut count = 0;
                loop {
                    let page = core.catalog_page("large", kind, subject, &q).unwrap();
                    count += page["items"].as_array().unwrap().len();
                    match page["nextCursor"].as_str() {
                        Some(cursor) => q.cursor = Some(cursor.into()),
                        None => return count,
                    }
                }
            };
            let group = LargeAccount::group(1);
            assert_eq!(count("contacts", None, Some("all")), 450);
            assert_eq!(count("contacts", None, Some("friend")), 30);
            assert_eq!(count("contacts", None, Some("unknown")), 21);
            assert_eq!(count("groups", None, None), 3);
            assert_eq!(count("members", Some(&group), None), 200);
            assert_eq!(count("threads", None, None), 7);
            assert_eq!(count("messages", Some(&group), None), 5);
        }
    }
}
