//! Synthetic Official Account fixtures for simulator tests, visual scenes and UI journeys.
use super::*;
use wechat_protocol::official_accounts::{BizAttrEntry, BizAttrSyncReply};

const HARBOUR_ID: &str = "gh_sim_harbour";
const TRANSIT_ID: &str = "gh_sim_transit";

pub(super) fn is_known(username: &str) -> bool {
    matches!(username, HARBOUR_ID | TRANSIT_ID)
}

/// Build the simulator's `ModContact` for a known synthetic Official Account,
/// preserving its `verify_flag`, `CustomizedInfo` (`biz_info`), and flag bits
/// across `GetContact` / avatar-refresh lookups.
pub(super) fn contact(db: &Connection, account: &str, username: &str) -> Result<Vec<u8>> {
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
    let (_, extra_bits) = super::contacts::settings(db, account, username)?;
    let (nickname, alias, signature, verify_info, external_info, default_starred) = match username {
        HARBOUR_ID => (
            "Harbour Hiking Club",
            "harbourhiking",
            "Weekly trail notes, route maps, and seasonal weather tips.",
            "Harbour Trail Conservancy",
            HARBOUR_MENU_JSON,
            true,
        ),
        TRANSIT_ID => (
            "Harbour Transit",
            "harbourtransit",
            "Service advisories, timetable updates, and pass alerts.",
            "Harbour Ferry & Bus Authority",
            TRANSIT_MENU_JSON,
            false,
        ),
        _ => bail!("unknown_synthetic_official_account"),
    };
    let starred = if extra_bits & 0x40 != 0 {
        true
    } else {
        default_starred
    };
    let flag: u64 = 1
        | if starred { 0x40 } else { 0 }
        | if muted { 0x200 } else { 0 }
        | if pinned { 0x800 } else { 0 };
    build_oa_mod_contact(
        username,
        nickname,
        alias,
        signature,
        verify_info,
        external_info,
        flag,
    )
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

fn build_oa_mod_contact(
    username: &str,
    nickname: &str,
    alias: &str,
    signature: &str,
    verify_info: &str,
    external_info: &str,
    flag: u64,
) -> Result<Vec<u8>> {
    let (initials, quan_pin) = groups::pinyin_fields(nickname);
    let customized = p::message(&[
        p::uint(1, 0),
        p::bytes(2, external_info.as_bytes()),
        p::bytes(3, b""),
        p::bytes(
            4,
            format!("agentwechat-simulator://avatar/{username}").as_bytes(),
        ),
    ])?;
    p::message(&[
        p::bytes(1, &p::bytes(1, username.as_bytes())),
        p::bytes(2, &p::bytes(1, nickname.as_bytes())),
        p::bytes(3, &p::bytes(1, initials.as_bytes())),
        p::bytes(4, &p::bytes(1, quan_pin.as_bytes())),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u32::MAX.into()),
        p::uint(8, flag),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
        p::bytes(21, signature.as_bytes()),
        p::uint(24, 24),
        p::bytes(25, verify_info.as_bytes()),
        p::bytes(32, alias.as_bytes()),
        p::bytes(
            40,
            format!("agentwechat-simulator://avatar/{username}").as_bytes(),
        ),
        p::bytes(42, &customized),
    ])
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
        _ => Err(anyhow::Error::new(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::Biz,
            -1,
        ))),
    }
}
