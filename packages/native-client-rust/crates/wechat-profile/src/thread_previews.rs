use super::*;

struct PreviewRoom {
    name: String,
    displays: BTreeMap<String, Option<String>>,
    first: Vec<String>,
    last: Option<String>,
    count: usize,
    valid: bool,
}

impl ProfileReader {
    /// For a chat marked unread by hand, the time of its last activity, or 0
    /// when it has none. `None` without the mark or without a session row.
    pub fn thread_unread_mark(&self, thread: &str) -> Result<Option<i64>> {
        validate_name(thread)?;
        let c = self.snapshot.open(self.role("session.db", "threads")?)?;
        let session: Option<(i64, i64)> = c
            .query_row(
                "SELECT COALESCE(status,0),COALESCE(last_timestamp,0) \
                 FROM SessionTable WHERE username=?1",
                [thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(session
            .filter(|(status, _)| crate::thread_unread_mark::status_marked(*status))
            .map(|(_, last_time)| last_time))
    }
    /// Read the saved pin bit for ordinary contacts and active groups in one
    /// query. Incomplete identities and unsupported built-in peers stay unknown.
    pub fn thread_pinned(&self, threads: &[String]) -> Result<BTreeMap<String, Option<bool>>> {
        if threads.len() > 200 {
            return Err(ProfileError::InvalidQuery);
        }
        if threads.is_empty() {
            return Ok(BTreeMap::new());
        }
        for thread in threads {
            validate_name(thread)?;
        }
        let database = self.role("contact.db", "contacts")?;
        let c = self.snapshot.open(database)?;
        #[cfg(test)]
        super::batch_lookup_tests::record_batch_query();
        let placeholders = vec!["?"; threads.len()].join(",");
        let ContactLookup { from, username } = self.contact_lookup(database, &c);
        let mut statement = c.prepare(&format!(
            "SELECT c.username,c.flag,c.local_type,c.delete_flag,c.is_in_chat_room,c.verify_flag \
             FROM {from} WHERE {username} IN ({placeholders})"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(threads), raw)?;
        let mut pinned = BTreeMap::new();
        for row in rows {
            let fields = row?;
            let name = text(&fields, "username").ok_or(ProfileError::InvalidMetadata)?;
            let flag = num(&fields, "flag").and_then(|flag| u32::try_from(flag).ok());
            let ordinary = if name.ends_with("@chatroom") {
                joined_group(&fields, flag)
            } else if openim_chat(&name, &fields) || clawbot_chat(&name) {
                // A WeCom or ClawBot chat keeps its pin in the same bit,
                // whether or not the contact is a saved friend.
                true
            } else {
                ordinary_direct_chat(&name, &fields, flag)
                    || followed_official_account_chat(&name, &fields, flag)
            };
            let value = (ordinary && contact_not_deleted(&fields))
                .then(|| flag.map(|flag| flag & 0x800 != 0))
                .flatten();
            pinned.insert(name, value);
        }
        Ok(pinned)
    }

    /// Derive notification preferences for a page without refreshing contacts.
    /// Direct contacts and groups use different official fields; incomplete
    /// identities and unexpected values remain unknown.
    pub fn thread_muted(&self, threads: &[String]) -> Result<BTreeMap<String, Option<bool>>> {
        if threads.len() > 200 {
            return Err(ProfileError::InvalidQuery);
        }
        if threads.is_empty() {
            return Ok(BTreeMap::new());
        }
        for thread in threads {
            validate_name(thread)?;
        }
        let database = self.role("contact.db", "contacts")?;
        let c = self.snapshot.open(database)?;
        #[cfg(test)]
        super::batch_lookup_tests::record_batch_query();
        let placeholders = vec!["?"; threads.len()].join(",");
        let ContactLookup { from, username } = self.contact_lookup(database, &c);
        let mut statement = c.prepare(&format!(
            "SELECT c.username,c.flag,c.chat_room_notify,c.local_type,c.delete_flag,c.verify_flag \
             FROM {from} WHERE {username} IN ({placeholders})"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(threads), raw)?;
        let mut muted = BTreeMap::new();
        for row in rows {
            let fields = row?;
            let name = text(&fields, "username").ok_or(ProfileError::InvalidMetadata)?;
            let flag = num(&fields, "flag").and_then(|flag| u32::try_from(flag).ok());
            let value = if name.ends_with("@chatroom") {
                match num(&fields, "chat_room_notify") {
                    Some(0) => Some(true),
                    Some(1) => Some(false),
                    _ => None,
                }
            } else if openim_chat(&name, &fields)
                || (clawbot_chat(&name) && contact_not_deleted(&fields))
            {
                flag.map(|flag| flag & 0x200 != 0)
            } else if (num(&fields, "local_type") == Some(1)
                || followed_official_account_chat(&name, &fields, flag))
                && contact_not_deleted(&fields)
            {
                flag.filter(|flag| flag & 1 != 0)
                    .map(|flag| flag & 0x200 != 0)
            } else {
                None
            };
            muted.insert(name, value);
        }
        Ok(muted)
    }

    /// Read the saved fold ("Minimized Groups") setting for a page of chats in
    /// one query, as the official client tests it: a joined group's
    /// `contact.flag` bit `0x10000000`, an ordinary contact's `extra_buffer`
    /// field 37 bit `0x80`, and a WeCom chat's `extra_buffer` field 7 bit
    /// `0x80`. A direct contact whose row has no field 37 and was never
    /// rebuilt from a whole record, an unreadable `extra_buffer`, an
    /// incomplete identity or an unsupported built-in peer stays unknown.
    pub fn thread_folded(&self, threads: &[String]) -> Result<BTreeMap<String, Option<bool>>> {
        if threads.len() > 200 {
            return Err(ProfileError::InvalidQuery);
        }
        if threads.is_empty() {
            return Ok(BTreeMap::new());
        }
        for thread in threads {
            validate_name(thread)?;
        }
        let database = self.role("contact.db", "contacts")?;
        let c = self.snapshot.open(database)?;
        let placeholders = vec!["?"; threads.len()].join(",");
        let ContactLookup { from, username } = self.contact_lookup(database, &c);
        let mut statement = c.prepare(&format!(
            "SELECT c.username,c.flag,c.local_type,c.delete_flag,c.is_in_chat_room,c.verify_flag,\
             c.extra_buffer FROM {from} WHERE {username} IN ({placeholders})"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(threads), raw)?;
        let mut folded = BTreeMap::new();
        for row in rows {
            let fields = row?;
            let name = text(&fields, "username").ok_or(ProfileError::InvalidMetadata)?;
            let value = row_folded(&name, &fields);
            folded.insert(name, value);
        }
        Ok(folded)
    }

    /// Read avatar members for a page of groups with three batched queries.
    /// Validate membership against the same official room metadata used by
    /// group_members; an inconsistent room does not hide other valid rooms.
    pub fn group_avatar_members(
        &self,
        rooms: &[String],
    ) -> Result<BTreeMap<String, Vec<GroupMember>>> {
        if rooms.len() > 200 {
            return Err(ProfileError::InvalidQuery);
        }
        if rooms.is_empty() {
            return Ok(BTreeMap::new());
        }
        for room in rooms {
            validate_name(room)?;
        }
        let database = self.role("contact.db", "groups")?;
        let c = self.snapshot.open(database)?;
        let placeholders = vec!["?"; rooms.len()].join(",");
        let mut statement = c.prepare(&format!(
            "SELECT id,username,ext_buffer FROM chat_room WHERE username IN ({placeholders})"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(rooms), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
            ))
        })?;
        let mut selected = BTreeMap::new();
        for row in rows {
            let (id, name, bytes) = row?;
            let Ok(displays) = room_displays(bytes.as_deref().unwrap_or_default()) else {
                continue;
            };
            selected.insert(
                id,
                PreviewRoom {
                    name,
                    displays,
                    first: Vec::new(),
                    last: None,
                    count: 0,
                    valid: true,
                },
            );
        }
        if selected.is_empty() {
            return Ok(BTreeMap::new());
        }
        let placeholders = vec!["?"; selected.len()].join(",");
        let ids: Vec<_> = selected.keys().copied().collect();
        let mut statement = c.prepare(&format!("SELECT m.room_id,c.username FROM chatroom_member m JOIN contact c ON c.id=m.member_id WHERE m.room_id IN ({placeholders}) ORDER BY m.room_id,c.username"))?;
        let rows = statement.query_map(rusqlite::params_from_iter(ids), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, username) = row?;
            let room = selected.get_mut(&id).ok_or(ProfileError::InvalidMetadata)?;
            if room.last.as_ref() == Some(&username) {
                continue;
            }
            room.last = Some(username.clone());
            room.count += 1;
            if room.count > 100_000 {
                return Err(ProfileError::ResourceLimit);
            }
            if !room.displays.is_empty() && !room.displays.contains_key(&username) {
                room.valid = false
            }
            if room.first.len() < 4 {
                room.first.push(username)
            }
        }
        selected.retain(|_, room| {
            room.valid && (room.displays.is_empty() || room.displays.len() == room.count)
        });
        let names: BTreeSet<_> = selected
            .values()
            .flat_map(|room| room.first.iter())
            .collect();
        let mut contacts = BTreeMap::new();
        if !names.is_empty() {
            let placeholders = vec!["?"; names.len()].join(",");
            let ContactLookup { from, username } = self.contact_lookup(database, &c);
            let mut statement = c.prepare(&format!(
                "SELECT c.* FROM {from} WHERE {username} IN ({placeholders})"
            ))?;
            let rows = statement.query_map(rusqlite::params_from_iter(names), raw)?;
            for row in rows {
                let value = contact(row?)?;
                contacts.insert(value.username.clone(), value);
            }
        }
        Ok(selected
            .into_values()
            .map(|room| {
                let members = room
                    .first
                    .into_iter()
                    .filter_map(|name| {
                        contacts.get(&name).cloned().map(|contact| {
                            group_member(contact, room.displays.get(&name).cloned().flatten())
                        })
                    })
                    .collect();
                (room.name, members)
            })
            .collect())
    }
}

/// A group row this account has joined. `local_type` is 2 for a joined group,
/// 1 once it is saved to Contacts (WeChat checks flag bit 0x1 first), and 3
/// after the official client removes it from Contacts. Membership is decided
/// by flag bit 0x2 and `is_in_chat_room`, not by the type.
pub(crate) fn joined_group(fields: &RawFields, flag: Option<u32>) -> bool {
    matches!(crate::reader::num(fields, "local_type"), Some(1..=3))
        && crate::reader::num(fields, "is_in_chat_room") == Some(1)
        && flag.is_some_and(|flag| flag & 2 != 0)
}

/// A WeCom (`@openim`) chat: a saved WeCom contact (local type 5) or someone
/// met in a group (6).
fn openim_chat(name: &str, fields: &RawFields) -> bool {
    name.ends_with("@openim") && matches!(num(fields, "local_type"), Some(5 | 6))
}

/// A WeChat ClawBot chat. Its record keeps the pin and mute in the same bits as
/// a friend's, whether or not it says the chat is a friend.
pub(crate) fn clawbot_chat(name: &str) -> bool {
    name.ends_with("@weclaw")
}

/// `contact.flag` bit of a folded group.
pub(crate) const GROUP_FOLDED: u32 = 0x1000_0000;
/// `ContactExtData` field holding an ordinary contact's secondary flags
/// (ModContact field 83 under its mask); bit `0x80` is the fold.
pub(crate) const DIRECT_EXT_FLAG_FIELD: u64 = 37;
/// `OpenIMContactExtData` field holding a WeCom contact's extension flag;
/// bit `0x80` is the fold.
const OPENIM_EXT_FLAG_FIELD: u64 = 7;
/// `ContactExtData` field Linux writes for every record it rebuilds a row
/// from (the raw flag mask).
const REBUILT_FIELD: u64 = 10;

/// The fold setting of one `contact` row selected with `username`, `flag`,
/// `local_type`, `delete_flag`, `is_in_chat_room` and `extra_buffer`, as
/// [`ProfileReader::thread_folded`] reads it. `None` when unknown.
pub(crate) fn row_folded(name: &str, fields: &RawFields) -> Option<bool> {
    let flag = num(fields, "flag").and_then(|flag| u32::try_from(flag).ok());
    if !contact_not_deleted(fields) {
        None
    } else if name.ends_with("@chatroom") {
        joined_group(fields, flag)
            .then(|| flag.map(|flag| flag & GROUP_FOLDED != 0))
            .flatten()
    } else if openim_chat(name, fields) {
        ext_varint(fields, OPENIM_EXT_FLAG_FIELD, false).map(|ext| ext & 0x80 != 0)
    } else if num(fields, "verify_flag")
        .and_then(|v| u32::try_from(v).ok())
        .is_some_and(|v| v & 8 != 0)
    {
        None
    } else if ordinary_direct_chat(name, fields, flag) {
        ext_varint(fields, DIRECT_EXT_FLAG_FIELD, true).map(|ext| ext & 0x80 != 0)
    } else {
        None
    }
}

/// A followed Official Account (`verify_flag & 8 != 0`, `flag & 1 != 0`,
/// no `@` domain suffix). Supports pin (`0x800`), mute (`0x200`) and star
/// (`0x40`), but not folding.
pub(crate) fn followed_official_account_chat(
    name: &str,
    fields: &RawFields,
    flag: Option<u32>,
) -> bool {
    !name.contains('@')
        && matches!(num(fields, "local_type"), None | Some(0..=4))
        && num(fields, "verify_flag")
            .and_then(|v| u32::try_from(v).ok())
            .is_some_and(|v| v & 8 != 0)
        && flag.is_some_and(|flag| flag & 1 != 0)
}

/// An ordinary direct chat: a saved contact (`local_type` 1, flag bit 0x1)
/// that is not a built-in peer, an Official Account or a WeCom person.
pub(crate) fn ordinary_direct_chat(name: &str, fields: &RawFields, flag: Option<u32>) -> bool {
    !name.contains('@')
        && name != "filehelper"
        && !name.starts_with("weixin")
        && !name.starts_with("gh_")
        && ![
            "brandsessionholder",
            "brandservicesessionholder",
            "qmessage",
            "medianote",
            "qqsync",
            "lbsapp",
            "shakeapp",
            "floatbottle",
            "masssendapp",
            "appbrandcustomerservicemsg",
            "service_officialaccounts",
            "notifymessage",
            "notification_messages",
        ]
        .contains(&name)
        && num(fields, "local_type") == Some(1)
        && flag.is_some_and(|flag| flag & 1 != 0)
}

/// The last varint `number` in a row's `extra_buffer`, 0 when absent. `None`
/// when the buffer doesn't parse, the field isn't a 32-bit varint or, with
/// `rebuilt`, the buffer holds neither the field nor the mark of a row
/// rebuilt from a whole record.
fn ext_varint(fields: &RawFields, number: u64, rebuilt: bool) -> Option<u32> {
    let extra = crate::contact_record::raw_extra(fields)
        .ok()?
        .unwrap_or_default();
    let mut value = None;
    let mut seen_rebuilt = false;
    for chunk in crate::projection::proto_chunks(&extra).ok()? {
        if chunk.field == REBUILT_FIELD {
            seen_rebuilt = true;
        } else if chunk.field == number {
            if chunk.wire != 0 {
                return None;
            }
            let raw = crate::projection::proto_var(chunk.value, &mut 0).ok()?;
            value = Some(u32::try_from(raw).ok()?);
        }
    }
    match value {
        Some(value) => Some(value),
        None => (seen_rebuilt || !rebuilt).then_some(0),
    }
}

#[cfg(test)]
mod clawbot_preview_tests {
    use super::*;

    #[test]
    fn clawbot_thread_pinned_and_muted_require_not_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("account/db_storage/contact/contact.db");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(include_str!("layout/contact.db.sql"))
            .unwrap();
        db.execute_batch(
            "INSERT INTO contact(id,username,flag,local_type,delete_flag) VALUES
            (1,'active_bot@weclaw',2560,0,0),
            (2,'plain_bot@weclaw',0,0,NULL),
            (3,'deleted_bot@weclaw',2560,0,1),
            (4,'malformed_bot@weclaw',2560,0,'bad'),
            (5,'type1_muted_bot@weclaw',512,1,0),
            (6,'type1_plain_bot@weclaw',0,1,0);",
        )
        .unwrap();
        let reader = ProfileReader::open(
            ProfileLocation::new(temp.path().join("account")).unwrap(),
            KeyFile::empty("account"),
            ReadOptions {
                allow_plaintext: true,
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let ids = [
            "active_bot@weclaw",
            "plain_bot@weclaw",
            "deleted_bot@weclaw",
            "malformed_bot@weclaw",
            "type1_muted_bot@weclaw",
            "type1_plain_bot@weclaw",
        ]
        .map(str::to_owned);
        let pinned = reader.thread_pinned(&ids).unwrap();
        let muted = reader.thread_muted(&ids).unwrap();
        assert_eq!(pinned["active_bot@weclaw"], Some(true));
        assert_eq!(muted["active_bot@weclaw"], Some(true));
        assert_eq!(pinned["plain_bot@weclaw"], Some(false));
        assert_eq!(muted["plain_bot@weclaw"], Some(false));
        assert_eq!(pinned["deleted_bot@weclaw"], None);
        assert_eq!(muted["deleted_bot@weclaw"], None);
        assert_eq!(pinned["malformed_bot@weclaw"], None);
        assert_eq!(muted["malformed_bot@weclaw"], None);
        assert_eq!(pinned["type1_muted_bot@weclaw"], Some(false));
        assert_eq!(muted["type1_muted_bot@weclaw"], Some(true));
        assert_eq!(pinned["type1_plain_bot@weclaw"], Some(false));
        assert_eq!(muted["type1_plain_bot@weclaw"], Some(false));
    }
}
