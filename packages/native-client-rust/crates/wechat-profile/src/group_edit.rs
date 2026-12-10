//! Private implementation of [`super::apply_native_group_edit`].
use super::*;

pub(super) fn apply(
    location: &ProfileLocation,
    keys: &KeyFile,
    room: &str,
    edit: NativeGroupEdit<'_>,
    options: &WriteOptions,
) -> Result<()> {
    ownership(location, keys, options)?;
    identity(room)?;
    if !room.ends_with("@chatroom") {
        return Err(ProfileError::InvalidMetadata);
    }
    let (remove, unfold_own) = collect_member_targets(&edit)?;
    let db = find_database(location, "contact.db")?;
    let mut c = open_write(location, &db, keys, options.allow_plaintext)?;
    for table in [
        "contact",
        "chat_room",
        "chatroom_member",
        "chat_room_info_detail",
    ] {
        check_known_table(&c, table)?;
    }
    let tx = c.transaction()?;
    let room_row = load_chat_room(&tx, room, &edit)?;
    if let Some((id, old)) = room_row.as_ref() {
        rewrite_roster(&tx, *id, old.as_deref(), &edit, &remove, unfold_own)?;
    }
    apply_contact_and_detail(&tx, room, room_row.map(|(id, _)| id), &edit)?;
    tx.commit()?;
    Ok(())
}

fn collect_member_targets<'a>(
    edit: &'a NativeGroupEdit<'a>,
) -> Result<(Vec<String>, Option<&'a str>)> {
    let unfold_own = match edit {
        NativeGroupEdit::Notifications {
            own,
            clear_minimized: true,
            ..
        } => Some(*own),
        NativeGroupEdit::Unfold { own } => {
            identity(own)?;
            Some(own.as_str())
        }
        _ => None,
    };
    let mut remove = Vec::new();
    match edit {
        NativeGroupEdit::RemoveMembers(names) => remove.extend_from_slice(names),
        NativeGroupEdit::Leave { own } => remove.push((*own).to_owned()),
        _ => {}
    }
    for name in &remove {
        identity(name)?;
    }
    Ok((remove, unfold_own))
}

fn load_chat_room(
    tx: &rusqlite::Transaction<'_>,
    room: &str,
    edit: &NativeGroupEdit<'_>,
) -> Result<Option<(i64, Option<Vec<u8>>)>> {
    let query = "SELECT id,ext_buffer FROM chat_room WHERE username=?1";
    let row = tx
        .query_row(query, [room], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if row.is_none() && !matches!(edit, NativeGroupEdit::Leave { .. }) {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(row)
}

fn rewrite_roster(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    old: Option<&[u8]>,
    edit: &NativeGroupEdit<'_>,
    remove: &[String],
    unfold_own: Option<&str>,
) -> Result<()> {
    let mut packed = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let mut matched_name = false;
    for chunk in proto_chunks(old.unwrap_or_default())? {
        if chunk.field != 1 {
            packed.extend_from_slice(chunk.raw);
            continue;
        }
        if chunk.wire != 2 {
            return Err(ProfileError::InvalidMetadata);
        }
        let name = member_name(chunk.value)?;
        if !seen.insert(name.clone()) {
            return Err(ProfileError::InvalidMetadata);
        }
        if remove.contains(&name) {
            continue;
        }
        let updated = match edit {
            NativeGroupEdit::MyName { own, display } if name == *own => {
                matched_name = true;
                Some(patch_member(
                    Some(chunk.value),
                    &MemberWrite {
                        username: &name,
                        display: if display.is_empty() {
                            NativeFieldPatch::Clear
                        } else {
                            NativeFieldPatch::Set(display)
                        },
                        flags: NativeFieldPatch::Keep,
                        opaque: NativeFieldPatch::Keep,
                    },
                )?)
            }
            _ if unfold_own == Some(name.as_str()) => Some(clear_member_minimized(chunk.value)?),
            _ => None,
        };
        if let Some(member) = updated {
            proto_bytes(1, &member, &mut packed);
        } else {
            packed.extend_from_slice(chunk.raw);
        }
    }
    if matches!(edit, NativeGroupEdit::MyName { .. }) && !matched_name {
        return Err(ProfileError::InvalidMetadata);
    }
    if packed != old.unwrap_or_default() {
        tx.execute(
            "UPDATE chat_room SET ext_buffer=?2 WHERE id=?1",
            rusqlite::params![id, packed],
        )?;
    }
    for name in remove {
        tx.execute(
            "DELETE FROM chatroom_member \
             WHERE room_id=?1 AND member_id IN (SELECT id FROM contact WHERE username=?2)",
            rusqlite::params![id, name],
        )?;
    }
    Ok(())
}

fn clear_member_minimized(raw: &[u8]) -> Result<Vec<u8>> {
    let mut member = vec![];
    let mut flag_seen = false;
    for field in proto_chunks(raw)? {
        if field.field == 3 {
            if field.wire != 0 || flag_seen {
                return Err(ProfileError::InvalidMetadata);
            }
            flag_seen = true;
            let mut at = 0;
            let value = proto_var(field.value, &mut at)?;
            var_out(3 << 3, &mut member);
            var_out(value & !0x2000, &mut member);
        } else {
            member.extend_from_slice(field.raw);
        }
    }
    Ok(member)
}

fn apply_contact_and_detail(
    tx: &rusqlite::Transaction<'_>,
    room: &str,
    room_id: Option<i64>,
    edit: &NativeGroupEdit<'_>,
) -> Result<()> {
    match edit {
        NativeGroupEdit::Leave { .. } => {
            // Leaving a group marks it inactive, clears the saved-to-contacts bit
            // (treating SQL NULL as 0), and sets local_type = 2 while preserving
            // delete_flag and all other columns.
            let updated = tx.execute(
                "UPDATE contact \
                 SET is_in_chat_room=2, flag=COALESCE(flag,0) & ~1, local_type=2 \
                 WHERE username=?1",
                [room],
            )?;
            if updated != 1 {
                return Err(ProfileError::InvalidMetadata);
            }
        }
        NativeGroupEdit::Notifications {
            muted,
            clear_minimized,
            ..
        } => {
            let updated = tx.execute(
                "UPDATE contact \
                 SET chat_room_notify=?2, \
                     flag=CASE WHEN ?3 THEN flag & ~268435456 ELSE flag END \
                 WHERE username=?1 AND flag IS NOT NULL",
                rusqlite::params![room, i64::from(!muted), clear_minimized],
            )?;
            if updated != 1 {
                return Err(ProfileError::InvalidMetadata);
            }
        }
        NativeGroupEdit::Unfold { .. } => {
            let flag: Option<i64> = tx
                .query_row(
                    "SELECT flag FROM contact \
                     WHERE username=?1 AND local_type IN (1,2,3) \
                       AND (delete_flag IS NULL OR delete_flag=0) AND is_in_chat_room=1",
                    [room],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            let flag = flag
                .and_then(|flag| u32::try_from(flag).ok())
                .filter(|flag| flag & 2 != 0)
                .ok_or(ProfileError::InvalidMetadata)?;
            let updated = tx.execute(
                "UPDATE contact SET flag=?2 WHERE username=?1",
                rusqlite::params![room, flag & !0x10000000],
            )?;
            if updated != 1 {
                return Err(ProfileError::InvalidMetadata);
            }
        }
        NativeGroupEdit::ClearAnnouncement => {
            let id = room_id.ok_or(ProfileError::InvalidMetadata)?;
            tx.execute(
                "INSERT INTO chat_room_info_detail(room_id_,username_,announcement_,xml_announcement_) \
                 VALUES(?1,?2,'','') \
                 ON CONFLICT(room_id_) DO UPDATE SET announcement_='',xml_announcement_=''",
                rusqlite::params![id, room],
            )?;
        }
        NativeGroupEdit::RemoveMembers(_) | NativeGroupEdit::MyName { .. } => {}
    }
    Ok(())
}
