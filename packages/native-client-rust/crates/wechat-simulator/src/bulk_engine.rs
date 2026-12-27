//! Extremes for the soak test: thousands of messages queued while the hub was
//! away, and a group of hundreds of members whose membership changes.
use super::*;

const DAYS_AWAY_LIMIT: u32 = 20_000;
const MEMBER_LIMIT: u32 = 500;
/// How the names of people who may join a large group start: its own, and those
/// of a large account.
const MEMBER_NAMES: [&str; 2] = ["sim_member_", "wxid_"];
/// Kinds of message a backlog cycles through.
const KINDS: usize = 8;

/// Answers the bulk controls.
pub(super) fn handle(db: &mut Connection, control: Control) -> Result<Value> {
    match control {
        Control::Backlog {
            account,
            rooms,
            messages,
            spacing,
        } => backlog(db, &account, &rooms, messages, spacing),
        Control::LargeGroup { account, members } => large_group(db, &account, members),
        Control::GroupMembers {
            account,
            room,
            add,
            remove,
        } => change_members(db, &account, &room, &add, &remove),
        _ => bail!("invalid_simulator_control"),
    }
}

/// One queued message, before it is encoded.
struct Queued<'a> {
    kind: u32,
    /// The chat it belongs to.
    chat: &'a str,
    self_sent: bool,
    /// Who speaks in a group.
    sender: Option<&'static str>,
    body: String,
}

/// The backlog's message number `index`: text in turn from two contacts, from
/// this account's phone and in a group, then an image, a link, a system notice
/// and a location.
fn queued<'a>(index: usize, rooms: &'a [String]) -> Queued<'a> {
    let text = format!("Backlog message {index}");
    let message = |kind, chat, body| Queued {
        kind,
        chat,
        self_sent: false,
        sender: None,
        body,
    };
    match index % KINDS {
        1 => message(1, "sim_daniel", text),
        2 => Queued {
            self_sent: true,
            ..message(1, "sim_mei", text)
        },
        3 if !rooms.is_empty() => Queued {
            sender: Some("sim_mei"),
            ..message(1, &rooms[index / KINDS % rooms.len()], text)
        },
        4 => message(
            3,
            "sim_mei",
            format!(
                "<msg><img aeskey=\"00112233445566778899aabbccddeeff\" cdnmidimgurl=\"synthetic-{index}\" \
                 length=\"100\" md5=\"{index:032x}\"/></msg>"
            ),
        ),
        5 => message(
            49,
            "sim_daniel",
            format!(
                "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Backlog link {index}</title><des></des>\
                 <type>5</type><url>https://example.invalid/{index}</url></appmsg>\
                 <fromusername>sim_daniel</fromusername></msg>"
            ),
        ),
        6 => message(10000, "sim_mei", format!("Backlog notice {index}")),
        7 => message(
            48,
            "sim_daniel",
            format!(
                "<msg><location x=\"31.23\" y=\"121.47\" scale=\"16\" label=\"Backlog place {index}\" \
                 maptype=\"0\"/></msg>"
            ),
        ),
        _ => message(1, "sim_mei", text),
    }
}

/// Queues `messages` of mixed kinds, `spacing` seconds apart, as they would
/// have arrived while the hub was away, and moves the clock on to the last. One
/// notice announces them all. The reply lists each chat's server IDs in order.
fn backlog(
    db: &mut Connection,
    account: &str,
    rooms: &[String],
    messages: u32,
    spacing: u32,
) -> Result<Value> {
    ensure!(
        (1..=DAYS_AWAY_LIMIT).contains(&messages) && spacing <= 3600,
        "invalid_backlog"
    );
    seed(db, account)?;
    for room in rooms {
        validate_destination(db, account, room)?;
    }
    let tx = db.transaction()?;
    let start = clock(&tx)?;
    let own = own(account);
    let mut chats: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut time = start;
    for index in 0..messages {
        time = (index + 1)
            .checked_mul(spacing)
            .and_then(|elapsed| start.checked_add(elapsed))
            .context("simulator_clock_limit")?;
        let message = queued(index as usize, rooms);
        let (from, to) = if message.self_sent {
            (own.as_str(), message.chat)
        } else {
            (message.chat, own.as_str())
        };
        let body = match message.sender {
            Some(sender) => format!("{sender}:\n{}", message.body),
            None => message.body,
        };
        let (server_id, command) = store_message(
            &tx,
            account,
            message.kind,
            from,
            to,
            (body.as_bytes(), "<msgsource/>"),
            time,
        )?;
        append(&tx, account, &command)?;
        chats
            .entry(message.chat.to_owned())
            .or_default()
            .push(server_id);
    }
    tx.execute("UPDATE meta SET value=?1 WHERE key='clock'", [time])?;
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({"ok":true,"clock":time,"chats":chats}))
}

/// This account is added to a group of `members` other people.
fn large_group(db: &mut Connection, account: &str, members: u32) -> Result<Value> {
    ensure!(
        (1..MEMBER_LIMIT).contains(&members),
        "invalid_group_member_count"
    );
    seed(db, account)?;
    let tx = db.transaction()?;
    let existing: u64 = tx.query_row(
        "SELECT COUNT(*) FROM groups WHERE account=?1",
        [account],
        |r| r.get(0),
    )?;
    let room = format!("simlarge_{:04}@chatroom", existing + 1);
    let names: Vec<String> = (1..=members)
        .map(|number| format!("sim_member_{number:04}"))
        .collect();
    // Version 2 makes the hub fetch the member list, as in `seed_groups`.
    tx.execute(
        "INSERT INTO groups(account,room,name,members,version) VALUES(?1,?2,?3,?4,2)",
        params![
            account,
            room,
            format!("Group of {}", members + 1),
            serde_json::to_string(&names)?
        ],
    )?;
    announce(&tx, account, &room)?;
    tx.commit()?;
    Ok(json!({"ok":true,"room":room,"members":members + 1}))
}

/// Other people join and leave a group.
fn change_members(
    db: &mut Connection,
    account: &str,
    room: &str,
    add: &[String],
    remove: &[String],
) -> Result<Value> {
    ensure!(
        !(add.is_empty() && remove.is_empty())
            && add
                .iter()
                .chain(remove)
                .all(|name| MEMBER_NAMES.iter().any(|start| name.starts_with(start))
                    && name.len() <= 64),
        "invalid_group_change"
    );
    let tx = db.transaction()?;
    let members: String = tx
        .query_row(
            "SELECT members FROM groups WHERE account=?1 AND room=?2 AND joined=1",
            params![account, room],
            |r| r.get(0),
        )
        .optional()?
        .context("unknown_synthetic_peer")?;
    let mut members: Vec<String> = serde_json::from_str(&members)?;
    ensure!(
        remove.iter().all(|name| members.contains(name))
            && !add.iter().any(|name| members.contains(name))
            && members.len() + add.len() < MEMBER_LIMIT as usize + remove.len(),
        "invalid_group_change"
    );
    members.retain(|name| !remove.contains(name));
    members.extend(add.iter().cloned());
    tx.execute(
        "UPDATE groups SET members=?3,version=version+1 WHERE account=?1 AND room=?2",
        params![account, room, serde_json::to_string(&members)?],
    )?;
    announce(&tx, account, room)?;
    tx.commit()?;
    Ok(json!({"ok":true,"members":members.len() + 1}))
}

/// Delivers a group's contact record, which carries its version.
fn announce(tx: &Connection, account: &str, room: &str) -> Result<()> {
    let payload = groups::contact(tx, account, room)?;
    append(tx, account, &SyncCommand { id: 2, payload })?;
    notify(tx, account, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(temp: &wechat_platform::PrivateTempDir) -> Engine {
        Engine::open(&temp.path().join("upstream.sqlite")).unwrap()
    }

    fn control(engine: &Engine, input: Value) -> Result<Value> {
        engine.control(serde_json::from_value(input).unwrap())
    }

    #[test]
    fn a_backlog_queues_every_kind_in_order_behind_one_notice() {
        let temp = wechat_platform::private_tempdir("bulk-engine-").unwrap();
        let engine = engine(&temp);
        let room = control(
            &engine,
            json!({"op":"large_group","account":"one","members":499}),
        )
        .unwrap()["room"]
            .clone();
        let notices = |engine: &Engine| {
            engine.snapshot().unwrap()["accounts"][0]["notifications"]
                .as_u64()
                .unwrap()
        };
        let before = notices(&engine);
        let reply = control(
            &engine,
            json!({"op":"backlog","account":"one","rooms":[room],"messages":80,"spacing":60}),
        )
        .unwrap();
        assert_eq!(notices(&engine), before + 1);
        assert_eq!(reply["clock"], INITIAL_TIME + 80 * 60);
        let ids = |chat: &str| -> Vec<u64> {
            reply["chats"][chat]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap().parse().unwrap())
                .collect()
        };
        let chats = [ids("sim_mei"), ids("sim_daniel"), ids(room.as_str().unwrap())];
        assert_eq!(chats.each_ref().map(Vec::len), [40, 30, 10]);
        assert!(chats.iter().all(|ids| ids.is_sorted_by(|a, b| a < b)));
    }

    #[test]
    fn members_join_and_leave_a_large_group() {
        let temp = wechat_platform::private_tempdir("bulk-engine-").unwrap();
        let engine = engine(&temp);
        let group = json!({"op":"large_group","account":"one","members":499});
        let room = control(&engine, group).unwrap()["room"].clone();
        let change = |add: Value, remove: Value| {
            control(
                &engine,
                json!({"op":"group_members","account":"one","room":room,"add":add,"remove":remove}),
            )
        };
        let reply = change(json!(["sim_member_9999"]), json!(["sim_member_0001"])).unwrap();
        assert_eq!(reply["members"], 500);
        assert!(change(json!([]), json!(["sim_member_0001"])).is_err());
        assert!(change(json!(["sim_member_9998"]), json!([])).is_err());
    }
}
