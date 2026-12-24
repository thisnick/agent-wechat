//! Receive-window tracking and stream-family bit helpers for [`super::Live96`].
use std::collections::{BTreeMap, BTreeSet};

/// Maximum single-packet modular forward advance accepted immediately without
/// consecutive-packet confirmation (matching RFC 3550 `MAX_DROPOUT`).
pub(super) const MAX_MODULAR_FORWARD_JUMP: u16 = 3_000;
/// Forward-gap threshold below which media families (`0x10`, `0x20`, `0x40`)
/// resync after [`SHORT_RESYNC_PACKETS`] consecutive packets; larger forward
/// gaps in `(MAX_SHORT_RESYNC_JUMP, 0x8000)` require [`LONG_RESYNC_PACKETS`]
/// consecutive packets so high-rate video outages recover without letting short
/// same-cycle replay bursts shift the window.
const MAX_SHORT_RESYNC_JUMP: u16 = 16_384;
/// Maximum forward step between consecutive candidate packets during resync
/// (tolerating minor packet loss while recovering from a long network gap).
const MAX_RESYNC_STEP: u16 = 8;
/// Consecutive forward-ordered packets required for a medium gap in
/// `(MAX_MODULAR_FORWARD_JUMP, MAX_SHORT_RESYNC_JUMP]`.
const SHORT_RESYNC_PACKETS: u8 = 3;
/// Consecutive forward-ordered packets required for a very large forward gap
/// starting in `(MAX_SHORT_RESYNC_JUMP, 0x8000)`.
const LONG_RESYNC_PACKETS: u8 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResyncCandidate {
    last_seq: u16,
    run: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingRollback {
    prev_high: u16,
    remaining: u32,
}

/// Per-kind modular resync state tracking separate medium-gap and long-gap
/// candidates (so stray far-old packets cannot abort an active medium-gap
/// recovery) plus a short rollback guard after a tentative resync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ModularResync {
    short_cand: Option<ResyncCandidate>,
    long_cand: Option<ResyncCandidate>,
    rollback: Option<PendingRollback>,
}

impl ModularResync {
    fn clear_candidates(&mut self) {
        self.short_cand = None;
        self.long_cand = None;
    }

    fn is_empty(self) -> bool {
        self.short_cand.is_none() && self.long_cand.is_none() && self.rollback.is_none()
    }
}

fn step_resync_candidate(slot: &mut Option<ResyncCandidate>, seq16: u16, required: u8) -> bool {
    if let Some(cand) = *slot {
        let ahead = seq16.wrapping_sub(cand.last_seq);
        if (1..=MAX_RESYNC_STEP).contains(&ahead) {
            let next_run = cand.run.saturating_add(1);
            if next_run >= required {
                return true;
            }
            *slot = Some(ResyncCandidate {
                last_seq: seq16,
                run: next_run,
            });
            return false;
        }
        // Duplicate or slightly reordered packet behind `last_seq`: keep the
        // active candidate intact without advancing `run`.
        if cand.last_seq.wrapping_sub(seq16) <= MAX_RESYNC_STEP {
            return false;
        }
    }
    *slot = Some(ResyncCandidate {
        last_seq: seq16,
        run: 1,
    });
    false
}

/// Result of attempting to admit a packet into the per-kind receive window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdmitOutcome {
    Rejected,
    Admitted { crossed_wrap: bool },
}

/// Bitmask position for each outbound `Live96` sequence family.
pub(super) fn family_wrap_bit(nonce_kind: u8) -> Option<u8> {
    match nonce_kind & 0xf0 {
        0x10 if nonce_kind == 0x10 => Some(1 << 0),
        0x20 | 0x60 => Some(1 << 1),
        0x30 if nonce_kind == 0x30 => Some(1 << 2),
        0x50 if nonce_kind == 0x50 => Some(1 << 3),
        0x70 if nonce_kind == 0x70 => Some(1 << 4),
        _ => None,
    }
}

/// Admit `sequence32` into the per-kind receive replay window and prune evicted
/// entries from `rx` (and `rx_high_seen` in legacy receive mode).
///
/// Legacy `Live96` (`0x96`) streams use a 16-bit modular sliding window with a
/// bounded single-packet forward jump ([`MAX_MODULAR_FORWARD_JUMP`]) and, for
/// media families (`0x10`, `0x20`, `0x40`), two-tier forward-only consecutive
/// packet resync ([`SHORT_RESYNC_PACKETS`] up to [`MAX_SHORT_RESYNC_JUMP`],
/// [`LONG_RESYNC_PACKETS`] up to `0x7fff`) with rollback to the prior high on a
/// fresh packet. Strict non-legacy receivers and `Live98` (`0x98`) streams use a
/// monotonic 32-bit sliding window.
#[allow(clippy::too_many_arguments)]
pub(super) fn admit_rx_window(
    rx_highest: &mut BTreeMap<u8, u32>,
    rx_resync: &mut BTreeMap<u8, ModularResync>,
    rx: &mut BTreeMap<[u8; 8], Vec<[u8; 32]>>,
    rx_high_seen: &mut BTreeMap<u8, BTreeSet<u32>>,
    base: u64,
    magic: u8,
    legacy_receive_nonce_reuse: bool,
    nonce_kind: u8,
    sequence32: u32,
    window: u32,
) -> AdmitOutcome {
    let modular_u16 = legacy_receive_nonce_reuse
        && magic == 0x96
        && rx_highest
            .get(&nonce_kind)
            .is_none_or(|&high| high <= u32::from(u16::MAX));
    if modular_u16 {
        return admit_modular_u16(
            rx_highest,
            rx_resync,
            rx,
            base,
            nonce_kind,
            sequence32 as u16,
            window,
        );
    }

    rx_resync.remove(&nonce_kind);
    if rx_highest
        .get(&nonce_kind)
        .is_some_and(|high| sequence32 < *high && *high - sequence32 >= window)
    {
        return AdmitOutcome::Rejected;
    }
    let high = rx_highest.entry(nonce_kind).or_insert(sequence32);
    *high = (*high).max(sequence32);
    let minimum = high.saturating_sub(window - 1);
    rx.retain(|nonce, _| {
        let combined = u64::from_le_bytes(*nonce).wrapping_sub(base);
        let k = (combined >> 32) as u8;
        let s = combined as u32;
        k != nonce_kind || s >= minimum
    });
    if legacy_receive_nonce_reuse {
        if let Some(high_seen) = rx_high_seen.get_mut(&nonce_kind) {
            high_seen.retain(|&s| s >= minimum);
        }
    }
    AdmitOutcome::Admitted {
        crossed_wrap: false,
    }
}

fn prune_modular_rx(
    rx: &mut BTreeMap<[u8; 8], Vec<[u8; 32]>>,
    base: u64,
    nonce_kind: u8,
    high16: u16,
    rollback_high: Option<u16>,
    window: u32,
) {
    rx.retain(|nonce, _| {
        let combined = u64::from_le_bytes(*nonce).wrapping_sub(base);
        let k = (combined >> 32) as u8;
        let s = combined as u32;
        if k != nonce_kind {
            return true;
        }
        if s > u32::from(u16::MAX) {
            return false;
        }
        let s16 = s as u16;
        u32::from(high16.wrapping_sub(s16)) < window
            || rollback_high.is_some_and(|prev| u32::from(prev.wrapping_sub(s16)) < window)
    });
}

fn admit_modular_u16(
    rx_highest: &mut BTreeMap<u8, u32>,
    rx_resync: &mut BTreeMap<u8, ModularResync>,
    rx: &mut BTreeMap<[u8; 8], Vec<[u8; 32]>>,
    base: u64,
    nonce_kind: u8,
    seq16: u16,
    window: u32,
) -> AdmitOutcome {
    let mut crossed_wrap = false;
    match rx_highest.get_mut(&nonce_kind) {
        Some(high) => {
            let high16 = *high as u16;
            let forward = seq16.wrapping_sub(high16);
            let backward = high16.wrapping_sub(seq16);
            let pending_rb = rx_resync.get(&nonce_kind).and_then(|s| s.rollback);
            if let Some(rb) = pending_rb {
                let rb_forward = seq16.wrapping_sub(rb.prev_high);
                if (1..=MAX_MODULAR_FORWARD_JUMP).contains(&rb_forward) {
                    crossed_wrap = seq16 < rb.prev_high;
                    *high = u32::from(seq16);
                    rx_resync.remove(&nonce_kind);
                    prune_modular_rx(rx, base, nonce_kind, seq16, None, window);
                    return AdmitOutcome::Admitted { crossed_wrap };
                }
            }
            if forward == 0 || u32::from(backward) < window {
                if let Some(state) = rx_resync.get_mut(&nonce_kind) {
                    state.clear_candidates();
                    if state.is_empty() {
                        rx_resync.remove(&nonce_kind);
                    }
                }
            } else if forward <= MAX_MODULAR_FORWARD_JUMP {
                crossed_wrap = seq16 < high16;
                *high = u32::from(seq16);
                if let Some(state) = rx_resync.get_mut(&nonce_kind) {
                    state.clear_candidates();
                    if let Some(rb) = state.rollback.as_mut() {
                        rb.remaining = rb.remaining.saturating_sub(1);
                        if rb.remaining == 0 {
                            state.rollback = None;
                        }
                    }
                    if state.is_empty() {
                        rx_resync.remove(&nonce_kind);
                    }
                }
            } else {
                // Low-rate QoS/RUDP/control families (0x30/0x50/0x70) never resync
                // beyond MAX_MODULAR_FORWARD_JUMP (~50 minutes of packet loss).
                let allow_resync = matches!(nonce_kind & 0xf0, 0x10 | 0x20 | 0x40);
                if !allow_resync {
                    return AdmitOutcome::Rejected;
                }
                let resynced = if forward <= MAX_SHORT_RESYNC_JUMP {
                    let state = rx_resync.entry(nonce_kind).or_default();
                    step_resync_candidate(&mut state.short_cand, seq16, SHORT_RESYNC_PACKETS)
                } else {
                    let continues_long = rx_resync
                        .get(&nonce_kind)
                        .and_then(|s| s.long_cand)
                        .is_some_and(|cand| {
                            (1..=MAX_RESYNC_STEP).contains(&seq16.wrapping_sub(cand.last_seq))
                        });
                    // Reject backward-half packets (`>= 0x8000`) early without
                    // disturbing any active resync candidate. A long run that
                    // started in `< 0x8000` is allowed to finish across 0x8000.
                    if !continues_long && forward >= 0x8000 {
                        return AdmitOutcome::Rejected;
                    }
                    let state = rx_resync.entry(nonce_kind).or_default();
                    step_resync_candidate(&mut state.long_cand, seq16, LONG_RESYNC_PACKETS)
                };
                if !resynced {
                    return AdmitOutcome::Rejected;
                }
                crossed_wrap = seq16 < high16;
                *high = u32::from(seq16);
                let state = rx_resync.entry(nonce_kind).or_default();
                state.clear_candidates();
                if state.rollback.is_none() {
                    state.rollback = Some(PendingRollback {
                        prev_high: high16,
                        remaining: window,
                    });
                }
            }
        }
        None => {
            rx_highest.insert(nonce_kind, u32::from(seq16));
            rx_resync.remove(&nonce_kind);
        }
    }
    let high16 = rx_highest[&nonce_kind] as u16;
    let rollback_high = rx_resync
        .get(&nonce_kind)
        .and_then(|state| state.rollback.map(|rb| rb.prev_high));
    prune_modular_rx(rx, base, nonce_kind, high16, rollback_high, window);
    AdmitOutcome::Admitted { crossed_wrap }
}
