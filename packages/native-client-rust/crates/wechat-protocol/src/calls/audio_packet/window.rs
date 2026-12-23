//! Receive-window tracking and stream-family bit helpers for [`super::Live96`].
use std::collections::{BTreeMap, BTreeSet};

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
/// Legacy `Live96` (`0x96`) streams use a 16-bit modular sliding window so
/// peers whose 16-bit counter wraps in long calls continue to open without
/// disabling active-window duplicate suppression. Strict non-legacy receivers
/// and `Live98` (`0x98`) streams use a monotonic 32-bit sliding window.
#[allow(clippy::too_many_arguments)]
pub(super) fn admit_rx_window(
    rx_highest: &mut BTreeMap<u8, u32>,
    rx: &mut BTreeMap<[u8; 8], Vec<[u8; 32]>>,
    rx_high_seen: &mut BTreeMap<u8, BTreeSet<u32>>,
    base: u64,
    magic: u8,
    legacy_receive_nonce_reuse: bool,
    nonce_kind: u8,
    sequence32: u32,
    window: u32,
) -> bool {
    let modular_u16 = legacy_receive_nonce_reuse
        && magic == 0x96
        && rx_highest
            .get(&nonce_kind)
            .is_none_or(|&high| high <= u32::from(u16::MAX));
    if modular_u16 {
        let seq16 = sequence32 as u16;
        match rx_highest.get_mut(&nonce_kind) {
            Some(high) => {
                let high16 = *high as u16;
                let forward = seq16.wrapping_sub(high16);
                if forward == 0x8000 {
                    return false;
                }
                if forward > 0x8000 {
                    if u32::from(high16.wrapping_sub(seq16)) >= window {
                        return false;
                    }
                } else if forward > 0 {
                    *high = u32::from(seq16);
                }
            }
            None => {
                rx_highest.insert(nonce_kind, u32::from(seq16));
            }
        }
        let high16 = rx_highest[&nonce_kind] as u16;
        rx.retain(|nonce, _| {
            let combined = u64::from_le_bytes(*nonce).wrapping_sub(base);
            let k = (combined >> 32) as u8;
            let s = combined as u32;
            k != nonce_kind
                || (s <= u32::from(u16::MAX) && u32::from(high16.wrapping_sub(s as u16)) < window)
        });
        return true;
    }

    if rx_highest
        .get(&nonce_kind)
        .is_some_and(|high| sequence32 < *high && *high - sequence32 >= window)
    {
        return false;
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
    true
}
