//! Pure view, detail, query-validation, refusal and contact-name formatting
//! helpers for [`super`] (`red_packet_actions`).
use super::Target;
use crate::{
    RedPacketClaimRecord, RedPacketDetail, RedPacketKind, RedPacketOpenOutcome,
    RedPacketOpenResult, RedPacketQuery, RedPacketRefusal, RedPacketStatus, RedPacketView,
};
use anyhow::{bail, ensure, Result};
use wechat_error::{codes, ErrorCode};
use wechat_profile::ProfileReader;
use wechat_protocol::red_packets::{
    RedPacketBase, RedPacketDetailData, RedPacketDetailPage, RedPacketOpenReply,
    DEFAULT_DETAIL_LIMIT, MAX_DETAIL_LIMIT,
};

pub(super) struct OpenRefusal {
    pub(super) refusal: RedPacketRefusal,
    pub(super) service_code: Option<i32>,
    pub(super) retcode: Option<i32>,
    pub(super) error_message: Option<String>,
}

pub(super) fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn resolve_display_name(
    reader: Option<&ProfileReader>,
    chat: &str,
    username: &str,
) -> Option<String> {
    let username = username.trim();
    if username.is_empty() {
        return None;
    }
    let name =
        crate::pats::display_name(reader?, chat, username).and_then(|value| non_empty(&value))?;
    if name == username && (username.starts_with("wxid_") || username.contains('@')) {
        return None;
    }
    Some(name)
}

pub(super) fn resolve_sender_name(
    reader: Option<&ProfileReader>,
    target: &Target,
    base: &RedPacketBase,
    wire_nick: &str,
) -> Option<String> {
    non_empty(wire_nick).or_else(|| {
        let user = non_empty(&base.sender_username).unwrap_or_else(|| target.sender.clone());
        resolve_display_name(reader, &target.thread, &user)
    })
}

fn expand_dollar_usernames(
    text: &str,
    reader: Option<&ProfileReader>,
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<&str>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('$') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &after[..end];
        let valid_token = !token.is_empty()
            && token.len() <= 128
            && token.chars().any(|c| c.is_ascii_alphabetic() || c == '_')
            && !token
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>');
        if valid_token {
            let resolved = resolve_display_name(reader, &target.thread, token).or_else(|| {
                let matches_sender = token == base.sender_username || token == target.sender;
                matches_sender
                    .then_some(sender_name)
                    .flatten()
                    .map(str::to_owned)
            });
            if let Some(name) = resolved {
                out.push_str(&name);
                rest = &after[end + 1..];
                continue;
            }
            if token.starts_with("wxid_")
                || token == base.sender_username
                || token == target.sender
                || token == target.own
            {
                out.push_str(token);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('$');
        rest = after;
    }
    out.push_str(rest);
    out
}

pub(super) fn clean_system_message(
    raw: &str,
    reader: Option<&ProfileReader>,
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<&str>,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = crate::payments::notice_text(trimmed)
        .or_else(|| (!trimmed.contains('<')).then(|| trimmed.to_owned()))?;
    non_empty(&expand_dollar_usernames(
        &stripped,
        reader,
        target,
        base,
        sender_name,
    ))
}

pub(super) fn live_status(
    hb_status: i32,
    receive_status: i32,
    group: bool,
    own: bool,
) -> RedPacketStatus {
    let received = receive_status == 2;
    match hb_status {
        6 => RedPacketStatus::Expired,
        5 if !received => RedPacketStatus::Expired,
        3 | 5 if received => RedPacketStatus::Opened,
        4 if received || (!group && !own) => RedPacketStatus::Opened,
        4 => RedPacketStatus::AllOpened,
        2 | 3 => RedPacketStatus::Unopened,
        _ => RedPacketStatus::Unknown,
    }
}

pub(super) fn can_view_details(base: &RedPacketBase) -> bool {
    base.receive_status == 2
        || base.is_sender
        || base.hb_type == 1
        || (base.hb_type == 3 && base.hb_status == 4)
}

pub(super) fn valid_timestamp_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(super) fn has_detail_data(detail: &RedPacketDetailData) -> bool {
    detail.amount > 0
        || detail.received_count > 0
        || detail.total_count > 0
        || !detail.records.is_empty()
        || !detail.head_title.trim().is_empty()
}

pub(super) fn build_detail(
    data: &RedPacketDetailData,
    offset: u32,
    reader: Option<&ProfileReader>,
    chat: &str,
) -> RedPacketDetail {
    let records: Vec<RedPacketClaimRecord> = data
        .records
        .iter()
        .map(|item| {
            let recipient_username = non_empty(&item.username);
            let recipient_name = non_empty(&item.receive_name)
                .or_else(|| {
                    recipient_username
                        .as_deref()
                        .and_then(|user| resolve_display_name(reader, chat, user))
                })
                .unwrap_or_default();
            RedPacketClaimRecord {
                recipient_name,
                recipient_username,
                amount_cents: item.amount,
                received_at_text: non_empty(&item.receive_time),
                game_tips: non_empty(&item.game_tips),
                answer: non_empty(&item.answer),
            }
        })
        .collect();
    let loaded = offset.saturating_add(u32::try_from(records.len()).unwrap_or(0));
    let total = u32::try_from(data.received_count).unwrap_or(0);
    let last_timestamp = data
        .records
        .last()
        .map(|item| item.receive_time.trim())
        .filter(|ts| valid_timestamp_token(ts))
        .map(str::to_owned);
    let (next_offset, before_timestamp) = if !records.is_empty() && loaded < total {
        match last_timestamp {
            Some(ts) => (Some(loaded), Some(ts)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    RedPacketDetail {
        amount_cents: data.amount,
        received_count: data.received_count,
        received_amount_cents: data.received_amount,
        total_count: data.total_count,
        total_amount_cents: data.total_amount,
        head_title: non_empty(&data.head_title),
        change_wording: non_empty(&data.change_wording),
        records,
        next_offset,
        before_timestamp,
    }
}

/// Official Linux 4.1.13.26 `openwxhb` refusal precedence (`0x55c23a0`).
pub(super) fn classify_open_refusal(reply: &RedPacketOpenReply) -> Option<OpenRefusal> {
    if !reply.base.result.succeeded() {
        return Some(OpenRefusal {
            refusal: RedPacketRefusal::Other,
            service_code: (reply.base.result.service_code != 0)
                .then_some(reply.base.result.service_code),
            retcode: (reply.base.result.retcode != 0).then_some(reply.base.result.retcode),
            error_message: non_empty(&reply.base.result.retmsg),
        });
    }
    if let Some(info) = &reply.real_name_info {
        if matches!(info.guide_flag, 1 | 2) {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::RealNameRequired,
                service_code: None,
                retcode: None,
                error_message: non_empty(&info.guide_wording),
            });
        }
    }
    if let Some(intercept) = &reply.intercept {
        if intercept.win_type != 0 {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::Intercepted,
                service_code: None,
                retcode: None,
                error_message: non_empty(&intercept.wording),
            });
        }
    }
    if let Some(jump) = &reply.jump_remind {
        if let Some(wording) = non_empty(&jump.wording) {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::PhoneRequired,
                service_code: None,
                retcode: None,
                error_message: Some(wording),
            });
        }
    }
    None
}

pub(super) fn map_status_error(error: anyhow::Error) -> anyhow::Error {
    if ErrorCode::of(&error).is_some() || wechat_protocol::is_session_rejected(&error) {
        error
    } else {
        error.context(codes::RED_PACKET_STATUS_UNAVAILABLE)
    }
}

pub(super) fn validate_query(
    query: &RedPacketQuery,
) -> Result<(u32, Option<RedPacketDetailPage>, bool)> {
    let limit = query.limit.unwrap_or(DEFAULT_DETAIL_LIMIT);
    ensure!(
        (1..=MAX_DETAIL_LIMIT).contains(&limit),
        codes::INVALID_REQUEST
    );
    let ts = query
        .before_timestamp
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if query.detail == Some(false) && (query.offset.is_some() || ts.is_some()) {
        bail!(codes::INVALID_REQUEST);
    }
    let page = match (query.offset, ts) {
        (None, None) => None,
        (Some(0), None) => None,
        (Some(offset), Some(ts)) => {
            ensure!(valid_timestamp_token(ts), codes::INVALID_REQUEST);
            Some(RedPacketDetailPage {
                offset,
                before_timestamp: ts.to_owned(),
            })
        }
        (Some(_), None) | (None, Some(_)) => bail!(codes::INVALID_REQUEST),
    };
    let want_detail = query.detail == Some(true) || query.offset.is_some() || page.is_some();
    Ok((limit, page, want_detail))
}

pub(super) fn build_view(
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<String>,
    extra_message: Option<String>,
    can_open: bool,
    detail: Option<RedPacketDetail>,
) -> RedPacketView {
    let group = target.red_packet.is_group();
    let own = base.is_sender || target.sender == target.own;
    RedPacketView {
        message_id: target.message_id.clone(),
        kind: RedPacketKind::from_wire(base.hb_type),
        red_packet_status: live_status(base.hb_status, base.receive_status, group, own),
        can_open,
        can_view_details: can_view_details(base),
        is_sender: base.is_sender,
        sender_name,
        sender_username: non_empty(&base.sender_username),
        wishing: non_empty(&base.wishing),
        status_message: non_empty(&base.status_message),
        extra_message,
        detail,
    }
}

pub(super) fn empty_open_result(message_id: &str) -> RedPacketOpenResult {
    RedPacketOpenResult {
        message_id: message_id.to_owned(),
        outcome: RedPacketOpenOutcome::Unknown,
        sent: false,
        kind: None,
        red_packet_status: None,
        sender_name: None,
        sender_username: None,
        wishing: None,
        status_message: None,
        system_message: None,
        detail: None,
        refusal: None,
        service_code: None,
        retcode: None,
        error_message: None,
    }
}

pub(super) fn apply_base_to_result(
    result: &mut RedPacketOpenResult,
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<String>,
) {
    let group = target.red_packet.is_group();
    let own = base.is_sender || target.sender == target.own;
    result.kind = Some(RedPacketKind::from_wire(base.hb_type));
    result.red_packet_status = Some(live_status(base.hb_status, base.receive_status, group, own));
    if sender_name.is_some() {
        result.sender_name = sender_name;
    }
    if let Some(username) = non_empty(&base.sender_username) {
        result.sender_username = Some(username);
    }
    if let Some(wishing) = non_empty(&base.wishing) {
        result.wishing = Some(wishing);
    }
    result.status_message = non_empty(&base.status_message);
}
