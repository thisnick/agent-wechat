//! Stateful synthetic red packets for `wechat-simulator`.
//!
//! Answers `receivewxhb`, `openwxhb` and `qrydetailwxhb` with deterministic
//! fixture data keyed by `sendId` and persisted claim state in `sim.db`.
use super::*;
use wechat_protocol::red_packets::{
    HongBaoResult, RedPacketBase, RedPacketClaimRecord, RedPacketDetailData, RedPacketDetailReply,
    RedPacketOpenReply, RedPacketRealNameInfo, RedPacketReceiveReply, RedPacketRef,
};

const GROUP_SEND_ID: &str = "sim_rp_group";
const EXPIRED_SEND_ID: &str = "sim_rp_expired";
const REAL_NAME_SEND_ID: &str = "sim_rp_realname";

struct FixtureSpec {
    hb_type: i32,
    wishing: &'static str,
    sender_name: &'static str,
    sender_username: &'static str,
    own_amount: i64,
    total_count: i32,
    total_amount: i64,
    expired: bool,
    require_real_name: bool,
    prior_claims: &'static [(&'static str, &'static str, i64, &'static str)],
}

fn spec_for(rp: &RedPacketRef) -> FixtureSpec {
    match rp.send_id.as_str() {
        GROUP_SEND_ID => FixtureSpec {
            hb_type: 1,
            wishing: "Team coffee!",
            sender_name: "Mei Chen",
            sender_username: "sim_mei",
            own_amount: 666,
            total_count: 3,
            total_amount: 1000,
            expired: false,
            require_real_name: false,
            prior_claims: &[("Daniel Park", "sim_daniel", 334, "1700000500")],
        },
        EXPIRED_SEND_ID => FixtureSpec {
            hb_type: 0,
            wishing: "Happy Friday!",
            sender_name: "Mei Chen",
            sender_username: "sim_mei",
            own_amount: 0,
            total_count: 1,
            total_amount: 200,
            expired: true,
            require_real_name: false,
            prior_claims: &[],
        },
        REAL_NAME_SEND_ID => FixtureSpec {
            hb_type: 0,
            wishing: "Best wishes!",
            sender_name: "Mei Chen",
            sender_username: "sim_mei",
            own_amount: 888,
            total_count: 1,
            total_amount: 888,
            expired: false,
            require_real_name: true,
            prior_claims: &[],
        },
        _ => FixtureSpec {
            hb_type: if rp.is_group() { 1 } else { 0 },
            wishing: "Best wishes!",
            sender_name: "Mei Chen",
            sender_username: "sim_mei",
            own_amount: 888,
            total_count: 1,
            total_amount: 888,
            expired: false,
            require_real_name: false,
            prior_claims: &[],
        },
    }
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS red_packet_claims(
            account TEXT NOT NULL,
            send_id TEXT NOT NULL,
            claimed_at INTEGER NOT NULL,
            PRIMARY KEY(account, send_id)
        );",
    )?;
    Ok(())
}

fn is_claimed(db: &Connection, account: &str, send_id: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT claimed_at FROM red_packet_claims WHERE account=?1 AND send_id=?2",
            params![account, send_id],
            |row| row.get(0),
        )
        .optional()?)
}

fn build_base(rp: &RedPacketRef, spec: &FixtureSpec, claimed: bool, own: &str) -> RedPacketBase {
    let is_sender = spec.sender_username == own;
    let (hb_status, receive_status, status_message) = if spec.expired {
        (5, 0, "This Red Packet has expired.".to_owned())
    } else if claimed {
        let hb_status = if spec.prior_claims.len() + 1 >= spec.total_count as usize {
            4
        } else {
            3
        };
        (hb_status, 2, String::new())
    } else {
        (
            if spec.prior_claims.is_empty() { 2 } else { 3 },
            0,
            "Sent you a Red Packet".to_owned(),
        )
    };
    RedPacketBase {
        result: HongBaoResult {
            service_code: 0,
            retcode: 0,
            retmsg: "ok".into(),
        },
        send_id: rp.send_id.clone(),
        wishing: spec.wishing.into(),
        is_sender,
        sender_username: spec.sender_username.into(),
        receive_status,
        hb_status,
        status_message,
        hb_type: spec.hb_type,
        expression_md5: String::new(),
    }
}

fn build_detail(
    spec: &FixtureSpec,
    claimed_at: Option<i64>,
    own: &str,
    own_nick: Option<&str>,
    offset: usize,
    limit: usize,
) -> RedPacketDetailData {
    let mut records = Vec::new();
    if let Some(ts) = claimed_at {
        records.push(RedPacketClaimRecord {
            receive_name: own_nick
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("You")
                .to_owned(),
            amount: spec.own_amount,
            receive_time: ts.to_string(),
            username: own.to_owned(),
            game_tips: if spec.hb_type == 1 {
                "Luckiest draw".into()
            } else {
                String::new()
            },
            ..Default::default()
        });
    }
    for (name, username, amount, ts) in spec.prior_claims {
        records.push(RedPacketClaimRecord {
            receive_name: (*name).to_owned(),
            amount: *amount,
            receive_time: (*ts).to_owned(),
            username: (*username).to_owned(),
            ..Default::default()
        });
    }
    let received_count = records.len() as i32;
    let received_amount: i64 = records.iter().map(|r| r.amount).sum();
    let page: Vec<_> = records.into_iter().skip(offset).take(limit).collect();
    let total_yuan = format!("{:.2}", spec.total_amount as f64 / 100.0);
    let head_title = format!(
        "{received_count}/{} opened, ¥{total_yuan} total",
        spec.total_count
    );
    RedPacketDetailData {
        amount: if claimed_at.is_some() {
            spec.own_amount
        } else {
            0
        },
        received_count,
        received_amount,
        total_count: spec.total_count,
        total_amount: spec.total_amount,
        head_title,
        change_wording: if claimed_at.is_some() {
            "Deposited to Balance".into()
        } else {
            String::new()
        },
        sender_nickname: spec.sender_name.into(),
        records: page,
        ..Default::default()
    }
}

pub(super) fn handle(db: &mut Connection, session: &Session, rpc: RedPacketRpc) -> Result<Value> {
    check_session(db, session)?;
    let own = own(&session.account);
    match rpc {
        RedPacketRpc::Receive(rp) => {
            rp.validate()?;
            let spec = spec_for(&rp);
            let claimed = is_claimed(db, &session.account, &rp.send_id)?.is_some();
            let base = build_base(&rp, &spec, claimed, &own);
            let timing_identifier = if !claimed && !spec.expired {
                format!("sim_timing_{}", rp.send_id)
            } else {
                String::new()
            };
            Ok(serde_json::to_value(RedPacketReceiveReply {
                base,
                sender_nickname: spec.sender_name.into(),
                sender_avatar_url: String::new(),
                extra_message: String::new(),
                timing_identifier,
            })?)
        }
        RedPacketRpc::Open(req) => {
            req.validate()?;
            let spec = spec_for(&req.red_packet);
            if spec.require_real_name {
                return Ok(serde_json::to_value(RedPacketOpenReply {
                    base: build_base(&req.red_packet, &spec, false, &own),
                    real_name_info: Some(RedPacketRealNameInfo {
                        guide_flag: 1,
                        guide_wording: "Complete WeChat Pay real-name verification on your phone before opening Red Packets.".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                })?);
            }
            if spec.expired {
                return Ok(serde_json::to_value(RedPacketOpenReply {
                    base: build_base(&req.red_packet, &spec, false, &own),
                    detail: build_detail(&spec, None, &own, req.nickname.as_deref(), 0, 11),
                    session_username: req.red_packet.chat.clone(),
                    ..Default::default()
                })?);
            }
            let ts = match is_claimed(db, &session.account, &req.red_packet.send_id)? {
                Some(ts) => ts,
                None => {
                    let tx = db.transaction()?;
                    let now = i64::from(clock(&tx)?);
                    tx.execute(
                        "INSERT OR IGNORE INTO red_packet_claims(account,send_id,claimed_at) VALUES(?1,?2,?3)",
                        params![session.account, req.red_packet.send_id, now],
                    )?;
                    tx.commit()?;
                    now
                }
            };
            let base = build_base(&req.red_packet, &spec, true, &own);
            let detail = build_detail(&spec, Some(ts), &own, req.nickname.as_deref(), 0, 11);
            Ok(serde_json::to_value(RedPacketOpenReply {
                base,
                detail,
                session_username: req.red_packet.chat.clone(),
                system_message: format!("You opened {}'s Red Packet", spec.sender_name),
                ..Default::default()
            })?)
        }
        RedPacketRpc::Detail(req) => {
            req.validate()?;
            let spec = spec_for(&req.red_packet);
            let claimed_at = is_claimed(db, &session.account, &req.red_packet.send_id)?;
            let offset = req.page.as_ref().map_or(0, |p| p.offset as usize);
            let base = build_base(&req.red_packet, &spec, claimed_at.is_some(), &own);
            let detail = build_detail(&spec, claimed_at, &own, None, offset, req.limit as usize);
            Ok(serde_json::to_value(RedPacketDetailReply { base, detail })?)
        }
    }
}

#[cfg(test)]
#[path = "red_packet_engine_tests.rs"]
mod tests;
