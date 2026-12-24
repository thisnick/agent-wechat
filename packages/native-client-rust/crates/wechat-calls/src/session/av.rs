//! Direct-call AV snapshot parsing and pre-binding staging for incoming offers.
//!
//! An incoming direct invitation and its ringing `Ack` (`8069`) can omit the
//! caller's numeric `member_id`, leaving the caller unbound until a `LiveSync`
//! roster (`kind = 10`) or `Join` (`3361`) binds it. If a ringing `LiveSync`
//! delivers an AV snapshot (`kind = 12`) before that roster arrives, stage at
//! most one newest wire-validated snapshot and verify/promote it once the
//! roster binds the caller. Outgoing and joined calls stay fail-closed.
use super::*;

#[derive(Clone)]
pub(super) struct PendingUnboundAv {
    pub(super) observed_peer: Option<u16>,
    pub(super) sequence: u32,
    pub(super) snapshot: AvSnapshot,
}

pub(super) fn av(raw: &[u8], own: u16, peer: u16) -> Result<(u32, AvSnapshot)> {
    parse_av(raw, own, Some(peer))
}

/// Check that every member entry in an AV snapshot belongs to the two active
/// participants and stays within the call mode's supported AV bitmask.
///
/// WeChat's AV member list is a replacement snapshot of active streams: a
/// muted participant (or video participant with both microphone and camera
/// off) may appear with `status == 0` or be omitted from the list entirely.
/// Keeping metadata opaque prevents microphone/camera changes from replacing
/// negotiated codec, crypto, or packet counters.
pub(super) fn av_update_allowed(room: &ActiveRoom, av: &AvSnapshot, own: &str) -> bool {
    let Some(local) = room.members.get(own) else {
        return false;
    };
    let Some(peer) = room.members.get(&room.peer) else {
        return false;
    };
    let max_status = if room.video_mode { 3 } else { 1 };
    av.iter().all(|(&member, &(status, _))| {
        (member == local.member || member == peer.member) && status <= max_status
    })
}

fn parse_av(raw: &[u8], own: u16, peer: Option<u16>) -> Result<(u32, AvSnapshot)> {
    let values = fields(raw)?;
    only(&values, &[1, 2, 3, 4])?;
    for field in values.iter().filter(|f| matches!(f.number, 1 | 2)) {
        match &field.value {
            Value::Varint(v) => {
                u32::try_from(*v)?;
            }
            Value::Bytes(packed) => {
                ensure!(packed.len() <= 256, "AV member list too large");
            }
            _ => bail!("Invalid AV member list wire type"),
        }
    }
    let sequence = u32::try_from(number(&values, 3, Some(0))?)?;
    let mut members = BTreeMap::new();
    let mut unknown_peer: Option<u16> = None;
    for raw in repeated(&values, 4, 2)? {
        let values = fields(raw)?;
        only(&values, &[1, 2, 3, 4, 5])?;
        // Proto3 omits zero-valued scalar fields (`member_id == 0` or `status == 0`
        // when both microphone and camera are off).
        let member = u16::try_from(number(&values, 1, Some(0))?)?;
        let allowed = match peer {
            Some(peer) => [own, peer].contains(&member),
            None if member == own => true,
            None => match unknown_peer {
                None => {
                    unknown_peer = Some(member);
                    true
                }
                Some(_) => false,
            },
        };
        ensure!(
            allowed && !members.contains_key(&member),
            "Unexpected AV member"
        );
        // Newer direct-call answers can carry an opaque length-delimited field 4
        // instead of the scalar value accepted on older paths.
        match p::optional(&values, 4)? {
            None | Some(Value::Bytes(_)) => {}
            Some(Value::Varint(value)) => {
                u32::try_from(*value)?;
            }
            Some(_) => bail!("Invalid AV member field 4 wire type"),
        }
        u32::try_from(number(&values, 5, Some(0))?)?;
        members.insert(
            member,
            (
                u32::try_from(number(&values, 2, Some(0))?)?,
                p::optional_data(&values, 3)?
                    .map(|info| {
                        ensure!(info.len() <= 1024, "Microphone metadata too large");
                        Ok(info.to_vec())
                    })
                    .transpose()?,
            ),
        );
    }
    Ok((sequence, members))
}

pub(super) fn apply_live_sync_av(
    next: &mut ActiveRoom,
    bytes: &[u8],
    own_username: &str,
    origin: termination::Origin,
    local_status: u32,
    terminal_seen: bool,
) -> Result<()> {
    let own = next.identity.own_member as u16;
    if let Some(peer) = next.original_members.get(&next.peer).map(|m| m.member) {
        let (sequence, snapshot) = av(bytes, own, peer)?;
        if sequence <= next.av_sequence {
            return Ok(());
        }
        ensure!(
            !next.media_taken || terminal_seen || av_update_allowed(next, &snapshot, own_username),
            "Post-start call AV reconfiguration unsupported"
        );
        next.av_sequence = sequence;
        next.av = snapshot;
        return Ok(());
    }
    ensure!(
        matches!(origin, termination::Origin::Callee)
            && local_status == 3
            && next.unbound_peer_openid.is_some(),
        "Call AV arrived before caller member binding"
    );
    let (sequence, snapshot) = parse_av(bytes, own, None)?;
    let snapshot_peer = snapshot.keys().copied().find(|&member| member != own);
    if let Some(prev) = next.pending_unbound_av.as_mut() {
        ensure!(
            prev.observed_peer.is_none()
                || snapshot_peer.is_none()
                || prev.observed_peer == snapshot_peer,
            "Unexpected AV member"
        );
        prev.observed_peer = prev.observed_peer.or(snapshot_peer);
        if sequence > prev.sequence {
            prev.sequence = sequence;
            prev.snapshot = snapshot;
        }
    } else {
        next.pending_unbound_av = Some(PendingUnboundAv {
            observed_peer: snapshot_peer,
            sequence,
            snapshot,
        });
    }
    Ok(())
}

pub(super) fn promote_pending_unbound_av(next: &mut ActiveRoom, peer_member: u16) -> Result<()> {
    let Some(pending) = next.pending_unbound_av.take() else {
        return Ok(());
    };
    let own = next.identity.own_member as u16;
    // Matches the bound AV member check: any non-own member seen before binding
    // (including from stale or superseded snapshots) must match `peer_member`.
    ensure!(
        pending
            .observed_peer
            .is_none_or(|member| member == peer_member)
            && pending
                .snapshot
                .keys()
                .all(|member| [own, peer_member].contains(member)),
        "Unexpected AV member"
    );
    if pending.sequence > next.av_sequence {
        next.av_sequence = pending.sequence;
        next.av = pending.snapshot;
    }
    Ok(())
}
