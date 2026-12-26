//! Direct-call roster parsing, participant platform classification, and
//! per-caller `Join` Vcodec1 decode-tier selection.
use super::*;
use wechat_protocol::calls::voice_offer::{
    engine_capability_with_vcodec1_decode_tier, VCODEC1_DECODE_TIER_640,
};

/// Participant platform reported in roster `ConfMember.device_type` (field 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemberDeviceType {
    /// iOS or iPadOS (`1`, live-verified on iPadOS callers).
    Ios,
    /// Android (`2`, from official Android call SDK platform numbering).
    Android,
    /// macOS (`4`, from official macOS call SDK platform numbering).
    Macos,
    /// Linux (`5`, from official Linux call SDK and live native self-entries).
    Linux,
    /// Any other non-zero wire value (such as Windows or newer platforms).
    Unknown(u32),
}

impl MemberDeviceType {
    /// Decode a roster `device_type` wire value (`0` means unset).
    pub(crate) fn from_wire(raw: u32) -> Option<Self> {
        match raw {
            0 => None,
            1 => Some(Self::Ios),
            2 => Some(Self::Android),
            4 => Some(Self::Macos),
            5 => Some(Self::Linux),
            other => Some(Self::Unknown(other)),
        }
    }

    /// Whether live evidence confirms this caller sends standard video when an
    /// answered direct HD call leaves `Cap11` field 12 (`u32SwVcodec1Dec`) at `0`.
    /// Missing, unknown, Android, and desktop callers default to `false` so
    /// `Join` advertises the 640-wide Vcodec1 receive tier (`8`).
    pub(crate) fn keeps_zero_vcodec1_decode_tier(self) -> bool {
        matches!(self, Self::Ios)
    }
}

#[derive(Clone)]
pub(super) struct Member {
    pub(super) member: u16,
    pub(super) status: u32,
    pub(super) openid: Vec<u8>,
    pub(super) device_type: Option<MemberDeviceType>,
}

/// Keep `RingingAck` at `f12 = 0`, then enable the 640-wide Vcodec1 receive tier
/// (`Cap11` field 12 = 8) in `Join` on answered direct video calls unless the
/// caller's pre-`Join` device type is proven to send standard video with `0`
/// (currently iOS/iPadOS). Android callers can send zero video packets when
/// `Join` leaves field 12 at `0`.
pub(super) fn answered_video_join_engine_capability(
    video_mode: bool,
    caller_device_type: Option<MemberDeviceType>,
    engine_capability: &[u8],
) -> Result<Option<Vec<u8>>> {
    if video_mode
        && !caller_device_type.is_some_and(MemberDeviceType::keeps_zero_vcodec1_decode_tier)
    {
        Ok(Some(engine_capability_with_vcodec1_decode_tier(
            engine_capability,
            VCODEC1_DECODE_TIER_640,
        )?))
    } else {
        Ok(None)
    }
}

pub(super) fn preserve_known_device_types(
    previous: &BTreeMap<String, Member>,
    next: &mut BTreeMap<String, Member>,
) {
    for (name, member) in next.iter_mut() {
        if member.device_type.is_none() {
            member.device_type = previous.get(name).and_then(|old| old.device_type);
        }
    }
}

pub(super) fn roster(
    raw: &[u8],
    own: &str,
    peer: &str,
    own_member: u16,
) -> Result<BTreeMap<String, Member>> {
    let values = fields(raw)?;
    roster_entries(repeated(&values, 2, 16)?, own, peer, own_member)
}

fn roster_entries(
    entries: Vec<&[u8]>,
    own: &str,
    peer: &str,
    own_member: u16,
) -> Result<BTreeMap<String, Member>> {
    let members = parse_roster_entries(entries, own, peer)?;
    ensure!(
        members.len() == 2
            && members
                .get(own)
                .is_some_and(|m| m.member == own_member && m.status == 1)
            && members
                .get(peer)
                .is_some_and(|m| (1..=3).contains(&m.status)),
        "Incomplete or unsupported personal roster"
    );
    Ok(members)
}

pub(super) fn parse_roster_entries(
    entries: Vec<&[u8]>,
    own: &str,
    peer: &str,
) -> Result<BTreeMap<String, Member>> {
    ensure!(entries.len() <= 2, "Unsupported direct roster size");
    let mut members = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for raw in entries {
        let values = fields(raw)?;
        only(&values, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10])?;
        // Some direct-call answers carry an opaque length-delimited member extension.
        p::optional_data(&values, 10)?;
        let mut device_type = None;
        for tag in [4, 5, 9] {
            if let Some(Value::Varint(value)) = p::optional(&values, tag)? {
                let value = u32::try_from(*value)?;
                if tag == 5 {
                    device_type = MemberDeviceType::from_wire(value);
                }
            } else {
                ensure!(
                    p::optional(&values, tag)?.is_none(),
                    "Invalid member scalar wire type"
                );
            }
        }
        for tag in [6, 8] {
            if let Some(value) = p::optional_data(&values, tag)? {
                std::str::from_utf8(value)?;
            }
        }
        let name = std::str::from_utf8(data(&values, 7)?)?;
        ensure!(
            (name == own || name == peer) && !members.contains_key(name),
            "Unexpected personal roster identity"
        );
        let member = u16::try_from(number(&values, 2, None)?)?;
        let status = u32::try_from(number(&values, 3, None)?)?;
        let openid = data(&values, 1)?.to_vec();
        ensure!(
            !openid.is_empty() && ids.insert(member),
            "Incomplete or duplicate personal member"
        );
        members.insert(
            name.to_owned(),
            Member {
                member,
                status,
                openid,
                device_type,
            },
        );
    }
    Ok(members)
}
