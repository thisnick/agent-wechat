//! Local replies follow the checked-in Linux group codec fixtures. Core keeps
//! admission, immutable requests, one-attempt steps, receipts and projection.
use super::*;
use pinyin::ToPinyin;
use wechat_protocol::GroupRpc;

#[path = "group_administration_engine.rs"]
mod administration;

/// `contact.flag` bit of a folded group.
const GROUP_FOLDED: u64 = 0x1000_0000;
/// Secondary flag bit (field 83) of a folded direct chat.
const DIRECT_FOLDED: u64 = 0x80;

/// Add the group columns that databases from earlier versions lack.
pub(super) fn upgrade(db: &Connection) -> Result<()> {
    // Member and detail versions advance when another member changes a group.
    let versioned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='version')",
        [],
        |r| r.get(0),
    )?;
    if !versioned {
        db.execute_batch("ALTER TABLE groups ADD COLUMN version INTEGER NOT NULL DEFAULT 1")?;
    }
    // This account's private remark and save-to-contacts setting per group.
    let remarked: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='remark')",
        [],
        |r| r.get(0),
    )?;
    if !remarked {
        db.execute_batch(
            "ALTER TABLE groups ADD COLUMN remark TEXT NOT NULL DEFAULT '';
                ALTER TABLE groups ADD COLUMN saved INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    administration::upgrade(db)
}
fn text(fields: &[p::Field], field: u32) -> Result<String> {
    Ok(std::str::from_utf8(p::data(fields, field)?)?.into())
}
fn sk(fields: &[p::Field], field: u32) -> Result<String> {
    text(&p::decode(p::data(fields, field)?)?, 1)
}
/// Compute `(pin_yin_initial, quan_pin)` matching WeChat's server format:
/// Hanzi map to uppercase initials and lowercase full pinyin; ASCII strips
/// whitespace in `quan_pin` and uppercases alphanumerics in `pin_yin_initial`.
pub(super) fn pinyin_fields(text: &str) -> (String, String) {
    let mut initials = String::new();
    let mut quan_pin = String::new();
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            let plain = py.plain();
            quan_pin.push_str(plain);
            if let Some(first) = plain.chars().next() {
                initials.push(first.to_ascii_uppercase());
            }
        } else if ch.is_whitespace() {
            continue;
        } else {
            quan_pin.push(ch);
            if ch.is_ascii_alphanumeric() {
                initials.push(ch.to_ascii_uppercase());
            }
        }
    }
    (initials, quan_pin)
}
/// The ID of an account's next new group: derived from the account and how many groups
/// it already has, not random, so a run that creates the same groups in the same order
/// gets the same IDs, and the same avatars, which the simulator draws from the ID.
fn new_room_id(db: &Connection, account: &str) -> Result<String> {
    let mut sequence: i64 = db.query_row(
        "SELECT COUNT(*) FROM groups WHERE account=?1",
        [account],
        |row| row.get(0),
    )?;
    loop {
        let digest = Sha256::digest(format!("{account}:{sequence}").as_bytes());
        let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
        let room = format!("simroom_{hex}@chatroom");
        let taken: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM groups WHERE account=?1 AND room=?2)",
            params![account, room],
            |row| row.get(0),
        )?;
        if !taken {
            return Ok(room);
        }
        sequence += 1;
    }
}
pub(super) fn label(username: &str) -> &str {
    match username {
        "sim_mei" => "Mei Chen",
        "sim_daniel" => "Daniel Park",
        "filehelper" => "File Transfer",
        _ => "Alex Morgan",
    }
}
/// Synthetic profile details for the seeded friends: gender (5), "What's Up"
/// (21), country code (38), province (19), city (20), source (27) and added
/// time (87).
pub(super) fn profile_fields(username: &str) -> Vec<Vec<u8>> {
    let (sex, signature, region, source) = match username {
        "sim_mei" => (2, "Coffee first.", ["US", "California", "San Francisco"], 3),
        "sim_daniel" => (1, "", ["CN", "Shanghai", ""], 30),
        _ => return vec![p::uint(5, 0)],
    };
    vec![
        p::uint(5, sex),
        p::bytes(21, signature.as_bytes()),
        p::bytes(38, region[0].as_bytes()),
        p::bytes(19, region[1].as_bytes()),
        p::bytes(20, region[2].as_bytes()),
        p::uint(27, source),
        p::uint(87, 1_700_000_000),
    ]
}
pub(super) fn contact(db: &Connection, account: &str, username: &str) -> Result<Vec<u8>> {
    if super::official_accounts::is_known(username) {
        return super::official_accounts::contact(db, account, username);
    }
    let group = username.ends_with("@chatroom");
    let is_self = username == super::own(account);
    let (remark, privacy) = if group {
        db.query_row(
            "SELECT remark,saved FROM groups WHERE account=?1 AND room=?2",
            params![account, username],
            |r| Ok((r.get(0)?, u64::from(r.get::<_, bool>(1)?))),
        )?
    } else if is_self {
        (String::new(), 0)
    } else {
        super::contacts::settings(db, account, username)?
    };
    let pinned: bool = db
        .query_row(
            "SELECT pinned FROM thread_pins WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let folded: bool = db
        .query_row(
            "SELECT folded FROM thread_folds WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, username.as_bytes())),
        p::uint(7, u32::MAX.into()),
        p::uint(
            8,
            (if group {
                2 | privacy | if folded { GROUP_FOLDED } else { 0 }
            } else if username == "filehelper" || is_self {
                0
            } else {
                let muted: bool = db
                    .query_row(
                        "SELECT muted FROM contact_notifications WHERE account=?1 AND username=?2",
                        params![account, username],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(false);
                1 | if muted { 0x200 } else { 0 } | privacy
            }) | if pinned { 0x800 } else { 0 },
        ),
        p::uint(82, u64::MAX),
        p::uint(83, if !group && folded { DIRECT_FOLDED } else { 0 }),
    ];
    let name = if group {
        let (name, muted, joined, version): (String, bool, bool, u32) = db.query_row(
            "SELECT name,muted,joined,version FROM groups WHERE account=?1 AND room=?2",
            params![account, username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        fields.extend([
            p::uint(17, u64::from(!muted)),
            p::uint(85, if joined { 1 } else { 2 }),
            administration::access_type(db, account, username)?,
        ]);
        // Member (53) and detail (64) versions announce a change that the hub
        // refreshes. A group nobody else has changed carries neither.
        if version > 1 {
            fields.extend([p::uint(53, version.into()), p::uint(64, version.into())]);
        }
        name
    } else {
        label(username).into()
    };
    let (name_initials, name_quan_pin) = pinyin_fields(&name);
    let (remark_initials, remark_quan_pin) = pinyin_fields(&remark);
    fields.push(p::bytes(3, &p::bytes(1, name_initials.as_bytes())));
    fields.push(p::bytes(4, &p::bytes(1, name_quan_pin.as_bytes())));
    fields.push(p::bytes(10, &p::bytes(1, remark.as_bytes())));
    fields.push(p::bytes(11, &p::bytes(1, remark_initials.as_bytes())));
    fields.push(p::bytes(12, &p::bytes(1, remark_quan_pin.as_bytes())));
    for n in [9, 13, 14] {
        fields.push(p::uint(n, 0));
    }
    fields.extend(profile_fields(username));
    fields.push(p::bytes(6, &p::buffer(b"")));
    fields.push(p::bytes(2, &p::bytes(1, name.as_bytes())));
    if !group && !is_self {
        fields.extend(super::contacts::notes::fields(db, account, username)?);
        // Label IDs, once labels have been set for this contact (CGI 638).
        if let Some(ids) = super::contacts::labels::label_set(db, account, username)? {
            fields.push(p::bytes(61, ids.as_bytes()));
        }
    }
    if !is_self {
        fields.push(p::bytes(
            40,
            format!("agentwechat-simulator://avatar/{username}").as_bytes(),
        ));
    }
    p::message(&fields)
}
fn member_reply(username: &str, remove: bool, status: u64) -> Result<Vec<u8>> {
    let mut fields = vec![p::bytes(1, &p::bytes(1, username.as_bytes()))];
    if !remove {
        fields.extend([p::uint(2, status), p::int32(6, 0), p::uint(12, 1)]);
        let nick = label(username);
        let (initials, quan_pin) = pinyin_fields(nick);
        fields.push(p::bytes(3, &p::bytes(1, nick.as_bytes())));
        fields.push(p::bytes(4, &p::bytes(1, initials.as_bytes())));
        fields.push(p::bytes(5, &p::bytes(1, quan_pin.as_bytes())));
        for field in [9, 10, 11] {
            fields.push(p::bytes(field, &p::bytes(1, b"")));
        }
    }
    p::message(&fields)
}
fn apply_oplog_contact(
    tx: &Connection,
    account: &str,
    room: &str,
    payload: &[p::Field],
) -> Result<()> {
    ensure!(
        p::scalar(payload, 7)? == u64::from(u32::MAX),
        "invalid_simulator_contact_flags"
    );
    for n in 1..=14 {
        ensure!(
            p::optional(payload, n)?.is_some(),
            "incomplete_simulator_contact"
        );
    }
    let flag = p::scalar(payload, 8)?;
    let group = room.ends_with("@chatroom");
    let oa = super::official_accounts::is_known(room);
    // A group's bit 0x1 is save-to-contacts and 0x1000_0000 is fold; direct chats carry Star/Block mark bits.
    let allowed = 0x200
        | 0x800
        | super::contacts::PRIVACY_MASKS
        | if group {
            1 | GROUP_FOLDED
        } else if oa {
            2 | super::contacts::MARK_MASKS
        } else {
            super::contacts::MARK_MASKS
        };
    ensure!(
        flag & !allowed == if group { 2 } else { 1 },
        "invalid_simulator_contact_flags"
    );
    let secondary =
        if group || p::optional(payload, 82)?.is_some() || p::optional(payload, 83)?.is_some() {
            let value = p::scalar(payload, 83)?;
            let allowed_secondary = if group { 0 } else { DIRECT_FOLDED };
            ensure!(
                p::scalar(payload, 82)? == u64::MAX && value & !allowed_secondary == 0,
                "invalid_simulator_secondary_flags"
            );
            Some(value)
        } else {
            None
        };
    tx.execute(
        "INSERT INTO thread_pins(account, username, pinned) VALUES(?1,?2,?3) \
         ON CONFLICT(account,username) DO UPDATE SET pinned=excluded.pinned",
        params![account, room, flag & 0x800 != 0],
    )?;
    if group {
        // The full record carries the remark, saved bit and group fold bit.
        tx.execute(
            "UPDATE groups SET remark=?3,saved=?4 WHERE account=?1 AND room=?2",
            params![account, room, sk(payload, 10)?, flag & 1 != 0],
        )?;
        tx.execute(
            "INSERT INTO thread_folds(account, username, folded) VALUES(?1,?2,?3) \
             ON CONFLICT(account,username) DO UPDATE SET folded=excluded.folded",
            params![account, room, flag & GROUP_FOLDED != 0],
        )?;
    } else {
        tx.execute(
            "INSERT INTO contact_notifications(account, username, muted) VALUES(?1,?2,?3) \
             ON CONFLICT(account,username) DO UPDATE SET muted=excluded.muted",
            params![account, room, flag & 0x200 != 0],
        )?;
        if let Some(value) = secondary {
            tx.execute(
                "INSERT INTO thread_folds(account, username, folded) VALUES(?1,?2,?3) \
                 ON CONFLICT(account,username) DO UPDATE SET folded=excluded.folded",
                params![account, room, value & DIRECT_FOLDED != 0],
            )?;
        }
    }
    Ok(())
}

fn apply_oplog_fold(
    tx: &Connection,
    account: &str,
    room: &str,
    payload: &[p::Field],
) -> Result<()> {
    ensure!(
        room.ends_with("@chatroom"),
        "invalid_simulator_group_request"
    );
    let folded = p::scalar(payload, 2)?;
    ensure!(folded <= 1, "invalid_simulator_group_request");
    tx.execute(
        "INSERT INTO thread_folds(account, username, folded) VALUES(?1,?2,?3) \
         ON CONFLICT(account,username) DO UPDATE SET folded=excluded.folded",
        params![account, room, folded == 1],
    )?;
    Ok(())
}

#[expect(clippy::too_many_lines)]
pub(super) fn mutate(db: &mut Connection, session: &Session, rpc: &GroupRpc) -> Result<Vec<u8>> {
    check_session(db, session)?;
    let fields = p::decode(&rpc.body)?;
    let tx = db.transaction()?;
    let fault: GroupFault = tx
        .query_row(
            "SELECT fault FROM group_faults WHERE account=?1",
            [&session.account],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()?
        .unwrap_or(GroupFault::None);
    tx.execute(
        "DELETE FROM group_faults WHERE account=?1",
        [&session.account],
    )?;
    if fault == GroupFault::Reject {
        tx.commit()?;
        return if rpc.cgi == 681 {
            Ok(p::int32(1, -1))
        } else {
            Ok(p::bytes(1, &p::int32(1, -1)))
        };
    }
    let base = p::bytes(1, &p::int32(1, 0));
    let mut response = vec![base];
    match rpc.cgi {
        119 | 120 | 179 => {
            let create = rpc.cgi == 119;
            let remove = rpc.cgi == 179;
            let member_field = if create { 4 } else { 3 };
            let mut requested = vec![];
            for field in fields.iter().filter(|f| f.number == member_field) {
                let p::Value::Bytes(raw) = &field.value else {
                    bail!("invalid_simulator_group_request")
                };
                let username = sk(&p::decode(raw)?, 1)?;
                ensure!(
                    ["sim_mei", "sim_daniel"].contains(&username.as_str()),
                    "unknown_synthetic_peer"
                );
                requested.push(username);
            }
            ensure!(
                !requested.is_empty() && requested.len() <= 40,
                "invalid_simulator_group_request"
            );
            let room = if create {
                new_room_id(&tx, &session.account)?
            } else if remove {
                text(&fields, 4)?
            } else {
                sk(&fields, 4)?
            };
            let name = if create {
                sk(&fields, 2)?
            } else {
                String::new()
            };
            let accepted = if fault == GroupFault::PartialMembers {
                requested[..requested.len() - 1].to_vec()
            } else {
                requested.clone()
            };
            if create {
                ensure!(requested.len() >= 2, "invalid_simulator_group_request");
                tx.execute(
                    "INSERT INTO groups(account,room,name,members) VALUES(?1,?2,?3,?4)",
                    params![
                        session.account,
                        room,
                        name,
                        serde_json::to_string(&accepted)?
                    ],
                )?;
            } else {
                validate_destination(&tx, &session.account, &room)?;
                let raw: String = tx.query_row(
                    "SELECT members FROM groups WHERE account=?1 AND room=?2",
                    params![session.account, room],
                    |r| r.get(0),
                )?;
                let mut members: Vec<String> = serde_json::from_str(&raw)?;
                for username in &accepted {
                    if remove {
                        members.retain(|u| u != username)
                    } else if !members.contains(username) {
                        members.push(username.clone())
                    }
                }
                tx.execute(
                    "UPDATE groups SET members=?3 WHERE account=?1 AND room=?2",
                    params![session.account, room, serde_json::to_string(&members)?],
                )?;
            }
            response.push(p::uint(if create { 5 } else { 2 }, requested.len() as u64));
            for username in &requested {
                if remove && !accepted.contains(username) {
                    continue;
                }
                response.push(p::bytes(
                    if create { 6 } else { 3 },
                    &member_reply(
                        username,
                        remove,
                        if accepted.contains(username) { 0 } else { 4 },
                    )?,
                ));
            }
            if create {
                let (initials, quan_pin) = pinyin_fields(&name);
                response.push(p::bytes(2, &p::bytes(1, name.as_bytes())));
                response.push(p::bytes(3, &p::bytes(1, initials.as_bytes())));
                response.push(p::bytes(4, &p::bytes(1, quan_pin.as_bytes())));
                response.push(p::bytes(7, &p::bytes(1, room.as_bytes())));
                response.push(p::bytes(8, &p::uint(1, 0)));
                // A synthetic notice gives the new group a visible conversation.
                let (_, notice) = store_message(
                    &tx,
                    &session.account,
                    10000,
                    &room,
                    &own(&session.account),
                    (b"Group created in the simulator.", "<msgsource/>"),
                    clock(&tx)?,
                )?;
                append(&tx, &session.account, &notice)?;
                notify(&tx, &session.account, 1)?;
            }
        }
        889 | 259 => {
            let add = rpc.cgi == 889;
            administration::set_administrators(&tx, &session.account, &fields, add)?;
        }
        681 => {
            let list = p::decode(p::data(&fields, 1)?)?;
            ensure!(p::scalar(&list, 1)? == 1, "invalid_simulator_group_request");
            let item = p::decode(p::data(&list, 2)?)?;
            let opcode = p::scalar(&item, 1)?;
            ensure!(
                rpc.opcode == Some(opcode as u32),
                "invalid_simulator_group_request"
            );
            let payload = p::decode(&p::unbuffer(p::data(&item, 2)?)?)?;
            let room = if matches!(opcode, 48 | 66) {
                text(&payload, 1)?
            } else {
                sk(&payload, 1)?
            };
            validate_destination(&tx, &session.account, &room)?;
            match opcode {
                2 => apply_oplog_contact(&tx, &session.account, &room, &payload)?,
                4 | 7 => {} // Leave cleanup is acknowledged; cached history remains.
                16 => {
                    tx.execute(
                        "UPDATE groups SET joined=0 WHERE account=?1 AND room=?2",
                        params![session.account, room],
                    )?;
                }
                27 => {
                    tx.execute(
                        "UPDATE groups SET name=?3 WHERE account=?1 AND room=?2",
                        params![session.account, room, sk(&payload, 2)?],
                    )?;
                }
                48 => {
                    ensure!(
                        text(&payload, 2)? == own(&session.account),
                        "invalid_simulator_group_request"
                    );
                    tx.execute(
                        "UPDATE groups SET my_name=?3 WHERE account=?1 AND room=?2",
                        params![session.account, room, text(&payload, 3)?],
                    )?;
                }
                20 => {
                    tx.execute(
                        "UPDATE groups SET muted=?3 WHERE account=?1 AND room=?2",
                        params![session.account, room, p::scalar(&payload, 2)? == 0],
                    )?;
                }
                66 => administration::set_join_approval(&tx, &session.account, &room, &payload)?,
                74 => apply_oplog_fold(&tx, &session.account, &room, &payload)?,
                _ => bail!("unsupported_simulator_group_operation"),
            }
            response = vec![
                p::int32(1, 0),
                p::bytes(
                    2,
                    &p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(0)), p::bytes(3, b"")])?,
                ),
            ];
        }
        993 => {
            let room = text(&fields, 2)?;
            validate_destination(&tx, &session.account, &room)?;
            // A publish carries text in field 3 and its XML in field 5; a
            // clear sends both empty.
            let announcement = text(&fields, 3)?;
            ensure!(
                announcement.is_empty() == text(&fields, 5)?.is_empty(),
                "unsupported_simulator_group_operation"
            );
            tx.execute(
                "UPDATE groups SET announcement=?3 WHERE account=?1 AND room=?2",
                params![session.account, room, announcement],
            )?;
        }
        _ => bail!("unsupported_simulator_group_operation"),
    }
    tx.commit()?;
    if fault == GroupFault::LostAcknowledgment {
        bail!("simulated_lost_acknowledgment");
    }
    p::message(&response)
}
pub(super) fn roster(db: &Connection, session: &Session, room: &str) -> Result<Vec<u8>> {
    check_session(db, session)?;
    validate_destination(db, &session.account, room)?;
    let (raw, my_name, version): (String, String, u32) = db.query_row(
        "SELECT members,my_name,version FROM groups WHERE account=?1 AND room=?2",
        params![session.account, room],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut members: Vec<String> = serde_json::from_str(&raw)?;
    members.push(own(&session.account));
    let administrators = administration::administrators(db, &session.account, room)?;
    let mut data = vec![p::uint(1, members.len() as u64)];
    let mut fields = vec![
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, room.as_bytes()),
        p::uint(3, version.into()),
        p::bytes(5, own(&session.account).as_bytes()),
        p::uint(6, members.len() as u64),
    ];
    for member in members {
        let mut member_fields = vec![
            p::bytes(1, member.as_bytes()),
            p::bytes(2, label(&member).as_bytes()),
        ];
        if member == own(&session.account) && !my_name.is_empty() {
            member_fields.push(p::bytes(3, my_name.as_bytes()));
        }
        member_fields.push(administration::member_flags(&administrators, &member));
        data.push(p::bytes(2, &p::message(&member_fields)?));
        fields.push(p::bytes(7, &p::bytes(1, member.as_bytes())));
    }
    fields.push(p::bytes(4, &p::message(&data)?));
    fields.extend(administration::administrator_list(&administrators));
    p::message(&fields)
}
/// A CGI 168 reply carrying a synthetic invite code as an image, as WeChat
/// normally answers. The payload is never a WeChat URL.
pub(super) fn qr_code(room: &str) -> Result<Vec<u8>> {
    ensure!(
        room.ends_with("@chatroom"),
        "invalid_simulator_group_request"
    );
    let png = wechat_core::qr_png(&format!("agentwechat-simulator:group:{room}"))?;
    p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(2, &p::buffer(&png))])
}
pub(super) fn detail(db: &Connection, session: &Session, room: &str) -> Result<Vec<u8>> {
    check_session(db, session)?;
    validate_destination(db, &session.account, room)?;
    let (announcement, version): (String, u32) = db.query_row(
        "SELECT announcement,version FROM groups WHERE account=?1 AND room=?2",
        params![session.account, room],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, announcement.as_bytes()),
        p::uint(3, version.into()),
        p::bytes(4, own(&session.account).as_bytes()),
        p::uint(5, clock(db)?.into()),
        p::bytes(
            14,
            &p::buffer(&group_pins::list(db, &session.account, room)?),
        ),
    ])
}

pub(super) fn seed_groups(db: &mut Connection, account: &str, count: u32) -> Result<Value> {
    ensure!((1..=200).contains(&count), "invalid_group_seed_count");
    seed(db, account)?;
    let tx = db.transaction()?;
    let existing: u64 = tx.query_row(
        "SELECT COUNT(*) FROM groups WHERE account=?1",
        [account],
        |r| r.get(0),
    )?;
    let members = serde_json::to_string(&["sim_mei", "sim_daniel"])?;
    let mut rooms = Vec::with_capacity(count as usize);
    for offset in 1..=u64::from(count) {
        let number = existing + offset;
        let room = format!("simseed_{number:04}@chatroom");
        let name = format!("Seeded group {number}");
        // Version 2 emits member (53) and detail (64) version signals so
        // the hub queues a background refresh after projecting the sync record.
        tx.execute(
            "INSERT INTO groups(account,room,name,members,version) VALUES(?1,?2,?3,?4,2)",
            params![account, room, name, members],
        )?;
        append(
            &tx,
            account,
            &SyncCommand {
                id: 2,
                payload: contact(&tx, account, &room)?,
            },
        )?;
        rooms.push(room);
    }
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({"ok":true,"clock":clock(db)?,"groups":rooms}))
}

pub(super) fn deliver_notice(db: &mut Connection, params: &GroupNoticeControl) -> Result<Value> {
    ensure!(
        params.room.ends_with("@chatroom")
            && !params.template_type.is_empty()
            && !params.template_type.contains(['<', '>', '"', '\'', '&'])
            && !params.template.contains("]]>")
            && params
                .pc_plain
                .as_deref()
                .is_none_or(|text| !text.contains("]]>")),
        "invalid_group_notice"
    );
    seed(db, &params.account)?;
    validate_destination(db, &params.account, &params.room)?;
    let pc_plain = params
        .pc_plain
        .as_deref()
        .map(|text| format!("<pc_plain><![CDATA[{text}]]></pc_plain>"))
        .unwrap_or_default();
    let link_list = params
        .links_xml
        .as_deref()
        .map(|links| format!("<link_list>{links}</link_list>"))
        .unwrap_or_default();
    let payload = format!(
        "{}:\n<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
         <content_template type=\"{}\"><plain><![CDATA[]]></plain>\
         <template><![CDATA[{}]]></template>{pc_plain}{link_list}\
         </content_template></sysmsgtemplate></sysmsg>",
        params.room, params.template_type, params.template
    );
    let tx = db.transaction()?;
    let time = clock(&tx)?;
    let (server_id, command) = store_message(
        &tx,
        &params.account,
        10002,
        &params.room,
        &own(&params.account),
        (payload.as_bytes(), "<msgsource/>"),
        time,
    )?;
    append(&tx, &params.account, &command)?;
    if params.notify {
        notify(&tx, &params.account, 1)?;
    }
    tx.commit()?;
    Ok(json!({"ok":true,"clock":clock(db)?,"serverId":server_id}))
}
