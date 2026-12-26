//! Synthetic Official Account fixtures, search, follow, unfollow, and attribute sync
//! for simulator tests, visual scenes and UI journeys.
use super::*;
use wechat_protocol::official_accounts::{BizAttrEntry, BizAttrSyncReply};

const HARBOUR_ID: &str = "gh_sim_harbour";
const TRANSIT_ID: &str = "gh_sim_transit";
const WEATHER_ID: &str = "gh_sim_weather";
const COFFEE_ID: &str = "gh_sim_coffee";

struct SyntheticOa {
    id: &'static str,
    nickname: &'static str,
    alias: &'static str,
    signature: &'static str,
    verify_info: &'static str,
    external_info: &'static str,
    default_followed: bool,
    default_starred: bool,
    welcome_text: &'static str,
}

const HARBOUR_MENU_JSON: &str = concat!(
    r#"{"ServiceType":0,"MMBizMenu":{"button_list":["#,
    r#"{"id":"101","name":"Routes","type":1,"key":"sim_routes"},"#,
    r#"{"id":"102","name":"Guides","type":0,"sub_button_list":["#,
    r#"{"id":"103","name":"Packing list","type":1,"key":"sim_packing"},"#,
    r#"{"id":"104","name":"Trail map","type":2,"value":"https://trails.simulator.invalid/map"}"#,
    r#"]}]}}"#,
);
const TRANSIT_MENU_JSON: &str = concat!(
    r#"{"ServiceType":1,"MMBizMenu":{"button_list":["#,
    r#"{"id":"201","name":"Live Status","type":1,"key":"sim_status"},"#,
    r#"{"id":"202","name":"Timetable","type":2,"value":"https://transit.simulator.invalid/timetable"}"#,
    r#"]}}"#,
);
const WEATHER_MENU_JSON: &str = concat!(
    r#"{"ServiceType":1,"MMBizMenu":{"button_list":["#,
    r#"{"id":"301","name":"Marine Forecast","type":1,"key":"sim_marine"},"#,
    r#"{"id":"302","name":"Radar","type":2,"value":"https://weather.simulator.invalid/radar"}"#,
    r#"]}}"#,
);
const COFFEE_MENU_JSON: &str = concat!(
    r#"{"ServiceType":0,"MMBizMenu":{"button_list":["#,
    r#"{"id":"401","name":"冲煮指南","type":1,"key":"sim_brew"}"#,
    r#"]}}"#,
);

const SYNTHETIC_OAS: &[SyntheticOa] = &[
    SyntheticOa {
        id: HARBOUR_ID,
        nickname: "Harbour Hiking Club",
        alias: "harbourhiking",
        signature: "Weekly trail notes, route maps, and seasonal weather tips.",
        verify_info: "Harbour Trail Conservancy",
        external_info: HARBOUR_MENU_JSON,
        default_followed: true,
        default_starred: true,
        welcome_text: "Welcome to Harbour Hiking Club. Tap Routes for weekend walks.",
    },
    SyntheticOa {
        id: TRANSIT_ID,
        nickname: "Harbour Transit",
        alias: "harbourtransit",
        signature: "Service advisories, timetable updates, and pass alerts.",
        verify_info: "Harbour Ferry & Bus Authority",
        external_info: TRANSIT_MENU_JSON,
        default_followed: true,
        default_starred: false,
        welcome_text: "Welcome to Harbour Transit service updates.",
    },
    SyntheticOa {
        id: WEATHER_ID,
        nickname: "Harbour Weather",
        alias: "harbourweather",
        signature: "Hourly coastal wind, swell, and storm advisories.",
        verify_info: "Harbour Meteorological Office",
        external_info: WEATHER_MENU_JSON,
        default_followed: false,
        default_starred: false,
        welcome_text: "Welcome to Harbour Weather. Coastal breeze 12 kt, clear visibility.",
    },
    SyntheticOa {
        id: COFFEE_ID,
        nickname: "山海咖啡志",
        alias: "shanhaicoffee",
        signature: "手冲咖啡器具、烘焙笔记与产区风味。",
        verify_info: "山海咖啡实验室",
        external_info: COFFEE_MENU_JSON,
        default_followed: false,
        default_starred: false,
        welcome_text: "欢迎关注山海咖啡志。",
    },
];

fn lookup_oa(username: &str) -> Option<&'static SyntheticOa> {
    SYNTHETIC_OAS.iter().find(|oa| oa.id == username)
}

fn lookup_by_query(query: &str) -> Option<&'static SyntheticOa> {
    let q = query.trim();
    SYNTHETIC_OAS
        .iter()
        .find(|oa| oa.id.eq_ignore_ascii_case(q) || oa.alias.eq_ignore_ascii_case(q))
}

fn lookup_by_stranger(username: &str) -> Option<&'static SyntheticOa> {
    let inner = username
        .strip_prefix("v3_sim_")?
        .strip_suffix("@stranger")?;
    lookup_oa(inner)
}

pub(super) fn is_known(username: &str) -> bool {
    lookup_oa(username).is_some()
}

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS official_account_state(
            account TEXT NOT NULL, username TEXT NOT NULL,
            followed INTEGER NOT NULL, starred INTEGER NOT NULL,
            PRIMARY KEY(account,username));",
    )?;
    Ok(())
}

fn oa_state(db: &Connection, account: &str, oa: &SyntheticOa) -> Result<(bool, bool)> {
    Ok(db
        .query_row(
            "SELECT followed,starred FROM official_account_state WHERE account=?1 AND username=?2",
            params![account, oa.id],
            |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?
        .unwrap_or((oa.default_followed, oa.default_starred)))
}

fn save_oa_state(
    db: &Connection,
    account: &str,
    username: &str,
    followed: bool,
    starred: bool,
) -> Result<()> {
    db.execute(
        "INSERT INTO official_account_state(account, username, followed, starred) VALUES(?1,?2,?3,?4)
         ON CONFLICT(account,username) DO UPDATE SET followed=excluded.followed,starred=excluded.starred",
        params![account, username, i64::from(followed), i64::from(starred)],
    )?;
    Ok(())
}

/// Update only the star bit for a synthetic Official Account after CGI 681 op 2.
pub(super) fn set_starred(
    db: &Connection,
    account: &str,
    username: &str,
    starred: bool,
) -> Result<()> {
    let oa = lookup_oa(username).context("unknown_synthetic_official_account")?;
    let (followed, _) = oa_state(db, account, oa)?;
    save_oa_state(db, account, username, followed, starred)
}

/// Build the simulator's `ModContact` for a known synthetic Official Account,
/// preserving its `verify_flag`, `CustomizedInfo` (`biz_info`), and flag bits
/// across `GetContact`, star, pin, mute, follow, and unfollow operations.
pub(super) fn contact(db: &Connection, account: &str, username: &str) -> Result<Vec<u8>> {
    let oa = lookup_oa(username).context("unknown_synthetic_official_account")?;
    let (followed, starred) = oa_state(db, account, oa)?;
    let pinned: bool = db
        .query_row(
            "SELECT pinned FROM thread_pins WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let muted: bool = db
        .query_row(
            "SELECT muted FROM contact_notifications WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let flag: u64 = if followed { 3 } else { 2 }
        | if starred { 0x40 } else { 0 }
        | if muted { 0x200 } else { 0 }
        | if pinned { 0x800 } else { 0 };
    build_oa_mod_contact(oa, flag)
}

fn build_oa_mod_contact(oa: &SyntheticOa, flag: u64) -> Result<Vec<u8>> {
    let (initials, quan_pin) = groups::pinyin_fields(oa.nickname);
    let customized = p::message(&[
        p::uint(1, 0),
        p::bytes(2, oa.external_info.as_bytes()),
        p::bytes(3, b""),
        p::bytes(
            4,
            format!("agentwechat-simulator://avatar/{}", oa.id).as_bytes(),
        ),
    ])?;
    p::message(&[
        p::bytes(1, &p::bytes(1, oa.id.as_bytes())),
        p::bytes(2, &p::bytes(1, oa.nickname.as_bytes())),
        p::bytes(3, &p::bytes(1, initials.as_bytes())),
        p::bytes(4, &p::bytes(1, quan_pin.as_bytes())),
        p::uint(5, 0),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u32::MAX.into()),
        p::uint(8, flag),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
        p::bytes(21, oa.signature.as_bytes()),
        p::uint(24, 24),
        p::bytes(25, oa.verify_info.as_bytes()),
        p::bytes(30, oa.alias.as_bytes()),
        p::bytes(
            40,
            format!("agentwechat-simulator://avatar/{}", oa.id).as_bytes(),
        ),
        p::bytes(42, &customized),
        p::uint(82, u64::MAX),
        p::uint(83, 0),
    ])
}

/// Handle CGI 106 (`searchcontact` without `f6`) for synthetic Official Accounts.
pub(super) fn search(fields: &[p::Field]) -> Result<Vec<u8>> {
    ensure!(
        p::optional(fields, 6)?.is_none(),
        "official_account_search_must_omit_scene"
    );
    let decoded_query = p::decode(p::data(fields, 2)?)?;
    let query_bytes = p::data(&decoded_query, 1)?;
    let query = std::str::from_utf8(query_bytes)?;
    let Some(oa) = lookup_by_query(query) else {
        return p::message(&[p::bytes(1, &p::int32(1, -4))]);
    };
    let stranger = format!("v3_sim_{}@stranger", oa.id);
    let ticket = format!("v4_ticket_{}@stranger", oa.id);
    let customized = p::message(&[
        p::uint(1, 0),
        p::bytes(2, oa.external_info.as_bytes()),
        p::bytes(3, b""),
        p::bytes(
            4,
            format!("agentwechat-simulator://avatar/{}", oa.id).as_bytes(),
        ),
    ])?;
    p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, stranger.as_bytes())),
        p::bytes(3, &p::bytes(1, oa.nickname.as_bytes())),
        p::bytes(10, oa.signature.as_bytes()),
        p::uint(12, 24),
        p::bytes(13, oa.verify_info.as_bytes()),
        p::bytes(24, &customized),
        p::bytes(26, oa.alias.as_bytes()),
        p::bytes(
            27,
            format!("agentwechat-simulator://avatar/{}", oa.id).as_bytes(),
        ),
        p::bytes(
            28,
            format!("agentwechat-simulator://avatar/{}", oa.id).as_bytes(),
        ),
        p::bytes(30, ticket.as_bytes()),
    ])
}

/// Handle CGI 137 (`verifyuser`, `OpCode = 1`) for following a synthetic Official Account.
pub(super) fn follow(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    ensure!(p::scalar(fields, 2)? == 1, "unsupported_verifyuser_opcode");
    let user = p::decode(p::data(fields, 4)?)?;
    let raw_target = std::str::from_utf8(p::data(&user, 1)?)?;
    let scene_bytes = p::data(fields, 7)?;
    let scene = scene_bytes.first().copied().unwrap_or(0);
    let oa = match scene {
        3 => {
            let ticket = std::str::from_utf8(p::data(&user, 3)?)?;
            let found = lookup_by_stranger(raw_target).context("unknown_synthetic_oa_stranger")?;
            ensure!(
                ticket == format!("v4_ticket_{}@stranger", found.id),
                "invalid_synthetic_oa_ticket"
            );
            found
        }
        33 => lookup_oa(raw_target).context("unknown_synthetic_official_account")?,
        _ => bail!("unsupported_verifyuser_scene"),
    };
    let (_, starred) = oa_state(db, account, oa)?;
    save_oa_state(db, account, oa.id, true, starred)?;
    let payload = contact(db, account, oa.id)?;
    super::append(db, account, &SyncCommand { id: 2, payload })?;
    let now = super::clock(db)?;
    let self_user = super::own(account);
    let (_, welcome) = super::store_message(
        db,
        account,
        1,
        oa.id,
        &self_user,
        (oa.welcome_text.as_bytes(), ""),
        now.saturating_add(1),
    )?;
    super::append(db, account, &welcome)?;
    if oa.id == COFFEE_ID {
        let push_xml = coffee_multi_article_push_xml();
        let (_, push_cmd) = super::store_message(
            db,
            account,
            49,
            COFFEE_ID,
            &self_user,
            (push_xml.as_bytes(), ""),
            now.saturating_add(2),
        )?;
        super::append(db, account, &push_cmd)?;
    }
    super::notify(db, account, 1)?;
    p::message(&[p::bytes(1, &p::int32(1, 0)), p::bytes(2, oa.id.as_bytes())])
}

/// Handle CGI 681 opcode 4 (`remove_contact_request`) for unfollowing a synthetic Official Account.
pub(super) fn unfollow(db: &Connection, account: &str, username: &str) -> Result<()> {
    let oa = lookup_oa(username).context("unknown_synthetic_official_account")?;
    let (_, starred) = oa_state(db, account, oa)?;
    save_oa_state(db, account, oa.id, false, starred)?;
    let payload = contact(db, account, oa.id)?;
    super::append(db, account, &SyncCommand { id: 2, payload })?;
    super::notify(db, account, 1)?;
    Ok(())
}

fn coffee_multi_article_push_xml() -> String {
    let cover_url = "http://mp.weixin.qq.com/s/simulator-article";
    let second_url = "http://mp.weixin.qq.com/s/simulator-article-2";
    format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>浅烘咖啡豆入门</title>\
         <des>埃塞俄比亚产区风味速览</des><type>5</type><url>{cover_url}</url>\
         <mmreader><publisher><username>{COFFEE_ID}</username><nickname>山海咖啡志</nickname></publisher>\
         <category count=\"2\">\
         <item><title><![CDATA[浅烘咖啡豆入门]]></title>\
         <url><![CDATA[{cover_url}]]></url>\
         <digest><![CDATA[埃塞俄比亚产区风味速览]]></digest>\
         <pub_time>1700001800</pub_time></item>\
         <item><title><![CDATA[手冲滤杯与水温指南]]></title>\
         <url><![CDATA[{second_url}]]></url>\
         <digest><![CDATA[从研磨度到 pour-over 萃取时间]]></digest>\
         <pub_time>1700001800</pub_time></item>\
         </category></mmreader></appmsg><fromusername>{COFFEE_ID}</fromusername></msg>"
    )
}

fn multi_article_push_xml() -> String {
    let cover_url = "http://mp.weixin.qq.com/s/simulator-article";
    let second_url = "http://mp.weixin.qq.com/s/simulator-article-2";
    format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Five quiet trails for an autumn weekend</title>\
         <des>Routes, travel times and what to pack.</des><type>5</type><url>{cover_url}</url>\
         <mmreader><category count=\"2\">\
         <item><title><![CDATA[Five quiet trails for an autumn weekend]]></title>\
         <url><![CDATA[{cover_url}]]></url>\
         <digest><![CDATA[Routes, travel times and what to pack.]]></digest>\
         <cover><![CDATA[https://pictures.simulator.invalid/article/ridge.png]]></cover>\
         <pub_time>1700001200</pub_time></item>\
         <item><title><![CDATA[Packing for ridge fog]]></title>\
         <url><![CDATA[{second_url}]]></url>\
         <digest><![CDATA[Layers, headlamp batteries and turnaround times.]]></digest>\
         <pub_time>1700001200</pub_time></item>\
         </category></mmreader></appmsg><fromusername>{HARBOUR_ID}</fromusername></msg>"
    )
}

fn template_notification_xml() -> String {
    format!(
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Ferry timetable update</title>\
         <des>Evening departures adjusted for harbour maintenance</des><type>5</type>\
         <url>https://transit.simulator.invalid/notices/42</url>\
         <mmreader><template_header><title><![CDATA[Ferry timetable update]]></title>\
         <pub_time>1700001500</pub_time></template_header>\
         <template_detail><line_content><lines>\
         <line><key><word><![CDATA[Route]]></word></key><value><word><![CDATA[Central to North Pier]]></word></value></line>\
         <line><key><word><![CDATA[Status]]></word></key><value><word><![CDATA[On schedule]]></word></value></line>\
         <line><key><word><![CDATA[Service window]]></word></key><value><word><![CDATA[07:00 - 22:30]]></word></value></line>\
         </lines></line_content></template_detail></mmreader></appmsg>\
         <fromusername>{TRANSIT_ID}</fromusername></msg>"
    )
}

/// Seed two synthetic followed Official Accounts, a 2-article push, and a template notification card.
pub(super) fn seed_official_accounts(db: &mut Connection, account: &str) -> Result<Value> {
    super::seed(db, account)?;
    let tx = db.transaction()?;
    let now = super::clock(&tx)?;
    save_oa_state(&tx, account, HARBOUR_ID, true, true)?;
    save_oa_state(&tx, account, TRANSIT_ID, true, false)?;
    let harbour = contact(&tx, account, HARBOUR_ID)?;
    let transit = contact(&tx, account, TRANSIT_ID)?;
    for payload in [harbour, transit] {
        super::append(&tx, account, &SyncCommand { id: 2, payload })?;
    }
    let self_user = super::own(account);
    let push_xml = multi_article_push_xml();
    let (push_sid, push_cmd) = super::store_message(
        &tx,
        account,
        49,
        HARBOUR_ID,
        &self_user,
        (push_xml.as_bytes(), ""),
        now.saturating_add(10),
    )?;
    super::append(&tx, account, &push_cmd)?;

    let card_xml = template_notification_xml();
    let (card_sid, card_cmd) = super::store_message(
        &tx,
        account,
        49,
        TRANSIT_ID,
        &self_user,
        (card_xml.as_bytes(), ""),
        now.saturating_add(20),
    )?;
    super::append(&tx, account, &card_cmd)?;

    super::notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({
        "ok": true,
        "officialAccounts": [HARBOUR_ID, TRANSIT_ID],
        "messages": [push_sid, card_sid],
    }))
}

/// Synthetic `bizattrsync` reply for simulator Refresh checks.
pub(super) fn sync_attributes(
    username: &str,
    _last_attr_version: &[u8],
) -> Result<BizAttrSyncReply> {
    match username {
        HARBOUR_ID => Ok(BizAttrSyncReply {
            last_attr_version: b"sim-harbour-v2".to_vec(),
            attributes: vec![
                BizAttrEntry {
                    key: "NickName".into(),
                    value: "Harbour Hiking Club".into(),
                },
                BizAttrEntry {
                    key: "Signature".into(),
                    value: "Weekly trail notes, route maps, and fresh autumn advisories.".into(),
                },
                BizAttrEntry {
                    key: "ExternalInfo".into(),
                    value: HARBOUR_MENU_JSON.into(),
                },
            ],
        }),
        TRANSIT_ID => Ok(BizAttrSyncReply {
            last_attr_version: b"sim-transit-v2".to_vec(),
            attributes: vec![
                BizAttrEntry {
                    key: "NickName".into(),
                    value: "Harbour Transit".into(),
                },
                BizAttrEntry {
                    key: "Signature".into(),
                    value: "Service advisories, timetable updates, and live pier alerts.".into(),
                },
                BizAttrEntry {
                    key: "ExternalInfo".into(),
                    value: TRANSIT_MENU_JSON.into(),
                },
            ],
        }),
        WEATHER_ID => Ok(BizAttrSyncReply {
            last_attr_version: b"sim-weather-v2".to_vec(),
            attributes: vec![
                BizAttrEntry {
                    key: "NickName".into(),
                    value: "Harbour Weather".into(),
                },
                BizAttrEntry {
                    key: "Signature".into(),
                    value: "Hourly coastal wind, swell, and updated storm advisories.".into(),
                },
                BizAttrEntry {
                    key: "ExternalInfo".into(),
                    value: WEATHER_MENU_JSON.into(),
                },
            ],
        }),
        COFFEE_ID => Ok(BizAttrSyncReply {
            last_attr_version: b"sim-coffee-v2".to_vec(),
            attributes: vec![
                BizAttrEntry {
                    key: "NickName".into(),
                    value: "山海咖啡志".into(),
                },
                BizAttrEntry {
                    key: "Signature".into(),
                    value: "手冲咖啡器具、烘焙笔记与产区风味。".into(),
                },
                BizAttrEntry {
                    key: "ExternalInfo".into(),
                    value: COFFEE_MENU_JSON.into(),
                },
            ],
        }),
        _ => Err(anyhow::Error::new(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::Biz,
            -1,
        ))),
    }
}

/// Handle CGI 359 (`clickcommand`): verify a followed synthetic OA and `#bizmenu#`
/// click payload, return `BaseResponse.Ret = 0`, and queue a synthetic auto-reply text.
pub(super) fn click_menu(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    ensure!(p::scalar(fields, 2)? == 1, "invalid_menu_click_type");
    let info = std::str::from_utf8(p::data(fields, 3)?)?;
    ensure!(
        info.starts_with("#bizmenu#<info>") && info.ends_with("</info>"),
        "invalid_menu_click_info"
    );
    let username = std::str::from_utf8(p::data(fields, 4)?)?;
    let Some(oa) = lookup_oa(username) else {
        return p::message(&[p::bytes(1, &p::int32(1, -1))]);
    };
    let (followed, _) = oa_state(db, account, oa)?;
    if !followed {
        return p::message(&[p::bytes(1, &p::int32(1, -1))]);
    }
    let self_user = super::own(account);
    let reply_text = format!(
        "{} auto-reply: received menu click ({}).",
        oa.nickname,
        info.trim_start_matches("#bizmenu#")
    );
    let now = super::clock(db)?;
    let (_, cmd) = super::store_message(
        db,
        account,
        1,
        oa.id,
        &self_user,
        (reply_text.as_bytes(), ""),
        now.saturating_add(1),
    )?;
    super::append(db, account, &cmd)?;
    super::notify(db, account, 1)?;
    p::message(&[p::bytes(1, &p::int32(1, 0))])
}

/// Synthetic read-only `subscribemsg` reply (CGI 2920) for simulator tests.
pub(super) fn notices(
    username: &str,
    _action: wechat_protocol::official_accounts::SubscribeMsgReadAction,
) -> Result<wechat_protocol::official_accounts::SubscribeMsgReply> {
    let Some(oa) = lookup_oa(username) else {
        return Err(anyhow::Error::new(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::Biz,
            -1,
        )));
    };
    Ok(wechat_protocol::official_accounts::SubscribeMsgReply {
        is_open: true,
        wording: Some("Receive service notifications from this Official Account.".into()),
        account_name: Some(oa.nickname.into()),
        account_icon_url: Some(format!("agentwechat-simulator://avatar/{}", oa.id)),
        notify_switch_status: Some(1),
        items: vec![wechat_protocol::official_accounts::SubscribeMsgItem {
            template_id: format!("tpl_{}", oa.alias),
            title: format!("{} alerts", oa.nickname),
            setting_status: 1,
            is_open: true,
            is_ban: false,
        }],
    })
}
