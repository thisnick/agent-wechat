//! Thread preference flags, mobile heartbeat defaults, and LAN/login stage helpers.

use crate::{
    controlled_contact_fields, ordinary_identity, protobuf as p, transport::MaybeSend, wire,
    ContactRecord, Heartbeat, NativeClient, Service, ServiceRejected, MAX_MESSAGE_BYTES,
};
use anyhow::{bail, ensure, Result};
use std::borrow::Cow;

/// Validated local + scanner IPv4 peer pair for mobile LAN pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanLoginPeer {
    /// Local device IPv4 address.
    pub local: std::net::IpAddr,
    /// Scanning peer device IPv4 address.
    pub scanner: std::net::IpAddr,
}

impl LanLoginPeer {
    /// Construct a validated IPv4-only LAN peer pair.
    pub fn new(local: std::net::IpAddr, scanner: std::net::IpAddr) -> Result<Self> {
        ensure!(local.is_ipv4() && scanner.is_ipv4(), "lan_ipv4_required");
        Ok(Self { local, scanner })
    }
}

/// Login completion stage marker for diagnostics without exposing secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginCompletionStage {
    /// Approved login challenge received.
    Challenge,
    /// Credential request prepared.
    Request,
    /// Initial credential exchange in progress.
    Exchange,
    /// Authentication redirect response received.
    RedirectMap,
    /// Redirected credential exchange in progress.
    RedirectExchange,
    /// Credential response received.
    Response,
    /// Accepted account response committed.
    Account,
}

impl std::fmt::Display for LoginCompletionStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stage = match self {
            Self::Challenge => "approved challenge",
            Self::Request => "credential request",
            Self::Exchange => "initial credential exchange",
            Self::RedirectMap => "authentication redirect response",
            Self::RedirectExchange => "redirected credential exchange",
            Self::Response => "credential response",
            Self::Account => "accepted account response",
        };
        write!(f, "Login completion: {stage}")
    }
}

impl std::error::Error for LoginCompletionStage {}

/// Decoded per-conversation preference flags from a `ContactRecord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadPreferenceFlags {
    /// Whether the conversation is pinned/sticky.
    pub pinned: Option<bool>,
    /// Whether notifications are muted for this conversation.
    pub muted: Option<bool>,
    /// Whether the group is folded in the chat list.
    pub group_folded: Option<bool>,
}

/// Read known conversation flags without interpreting omitted or controlled fields as false.
pub fn thread_preference_flags(record: &ContactRecord) -> Result<ThreadPreferenceFlags> {
    ordinary_identity(&record.username)?;
    let group = record.username.ends_with("@chatroom");
    ensure!(
        group || !record.username.contains('@'),
        "ordinary_contact_required"
    );
    ensure!(
        wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    let fields = p::decode(&record.raw)?;
    let controlled = controlled_contact_fields(&record.raw)?;
    let value = |number| match p::optional(&fields, number)? {
        Some(p::Value::Varint(value)) => Ok(Some(u32::try_from(*value)?)),
        _ => Ok::<Option<u32>, anyhow::Error>(None),
    };
    let mask = value(7)?;
    let primary = if controlled.contains(&8) {
        None
    } else {
        value(8)?
    };
    let pinned = if matches!(mask, Some(u32::MAX | 0x800)) || (!group && mask == Some(0xa00)) {
        primary.map(|flag| flag & 0x800 != 0)
    } else {
        None
    };
    let muted = if group {
        match value(17)?.filter(|_| !controlled.contains(&17)) {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        }
    } else if matches!(mask, Some(u32::MAX | 0xa00 | 0x200)) {
        primary.map(|flag| flag & 0x200 != 0)
    } else {
        None
    };
    let group_folded = (group && mask == Some(u32::MAX))
        .then(|| primary.map(|flag| flag & 0x10000000 != 0))
        .flatten();
    Ok(ThreadPreferenceFlags {
        pinned,
        muted,
        group_folded,
    })
}

/// Mobile heartbeat replies may omit zero defaults for `next_interval` (field 2) or `selector` (field 3).
pub fn decode_mobile_heartbeat(input: &[u8]) -> Result<Heartbeat> {
    ensure!(
        input.len() <= MAX_MESSAGE_BYTES,
        "Heartbeat response exceeds bound"
    );
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Heartbeat, code)?;
    let next_interval = match p::optional(&f, 2)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        None => 0,
        _ => bail!("Invalid heartbeat next_interval field"),
    };
    let selector = match p::optional(&f, 3)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        None => 0,
        _ => bail!("Invalid heartbeat selector field"),
    };
    Ok(Heartbeat {
        next_interval,
        selector,
    })
}

impl NativeClient {
    /// Send CGI `518` (`/cgi-bin/micromsg-bin/heartbeat`) using [`decode_mobile_heartbeat`].
    pub async fn mobile_heartbeat_guarded<F>(
        &self,
        cursor: &[u8],
        now_secs: u32,
        before_submit: F,
    ) -> Result<Heartbeat>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let cursor = cursor.to_vec();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    518,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/heartbeat"),
                    wire::heartbeat_request_at(state, &cursor, now_secs)?,
                ))
            },
            |_, reply| decode_mobile_heartbeat(&reply),
            before_submit,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_heartbeat_accepts_omitted_zero_defaults() {
        let raw_ok: &[u8] = &[0x0a, 0x02, 0x08, 0x00];
        let beat = decode_mobile_heartbeat(raw_ok).unwrap();
        assert_eq!(beat.next_interval, 0);
        assert_eq!(beat.selector, 0);
    }

    #[test]
    fn extracts_thread_preference_flags_for_group_and_dm() {
        let dm_raw = p::message(&[
            p::bytes(1, &p::message(&[p::bytes(1, b"wxid_friend")]).unwrap()),
            p::uint(7, 0xa00),
            p::uint(8, 0x800 | 0x200),
        ])
        .unwrap();
        let dm = ContactRecord {
            username: "wxid_friend".into(),
            nickname: None,
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw: dm_raw,
        };
        assert_eq!(
            thread_preference_flags(&dm).unwrap(),
            ThreadPreferenceFlags {
                pinned: Some(true),
                muted: Some(true),
                group_folded: None,
            }
        );
    }
}
