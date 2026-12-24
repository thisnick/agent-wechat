use super::*;

fn epoch() -> MediaEpoch {
    MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    }
}

fn context() -> MediaContext {
    MediaContext {
        room_id: 9,
        own_member: 0,
        peer_member: 1,
        connection_id: 2,
    }
}

fn swapped(ctx: MediaContext) -> MediaContext {
    MediaContext {
        own_member: ctx.peer_member,
        peer_member: ctx.own_member,
        ..ctx
    }
}

/// Build an independent raw `Live96` (`0x96`, 19-byte header) datagram at `seq16 = 0`
/// using the original 8-byte-nonce ChaCha20-Poly1305 known-answer vector #2
/// (not produced by `Live96::seal_*`).
fn independent_live96_seq0_vector(kind: u8) -> ([u8; 32], u64, u16, Vec<u8>, Vec<u8>) {
    let key: [u8; 32] =
        hex::decode("9456a10f0c4b0644e9524fedcc329f052c443f55df5d911f4c172e07121e3740")
            .unwrap()
            .try_into()
            .unwrap();
    let vector_nonce =
        u64::from_le_bytes(hex::decode("beb908121cb81960").unwrap().try_into().unwrap());
    let nonce_base = vector_nonce.wrapping_sub(u64::from(kind) << 32);
    // First 2 plaintext bytes of vector #2 are `[0x67, 0x73]` (protected peer member `0x7367`).
    let peer_member = u16::from_le_bytes([0x67, 0x73]);
    let expected_payload = hex::decode("6a080137aef7b92f53145b6ec56622").unwrap();
    let ciphertext_and_tag =
        hex::decode("4576fc20a665cd99f668062c319677cd82a2bbd02898dbd27db411e002570cf3d5").unwrap();

    let mut packet = Vec::with_capacity(HEADER + ciphertext_and_tag.len());
    packet.extend([0x96, HEADER as u8]);
    packet.extend(9u64.to_le_bytes()); // room_id
    packet.extend(peer_member.to_le_bytes()); // clear member
    packet.extend(0u16.to_le_bytes()); // clear_sequence wrapped to 0
    packet.push(kind);
    packet.extend(0u16.to_le_bytes()); // seq16 = 0 after wrap
    packet.extend([0, 2]); // ext_byte=0, connection_id=2
    packet.extend(&ciphertext_and_tag);
    (key, nonce_base, peer_member, expected_payload, packet)
}

#[test]
fn legacy_receive_opens_live96_packets_across_u16_wrap_with_independent_vector() {
    let (key, nonce_base, peer_member, expected_payload, wrapped_seq0) =
        independent_live96_seq0_vector(0x10);
    let rx_ctx = MediaContext {
        room_id: 9,
        own_member: 1,
        peer_member,
        connection_id: 2,
    };
    let tx_ctx = swapped(rx_ctx);

    let mut peer = Live96::new(key, nonce_base, tx_ctx, epoch()).unwrap();
    peer.authorize_transmit(
        epoch(),
        TransmitScope::VerifiedGeneration { key_generation: 1 },
    )
    .unwrap();
    peer.next_audio = u32::from(u16::MAX - 1);

    let raw_a = ordinary95_single(0, 65534, 1000, &[1, 2, 3]).unwrap();
    let raw_b = ordinary95_single(0, 65535, 1320, &[4, 5, 6]).unwrap();
    let pkt_65534 = peer.seal_audio(epoch(), 0, &raw_a).unwrap();
    let pkt_65535 = peer.seal_audio(epoch(), 20, &raw_b).unwrap();

    // Both `new_legacy_receive_only` and `LegacyRelayAudio` open across the wrap.
    let mut legacy_rx = Live96::new_legacy_receive_only(key, nonce_base, rx_ctx, epoch()).unwrap();
    let mut legacy_duplex = Live96::new(key, nonce_base, rx_ctx, epoch()).unwrap();
    legacy_duplex
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();

    for recv in [&mut legacy_rx, &mut legacy_duplex] {
        assert_eq!(
            recv.open(epoch(), &pkt_65534).unwrap().unwrap().sequence,
            65534
        );
        assert_eq!(
            recv.open(epoch(), &pkt_65535).unwrap().unwrap().sequence,
            65535
        );
        let opened = recv
            .open(epoch(), &wrapped_seq0)
            .unwrap()
            .expect("legacy receive must accept wrapped seq16 = 0 packet after 65535");
        assert_eq!(opened.sequence, 0);
        assert_eq!(opened.sequence32(), 0);
        assert_eq!(opened.payload(), expected_payload);
    }

    // Relay QoS (`0x30`, `peer_member = 0xffff`) uses legacy receive mode and also wraps.
    let mut qos_peer = Live96::new(
        [7; 32],
        11,
        MediaContext {
            room_id: 9,
            own_member: 0xffff,
            peer_member: 0,
            connection_id: 2,
        },
        epoch(),
    )
    .unwrap();
    qos_peer
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    qos_peer.set_allow_legacy_wrap(true);
    qos_peer.next_qos = u32::from(u16::MAX - 1);

    let mut relay_qos = Live96::new_relay_qos([7; 32], 11, 9, 0, 2, epoch()).unwrap();
    for expected_seq in [65534u16, 65535, 0, 1] {
        let pkt = qos_peer
            .seal_qos_p2s(epoch(), 0, &[0x0b, expected_seq as u8])
            .unwrap();
        let opened = relay_qos.open(epoch(), &pkt).unwrap().unwrap();
        assert_eq!(opened.sequence, expected_seq);
    }
}

#[test]
fn legacy_receive_modular_window_handles_reordering_replays_stale_and_ambiguity_across_wrap() {
    let mut peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    peer.authorize_transmit(
        epoch(),
        TransmitScope::LegacyRelayAudio { key_generation: 1 },
    )
    .unwrap();
    peer.set_allow_legacy_wrap(true);

    let mut recv = Live96::new_legacy_receive_only([7; 32], 11, context(), epoch()).unwrap();

    let seal_at = |p: &mut Live96, kind: u8, seq: u16, tag: u8| -> Vec<u8> {
        match kind & 0xf0 {
            0x10 => {
                p.next_audio = u32::from(seq);
                let raw = ordinary95_single(0, seq, u32::from(seq) * 320, &[tag, 1, 2]).unwrap();
                p.seal_audio(epoch(), 0, &raw).unwrap()
            }
            0x20 => {
                p.next_video = u32::from(seq);
                p.seal_video(epoch(), 0, kind & 0x0f, true, &[0x03, tag, 1, 2])
                    .unwrap()
            }
            _ => unreachable!(),
        }
    };

    // Audio (64-packet window): deliver 65533, 65535, 0, 1, then late 65534.
    let p65533 = seal_at(&mut peer, 0x10, 65533, 1);
    let p65534 = seal_at(&mut peer, 0x10, 65534, 2);
    let p65535 = seal_at(&mut peer, 0x10, 65535, 3);
    let p0 = seal_at(&mut peer, 0x10, 0, 4);
    let p1 = seal_at(&mut peer, 0x10, 1, 5);
    let p_stale = seal_at(&mut peer, 0x10, 65400, 6);
    let p_half = seal_at(&mut peer, 0x10, 1u16.wrapping_add(0x8000), 7);
    let p2 = seal_at(&mut peer, 0x10, 2, 8);

    assert_eq!(
        recv.open(epoch(), &p65533).unwrap().unwrap().sequence,
        65533
    );
    assert_eq!(
        recv.open(epoch(), &p65535).unwrap().unwrap().sequence,
        65535
    );
    assert_eq!(recv.open(epoch(), &p0).unwrap().unwrap().sequence, 0);
    assert_eq!(recv.open(epoch(), &p1).unwrap().unwrap().sequence, 1);
    // Out-of-order 65534 is 3 behind high=1 (< 64): accepted once, replay rejected.
    assert_eq!(
        recv.open(epoch(), &p65534).unwrap().unwrap().sequence,
        65534
    );
    assert!(recv.open(epoch(), &p65534).unwrap().is_none());
    assert!(recv.open(epoch(), &p65535).unwrap().is_none());
    assert!(recv.open(epoch(), &p0).unwrap().is_none());
    assert!(recv.open(epoch(), &p1).unwrap().is_none());
    // Stale packet outside 64-packet window behind 1 is rejected.
    assert!(recv.open(epoch(), &p_stale).unwrap().is_none());
    // Exact half-range jump (delta == 0x8000) is rejected without moving high=1.
    assert!(recv.open(epoch(), &p_half).unwrap().is_none());
    assert_eq!(recv.rx_highest.get(&0x10), Some(&1));
    assert_eq!(recv.open(epoch(), &p2).unwrap().unwrap().sequence, 2);

    // Video (256-packet window): lag 237 accepted, lag 337 rejected.
    let v65535 = seal_at(&mut peer, 0x21, 65535, 10);
    let v1 = seal_at(&mut peer, 0x21, 1, 11);
    let v_ok = seal_at(&mut peer, 0x21, 65300, 12);
    let v_old = seal_at(&mut peer, 0x21, 65200, 13);
    assert_eq!(
        recv.open(epoch(), &v65535).unwrap().unwrap().sequence,
        65535
    );
    assert_eq!(recv.open(epoch(), &v1).unwrap().unwrap().sequence, 1);
    assert_eq!(recv.open(epoch(), &v_ok).unwrap().unwrap().sequence, 65300);
    assert!(recv.open(epoch(), &v_ok).unwrap().is_none());
    assert!(recv.open(epoch(), &v_old).unwrap().is_none());
}

#[test]
fn strict_modes_and_default_legacy_scope_stay_fail_closed_at_wrap() {
    let (key, nonce_base, peer_member, _, wrapped_seq0) = independent_live96_seq0_vector(0x10);
    let rx_ctx = MediaContext {
        room_id: 9,
        own_member: 1,
        peer_member,
        connection_id: 2,
    };
    let mut peer = Live96::new(key, nonce_base, swapped(rx_ctx), epoch()).unwrap();
    peer.authorize_transmit(
        epoch(),
        TransmitScope::VerifiedGeneration { key_generation: 1 },
    )
    .unwrap();
    peer.next_audio = u32::from(u16::MAX);
    let raw = ordinary95_single(0, 65535, 320, &[1, 2, 3]).unwrap();
    let pkt_65535 = peer.seal_audio(epoch(), 0, &raw).unwrap();

    // Strict receive-only still drops wrapped seq16 = 0 after 65535.
    let mut strict_rx = Live96::new_receive_only(key, nonce_base, rx_ctx, epoch()).unwrap();
    assert!(strict_rx.open(epoch(), &pkt_65535).unwrap().is_some());
    assert!(strict_rx.open(epoch(), &wrapped_seq0).unwrap().is_none());

    // VerifiedGeneration fails closed at u16::MAX even if `set_allow_legacy_wrap(true)` is called.
    let mut verified = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    verified
        .authorize_transmit(
            epoch(),
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    verified.set_allow_legacy_wrap(true);
    verified.next_audio = u32::from(u16::MAX);
    assert!(verified.seal_audio(epoch(), 0, &raw).is_ok());
    assert!(verified.seal_audio(epoch(), 20, &raw).is_err());

    // IsolatedCompatibilityTest also ignores `set_allow_legacy_wrap(true)`.
    let mut isolated = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    isolated
        .authorize_transmit(
            epoch(),
            TransmitScope::IsolatedCompatibilityTest {
                intent_id: [1; 32],
                deadline_ms: 60_000,
                allow_known_audio_overlap: true,
            },
        )
        .unwrap();
    isolated.set_allow_legacy_wrap(true);
    isolated.next_audio = u32::from(u16::MAX);
    assert!(isolated.seal_audio(epoch(), 0, &raw).is_ok());
    assert!(isolated.seal_audio(epoch(), 20, &raw).is_err());

    // Default LegacyRelayAudio (`allow_legacy_wrap == false`) still fails closed at u16::MAX.
    let mut default_legacy = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    default_legacy
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    default_legacy.next_audio = u32::from(u16::MAX);
    assert!(default_legacy.seal_audio(epoch(), 0, &raw).is_ok());
    assert!(default_legacy.seal_audio(epoch(), 20, &raw).is_err());
}

#[test]
fn legacy_opt_in_wraps_all_five_families_bidirectionally_across_multiple_cycles() {
    let mut a = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    let mut b = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    for ch in [&mut a, &mut b] {
        ch.authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
        ch.set_allow_legacy_wrap(true);
    }

    // Wrap clear_sequence across u32::MAX -> 0 as well.
    a.clear_sequence = u32::MAX - 1;
    b.clear_sequence = u32::MAX - 1;

    // On cycle 0, keep pre-wrap 0x30/0x50/0x70 sequences disjoint until one side
    // crosses 65535 -> 0; post-wrap cycles exercise shared sequences across all
    // five families.
    for cycle in 0..3u8 {
        for (idx, ch) in [&mut a, &mut b].into_iter().enumerate() {
            let offset = if cycle == 0 && idx == 1 { 0 } else { 1 };
            ch.next_audio = u32::from(u16::MAX - 1);
            ch.next_video = u32::from(u16::MAX - 1);
            ch.next_qos = u32::from(u16::MAX - offset);
            ch.next_rudp = u32::from(u16::MAX - offset);
            ch.next_control = u32::from(u16::MAX - offset);
        }
        for step in 0..5u16 {
            let expected_seq = 65534u16.wrapping_add(step);
            let expected_b_low = if cycle == 0 {
                65535u16.wrapping_add(step)
            } else {
                expected_seq
            };
            let audio_payload =
                ordinary95_single(0, expected_seq, u32::from(step) * 320, &[cycle, step as u8])
                    .unwrap();
            let a_audio = a.seal_audio(epoch(), 0, &audio_payload).unwrap();
            let b_audio = b.seal_audio(epoch(), 0, &audio_payload).unwrap();
            assert_eq!(
                b.open(epoch(), &a_audio).unwrap().unwrap().sequence,
                expected_seq
            );
            assert_eq!(
                a.open(epoch(), &b_audio).unwrap().unwrap().sequence,
                expected_seq
            );

            // Video (0x21) and RTCP (0x61) share the video counter and nonce family (0x21).
            let a_vid = if step % 2 == 0 {
                a.seal_video(epoch(), 0, 1, true, &[3, cycle, step as u8])
                    .unwrap()
            } else {
                a.seal_video_rtcp(epoch(), 0, 1, &[0x66, cycle, step as u8])
                    .unwrap()
            };
            let b_vid = b
                .seal_video_nack(epoch(), 0, 1, &[0x06, cycle, step as u8])
                .unwrap();
            assert_eq!(
                b.open(epoch(), &a_vid).unwrap().unwrap().sequence,
                expected_seq
            );
            assert_eq!(
                a.open(epoch(), &b_vid).unwrap().unwrap().sequence,
                expected_seq
            );

            // QoS (0x30) wraps cleanly at 18.2 h without closing on overlap.
            // On cycle 0, b wraps 65535 -> 0 first so a observes b's wrap before a hits 65535.
            let b_qos = b
                .seal_qos_p2s(epoch(), 0, &[0x0b, cycle, step as u8])
                .unwrap();
            assert_eq!(
                a.open(epoch(), &b_qos).unwrap().unwrap().sequence,
                expected_b_low
            );
            let a_qos = a
                .seal_qos_p2s(epoch(), 0, &[0x0b, cycle, step as u8])
                .unwrap();
            assert_eq!(
                b.open(epoch(), &a_qos).unwrap().unwrap().sequence,
                expected_seq
            );

            // RUDP (0x50) wraps cleanly even when peer used the same sequences in prior cycles.
            let b_rudp = b
                .seal_rudp(epoch(), 0, &[9, cycle, step as u8])
                .unwrap()
                .expect("RUDP send succeeds with legacy wrap enabled");
            assert!(a.open(epoch(), &b_rudp).unwrap().is_some());
            let a_rudp = a
                .seal_rudp(epoch(), 0, &[8, cycle, step as u8])
                .unwrap()
                .expect("RUDP send succeeds with legacy wrap enabled");
            assert!(b.open(epoch(), &a_rudp).unwrap().is_some());

            // Control (0x70) wraps cleanly and probe reply continues working past wrap.
            let b_ctrl = b.seal_probe_init(epoch(), 0).unwrap();
            let opened_ctrl = a.open(epoch(), &b_ctrl).unwrap().unwrap();
            assert_eq!(opened_ctrl.sequence, expected_b_low);
            let reply = a
                .reply_to_probe(epoch(), 0, &opened_ctrl)
                .unwrap()
                .expect("probe reply succeeds past wrap");
            assert_eq!(
                b.open(epoch(), &reply).unwrap().unwrap().payload(),
                &[8, 1, 18, 2, 8, 2]
            );
        }
        // Step every family smoothly around the 16-bit circle within MAX_MODULAR_FORWARD_JUMP
        // before the next wrap boundary.
        for mid in (2_500u32..=65_000).step_by(2_500) {
            for ch in [&mut a, &mut b] {
                ch.next_audio = mid;
                ch.next_video = mid;
                ch.next_qos = mid;
                ch.next_rudp = mid;
                ch.next_control = mid;
            }
            let audio = ordinary95_single(0, mid as u16, mid * 320, &[0xcc, cycle]).unwrap();
            let pa = a.seal_audio(epoch(), 0, &audio).unwrap();
            let pb = b.seal_audio(epoch(), 0, &audio).unwrap();
            assert!(b.open(epoch(), &pa).unwrap().is_some());
            assert!(a.open(epoch(), &pb).unwrap().is_some());
            let va = a
                .seal_video(epoch(), 0, 1, true, &[3, 0xcc, cycle])
                .unwrap();
            let vb = b
                .seal_video(epoch(), 0, 1, true, &[3, 0xdd, cycle])
                .unwrap();
            assert!(b.open(epoch(), &va).unwrap().is_some());
            assert!(a.open(epoch(), &vb).unwrap().is_some());
            let qa = a.seal_qos_p2s(epoch(), 0, &[0x0b, 0xcc, cycle]).unwrap();
            let qb = b.seal_qos_p2s(epoch(), 0, &[0x0b, 0xdd, cycle]).unwrap();
            assert!(b.open(epoch(), &qa).unwrap().is_some());
            assert!(a.open(epoch(), &qb).unwrap().is_some());
            let ra = a.seal_rudp(epoch(), 0, &[8, 0xcc, cycle]).unwrap().unwrap();
            let rb = b.seal_rudp(epoch(), 0, &[9, 0xdd, cycle]).unwrap().unwrap();
            assert!(b.open(epoch(), &ra).unwrap().is_some());
            assert!(a.open(epoch(), &rb).unwrap().is_some());
            let ca = a.seal_probe_init(epoch(), 0).unwrap();
            let cb = b.seal_probe_init(epoch(), 0).unwrap();
            assert!(b.open(epoch(), &ca).unwrap().is_some());
            assert!(a.open(epoch(), &cb).unwrap().is_some());
        }
    }
}

#[test]
fn simulated_24h_counter_budget_wraps_cleanly_for_live96_and_live98() {
    // 1. Live96 audio over 24 h at 50 pkt/s = 4,320,000 packets (~66 full 16-bit cycles).
    // Step across every single wrap boundary without sleeping.
    let mut a = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    let mut b = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    for ch in [&mut a, &mut b] {
        ch.authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
        ch.set_allow_legacy_wrap(true);
    }
    for cycle in 0..66u32 {
        // Advance both sides cleanly to just before each 16-bit wrap boundary.
        a.next_audio = u32::from(u16::MAX - 1);
        b.next_audio = u32::from(u16::MAX - 1);
        for offset in 0..4u16 {
            let expected = 65534u16.wrapping_add(offset);
            let raw = ordinary95_single(
                0,
                expected,
                cycle.wrapping_mul(65536).wrapping_add(u32::from(offset)) * 320,
                &[(cycle & 0xff) as u8, offset as u8, 0x55],
            )
            .unwrap();
            let pa = a.seal_audio(epoch(), 0, &raw).unwrap();
            let pb = b.seal_audio(epoch(), 0, &raw).unwrap();
            let oa = b.open(epoch(), &pa).unwrap().unwrap();
            let ob = a.open(epoch(), &pb).unwrap().unwrap();
            assert_eq!(oa.sequence, expected);
            assert_eq!(ob.sequence, expected);
        }
        // Step both windows around the 16-bit circle within MAX_MODULAR_FORWARD_JUMP
        // so every cycle transitions cleanly to the next wrap boundary.
        for mid in (2_500u32..=65_000).step_by(2_500) {
            a.next_audio = mid;
            b.next_audio = mid;
            let mid_raw = ordinary95_single(
                0,
                mid as u16,
                cycle * 320 + mid,
                &[0xaa, (cycle & 0xff) as u8],
            )
            .unwrap();
            let pa = a.seal_audio(epoch(), 0, &mid_raw).unwrap();
            let pb = b.seal_audio(epoch(), 0, &mid_raw).unwrap();
            assert_eq!(b.open(epoch(), &pa).unwrap().unwrap().sequence, mid as u16);
            assert_eq!(a.open(epoch(), &pb).unwrap().unwrap().sequence, mid as u16);
        }
    }

    // 2. Live98 HD video past 65,535 + 4,096 (old rx_high_seen overflow cliff):
    // 10,000 consecutive high-sequence packets open with bounded memory and no overflow.
    let mut tx98 = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    tx98.authorize_transmit(
        epoch(),
        TransmitScope::LegacyRelayAudio { key_generation: 1 },
    )
    .unwrap();
    tx98.set_prefer_live98_tx(true);
    tx98.set_allow_legacy_wrap(true);
    tx98.next_video = u32::from(u16::MAX - 1);

    let mut rx98 = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    rx98.authorize_transmit(
        epoch(),
        TransmitScope::LegacyRelayAudio { key_generation: 1 },
    )
    .unwrap();
    rx98.set_prefer_live98_tx(true);
    rx98.set_allow_legacy_wrap(true);

    for i in 0..6_000u32 {
        let expected_seq = u32::from(u16::MAX - 1) + i;
        let pkt = tx98
            .seal_video(epoch(), 0, 1, true, &[3, (i & 0xff) as u8, 1])
            .unwrap();
        let opened = rx98.open(epoch(), &pkt).unwrap().unwrap();
        assert_eq!(opened.magic(), 0x98);
        assert_eq!(opened.sequence32(), expected_seq);
    }
    assert!(!rx98.rx_high_overflow.get(&0x21).copied().unwrap_or(false));
    assert!(
        rx98.rx_high_seen.get(&0x21).map_or(0, |s| s.len()) <= VIDEO_WINDOW as usize,
        "legacy Live98 high-sequence tracking must stay bounded by VIDEO_WINDOW"
    );
    // Outbound QoS and video on rx98 still succeed with no false overflow trap.
    assert!(rx98.seal_qos_p2s(epoch(), 0, &[0x0b, 1]).is_ok());
    assert!(rx98.seal_video(epoch(), 0, 1, true, &[3, 9, 1]).is_ok());
}

#[test]
fn seal_rudp_wrap_tracks_65535_skip_and_keeps_unit_stride_when_saturated() {
    let mut local = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    let mut peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    for ch in [&mut local, &mut peer] {
        ch.authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
        ch.set_allow_legacy_wrap(true);
    }

    // 1. Peer occupies seq 65535 on 0x50; local's next_rudp is 65535. Skipping
    // 65535 to seal 0 must set tx_wrapped_mask so tx_has_used still tracks both
    // 0 and prior cycle-0 sequences (>= first_tx_rudp).
    peer.next_rudp = u32::from(u16::MAX);
    let peer_65535 = peer.seal(epoch(), 0, 0x50, b"peer-65535").unwrap();
    assert_eq!(
        local.open(epoch(), &peer_65535).unwrap().unwrap().sequence,
        65535
    );
    local.next_rudp = u32::from(u16::MAX);
    let local_pkt = local.seal_rudp(epoch(), 0, b"ack-0").unwrap().unwrap();
    let opened = peer.open(epoch(), &local_pkt).unwrap().unwrap();
    assert_eq!(opened.sequence, 0);
    assert!(local.tx_has_used(0x50, 0));
    assert!(local.tx_has_used(0x50, u32::from(local.first_tx_rudp)));

    // 2. Peer fills >= MAX_RUDP_SEQUENCE_SKIP (64) contiguous 0x50 sequences.
    // Fallback sealing must advance by +1 per packet (not +65) so out-of-order
    // delivery still fits inside the peer's 64-packet reorder window.
    peer.next_rudp = 100;
    for i in 0..80u16 {
        let p = peer.seal(epoch(), 0, 0x50, &[0x50, i as u8]).unwrap();
        assert_eq!(local.open(epoch(), &p).unwrap().unwrap().sequence, 100 + i);
    }
    local.next_rudp = 100;
    let mut sealed = Vec::new();
    for i in 0..4u8 {
        sealed.push(local.seal_rudp(epoch(), 0, &[0xaa, i]).unwrap().unwrap());
    }
    // Deliver out of order: #1, #3, #0, #2 — all four must open with seqs 100..=103.
    let s1 = peer.open(epoch(), &sealed[1]).unwrap().unwrap().sequence;
    let s3 = peer.open(epoch(), &sealed[3]).unwrap().unwrap().sequence;
    let s0 = peer.open(epoch(), &sealed[0]).unwrap().unwrap().sequence;
    let s2 = peer.open(epoch(), &sealed[2]).unwrap().unwrap().sequence;
    assert_eq!([s0, s1, s2, s3], [100, 101, 102, 103]);
}

#[test]
fn tx_has_used_persists_across_second_wrap_cycle_and_live98_transition() {
    let mut ch = Live96::new([7; 32], 11, context(), epoch()).unwrap();
    ch.authorize_transmit(
        epoch(),
        TransmitScope::LegacyRelayAudio { key_generation: 1 },
    )
    .unwrap();
    ch.set_allow_legacy_wrap(true);
    let first = u32::from(ch.first_tx_audio);
    assert!(first > 10);
    let raw = ordinary95_single(0, 1, 320, &[1, 2, 3]).unwrap();

    // Cycle 0 wrap: 65535 -> 0 sets tx_wrapped_mask.
    ch.next_audio = u32::from(u16::MAX);
    ch.seal_audio(epoch(), 0, &raw).unwrap();
    assert!(!ch.tx_has_used(0x10, 5));

    // Cycle 1 crosses first_tx -> marks full 16-bit cycle used.
    ch.next_audio = first;
    ch.seal_audio(epoch(), 20, &raw).unwrap();
    // Wrap again into cycle 2 and advance to next_audio = 5.
    ch.next_audio = u32::from(u16::MAX);
    ch.seal_audio(epoch(), 40, &raw).unwrap();
    for i in 0..5u64 {
        ch.seal_audio(epoch(), 60 + i * 20, &raw).unwrap();
    }
    assert_eq!(ch.next_audio, 5);
    // Sequence 10 (in [own_next, first_tx)) was used in cycle 1 and must stay tracked.
    assert!(ch.tx_has_used(0x10, 10));
    assert!(ch.tx_has_used(0x10, first));
    assert!(ch.tx_has_used(0x10, u32::from(u16::MAX)));

    // Switching to Live98 TX after a Live96 wrap still tracks sequences > u16::MAX.
    ch.set_prefer_live98_tx(true);
    ch.next_audio = u32::from(u16::MAX) + 1;
    ch.seal_audio(epoch(), 200, &raw).unwrap();
    assert!(ch.tx_has_used(0x10, u32::from(u16::MAX) + 1));
    assert!(!ch.tx_has_used(0x10, u32::from(u16::MAX) + 2));
}

#[test]
fn modular_window_rejects_same_cycle_replays_and_recovers_after_long_gaps() {
    let mut peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    peer.authorize_transmit(
        epoch(),
        TransmitScope::LegacyRelayAudio { key_generation: 1 },
    )
    .unwrap();
    peer.set_allow_legacy_wrap(true);
    let mut recv = Live96::new_legacy_receive_only([7; 32], 11, context(), epoch()).unwrap();

    let seal_audio = |p: &mut Live96, seq: u16, tag: u8| -> Vec<u8> {
        p.next_audio = u32::from(seq);
        let raw = ordinary95_single(0, seq, u32::from(seq) * 320, &[tag, 1, 2]).unwrap();
        p.seal_audio(epoch(), 0, &raw).unwrap()
    };

    // 1. Replay attack from review: deliver seq 100..102 early in cycle 0,
    // advance normally up to high = 40_000, then replay old seq 100..102.
    let old_100 = seal_audio(&mut peer, 100, 1);
    let old_101 = seal_audio(&mut peer, 101, 2);
    let old_102 = seal_audio(&mut peer, 102, 2);
    assert_eq!(recv.open(epoch(), &old_100).unwrap().unwrap().sequence, 100);
    assert_eq!(recv.open(epoch(), &old_101).unwrap().unwrap().sequence, 101);
    assert_eq!(recv.open(epoch(), &old_102).unwrap().unwrap().sequence, 102);

    // 1a. Backward 3-packet replay burst in a short call (high = 500, replaying
    // 400..402 from 2 seconds earlier) must be rejected and never evict 500.
    let p400 = seal_audio(&mut peer, 400, 1);
    let p401 = seal_audio(&mut peer, 401, 1);
    let p402 = seal_audio(&mut peer, 402, 1);
    let p500 = seal_audio(&mut peer, 500, 1);
    for pkt in [&p400, &p401, &p402, &p500] {
        assert!(recv.open(epoch(), pkt).unwrap().is_some());
    }
    assert_eq!(recv.rx_highest.get(&0x10), Some(&500));
    for pkt in [&p400, &p401, &p402] {
        assert!(recv.open(epoch(), pkt).unwrap().is_none());
    }
    assert_eq!(recv.rx_highest.get(&0x10), Some(&500));
    // Replaying 500 is still deduplicated as an active-window replay.
    assert!(recv.open(epoch(), &p500).unwrap().is_none());

    for seq in (2_500u16..=40_000).step_by(2_500) {
        let pkt = seal_audio(&mut peer, seq, 3);
        assert_eq!(recv.open(epoch(), &pkt).unwrap().unwrap().sequence, seq);
    }
    assert_eq!(recv.rx_highest.get(&0x10), Some(&40_000));

    // 1b. Replaying 100 (or a short 3-packet burst 100..=102 — forward = 25_636 > 16_384,
    // which requires 64 consecutive packets) must be rejected without moving `high`;
    // real seq 40_001 opens at once.
    assert!(recv.open(epoch(), &old_100).unwrap().is_none());
    assert!(recv.open(epoch(), &old_101).unwrap().is_none());
    assert!(recv.open(epoch(), &old_102).unwrap().is_none());
    assert_eq!(recv.rx_highest.get(&0x10), Some(&40_000));
    let real_40001 = seal_audio(&mut peer, 40_001, 4);
    assert_eq!(
        recv.open(epoch(), &real_40001).unwrap().unwrap().sequence,
        40_001
    );
    assert_eq!(recv.rx_highest.get(&0x10), Some(&40_001));

    // 2. Genuine long network gap (> MAX_MODULAR_FORWARD_JUMP = 3_000) within
    // the same cycle, with a stray backward stale packet mid-resync that must
    // not abort recovery: drop 5_000 packets from 40_001 -> 45_001..45_004.
    let g1 = seal_audio(&mut peer, 45_001, 5);
    let g2 = seal_audio(&mut peer, 45_002, 6);
    let g3 = seal_audio(&mut peer, 45_003, 7);
    let g4 = seal_audio(&mut peer, 45_004, 8);
    assert!(recv.open(epoch(), &g1).unwrap().is_none());
    assert!(recv.open(epoch(), &p500).unwrap().is_none());
    assert!(recv.open(epoch(), &g2).unwrap().is_none());
    assert_eq!(recv.open(epoch(), &g3).unwrap().unwrap().sequence, 45_003);
    assert_eq!(recv.open(epoch(), &g4).unwrap().unwrap().sequence, 45_004);
    assert_eq!(recv.rx_highest.get(&0x10), Some(&45_004));
    assert_eq!(recv.rx_wrapped_mask, 0);
    // Confirm the genuine resync with a full window of subsequent packets and
    // verify the temporary rollback guard clears cleanly.
    for seq in 45_005..=45_067u16 {
        let pkt = seal_audio(&mut peer, seq, 8);
        assert_eq!(recv.open(epoch(), &pkt).unwrap().unwrap().sequence, seq);
    }
    assert!(recv.rx_resync.is_empty());

    // 2b. Tentative resync rollback: advance to 55_000, inject a 3-packet old
    // replay burst [100, 101, 102] (forward = 10_636 <= 16_384). Even though
    // 102 tentatively resyncs, the real peer's next fresh packet 55_001 snaps
    // the window straight back with zero real packets lost, and replaying 55_000
    // remains deduplicated.
    for seq in [47_500u16, 50_000, 52_500] {
        let pkt = seal_audio(&mut peer, seq, 9);
        assert_eq!(recv.open(epoch(), &pkt).unwrap().unwrap().sequence, seq);
    }
    let p55000 = seal_audio(&mut peer, 55_000, 9);
    assert_eq!(
        recv.open(epoch(), &p55000).unwrap().unwrap().sequence,
        55_000
    );
    assert!(recv.open(epoch(), &old_100).unwrap().is_none());
    assert!(recv.open(epoch(), &old_101).unwrap().is_none());
    assert_eq!(recv.open(epoch(), &old_102).unwrap().unwrap().sequence, 102);
    // Replaying 55_000 while rollback is pending is still rejected.
    assert!(recv.open(epoch(), &p55000).unwrap().is_none());
    let real_55001 = seal_audio(&mut peer, 55_001, 10);
    assert_eq!(
        recv.open(epoch(), &real_55001).unwrap().unwrap().sequence,
        55_001
    );
    assert_eq!(recv.rx_highest.get(&0x10), Some(&55_001));
    assert!(recv.open(epoch(), &p55000).unwrap().is_none());

    // 3. Genuine long network gap (> 3_000 packets) ACROSS the 65535 -> 0 wrap:
    // advance to 64_000, drop 5_000 packets across wrap -> 3_464, 3_466 (with loss), 3_467, 3_468.
    for seq in [57_500u16, 60_000, 62_500] {
        let pkt = seal_audio(&mut peer, seq, 11);
        assert_eq!(recv.open(epoch(), &pkt).unwrap().unwrap().sequence, seq);
    }
    let at_64000 = seal_audio(&mut peer, 64_000, 12);
    assert_eq!(
        recv.open(epoch(), &at_64000).unwrap().unwrap().sequence,
        64_000
    );
    let w1 = seal_audio(&mut peer, 3_464, 13);
    let w2 = seal_audio(&mut peer, 3_466, 14);
    let w3 = seal_audio(&mut peer, 3_467, 15);
    let w4 = seal_audio(&mut peer, 3_468, 16);
    assert!(recv.open(epoch(), &w1).unwrap().is_none());
    assert!(recv.open(epoch(), &w2).unwrap().is_none());
    assert_eq!(recv.open(epoch(), &w3).unwrap().unwrap().sequence, 3_467);
    assert_eq!(recv.open(epoch(), &w4).unwrap().unwrap().sequence, 3_468);
    assert_eq!(recv.rx_highest.get(&0x10), Some(&3_468));
    assert_ne!(
        recv.rx_wrapped_mask & window::family_wrap_bit(0x10).unwrap(),
        0,
        "wrap-crossing long-gap resync must record rx_wrapped_mask"
    );

    // 4. Low-rate families (0x30/0x50/0x70) do NOT resync beyond 3_000 packets,
    // so a 3-packet replay burst cannot spoof `rx_wrapped_mask` for them.
    let mut ctrl_peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    ctrl_peer
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    ctrl_peer.set_allow_legacy_wrap(true);
    let mut ctrl_rx = Live96::new_legacy_receive_only([7; 32], 11, context(), epoch()).unwrap();
    let mut q_old = Vec::new();
    for seq in 100..=102u32 {
        ctrl_peer.next_qos = seq;
        let p = ctrl_peer
            .seal_qos_p2s(epoch(), 0, &[0x0b, seq as u8])
            .unwrap();
        assert!(ctrl_rx.open(epoch(), &p).unwrap().is_some());
        q_old.push(p);
    }
    for seq in (2_500u32..=55_000).step_by(2_500) {
        ctrl_peer.next_qos = seq;
        let p = ctrl_peer.seal_qos_p2s(epoch(), 0, &[0x0b, 1]).unwrap();
        assert!(ctrl_rx.open(epoch(), &p).unwrap().is_some());
    }
    for p in &q_old {
        assert!(ctrl_rx.open(epoch(), p).unwrap().is_none());
    }
    assert_eq!(ctrl_rx.rx_highest.get(&0x30), Some(&55_000));
    assert_eq!(ctrl_rx.rx_wrapped_mask, 0);
}

#[test]
fn modular_window_recovers_after_20k_video_gap_with_rollback_guard() {
    let mut vid_peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
    vid_peer
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    vid_peer.set_allow_legacy_wrap(true);
    let mut vid_rx = Live96::new_legacy_receive_only([7; 32], 11, context(), epoch()).unwrap();
    let seal_video = |p: &mut Live96, seq: u16, tag: u8| -> Vec<u8> {
        p.next_video = u32::from(seq);
        p.seal_video(epoch(), 0, 1, true, &[0x03, tag, (seq & 0xff) as u8])
            .unwrap()
    };

    let v_start = seal_video(&mut vid_peer, 1_000, 1);
    assert_eq!(
        vid_rx.open(epoch(), &v_start).unwrap().unwrap().sequence,
        1_000
    );
    // Drop 20_000 video packets (1_000 -> 21_000): 63 forward-advancing packets
    // build the run (with a duplicate and an out-of-order swap mid-run that must
    // neither advance nor reset the candidate), and the 64th resyncs cleanly.
    let mut seqs: Vec<u16> = (21_000..21_064).collect();
    // Swap packets at indices 20 and 21 (21_021 arrives before 21_020).
    seqs.swap(20, 21);
    for (idx, seq) in seqs.into_iter().enumerate() {
        let pkt = seal_video(&mut vid_peer, seq, 2);
        assert!(vid_rx.open(epoch(), &pkt).unwrap().is_none());
        if idx == 10 {
            // Re-send an exact duplicate of seq 21_010: must neither advance nor reset.
            assert!(vid_rx.open(epoch(), &pkt).unwrap().is_none());
        }
    }
    // 21_020 arrived behind 21_021 so it did not increment `run`; one extra packet
    // (21_064) supplies the 64th distinct forward step.
    assert_eq!(vid_rx.rx_highest.get(&0x21), Some(&1_000));
    let v_64 = seal_video(&mut vid_peer, 21_064, 2);
    assert_eq!(
        vid_rx.open(epoch(), &v_64).unwrap().unwrap().sequence,
        21_064
    );
    let v_65 = seal_video(&mut vid_peer, 21_065, 2);
    assert_eq!(
        vid_rx.open(epoch(), &v_65).unwrap().unwrap().sequence,
        21_065
    );
    assert_eq!(vid_rx.rx_highest.get(&0x21), Some(&21_065));
    // Even if that 64-packet burst had been a replay, a fresh packet past 1_000
    // snaps back immediately via the rollback guard with zero real packets lost.
    let v_live = seal_video(&mut vid_peer, 1_001, 3);
    assert_eq!(
        vid_rx.open(epoch(), &v_live).unwrap().unwrap().sequence,
        1_001
    );
    assert_eq!(vid_rx.rx_highest.get(&0x21), Some(&1_001));
}

#[test]
fn short_calls_keep_strict_pre_wrap_guards_until_family_wraps() {
    let make_pair = || {
        let mut local = Live96::new([7; 32], 11, context(), epoch()).unwrap();
        let mut peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
        for ch in [&mut local, &mut peer] {
            ch.authorize_transmit(
                epoch(),
                TransmitScope::LegacyRelayAudio { key_generation: 1 },
            )
            .unwrap();
            ch.set_allow_legacy_wrap(true);
        }
        (local, peer)
    };

    // 1. Pre-wrap outbound sealing on 0x30, 0x50, and 0x70 still fails closed if
    // local tries to seal a sequence the peer already used, even with legacy wrap on.
    for kind in [0x30u8, 0x50, 0x70] {
        let (mut local, mut peer) = make_pair();
        let seq = match kind {
            0x30 => {
                local.next_qos = 50;
                peer.next_qos = 50;
                50u16
            }
            0x50 => {
                local.next_rudp = u32::from(local.first_tx_rudp);
                peer.next_rudp = u32::from(local.first_tx_rudp);
                local.first_tx_rudp
            }
            0x70 => {
                local.next_control = u32::from(local.first_tx_control);
                peer.next_control = u32::from(local.first_tx_control);
                local.first_tx_control
            }
            _ => unreachable!(),
        };
        let peer_pkt = peer.seal(epoch(), 0, kind, &[8, 3, 4]).unwrap();
        assert_eq!(
            local.open(epoch(), &peer_pkt).unwrap().unwrap().sequence,
            seq
        );
        assert_eq!(
            local
                .seal(epoch(), 0, kind, &[8, 1, 2])
                .expect_err("pre-wrap outbound reuse must fail closed")
                .downcast_ref::<LiveMediaError>(),
            Some(&LiveMediaError::CrossDirectionNonceReuse),
            "family 0x{kind:02x}"
        );
    }

    // 2. Pre-wrap `reply_to_probe` skips an occupied peer 0x70 sequence without
    // reusing it, and returns Ok(None) if all 64 skip candidates are occupied.
    {
        let (mut local, mut peer) = make_pair();
        let start = local.first_tx_control;
        peer.next_control = u32::from(start);
        let probe = peer.seal_probe_init(epoch(), 0).unwrap();
        let opened = local.open(epoch(), &probe).unwrap().unwrap();
        let reply = local
            .reply_to_probe(epoch(), 0, &opened)
            .unwrap()
            .expect("reply skips peer-used sequence to next free slot");
        assert_eq!(
            peer.open(epoch(), &reply).unwrap().unwrap().sequence,
            start + 1
        );

        // When >= 64 consecutive candidates are occupied pre-wrap, reply returns None
        // (and advances next_control past them without reusing a peer nonce).
        let next_start = local.next_control;
        peer.next_control = next_start;
        let mut last_probe = None;
        for i in 0..70u32 {
            let p = peer.seal_probe_init(epoch(), 0).unwrap();
            let opened = local.open(epoch(), &p).unwrap().unwrap();
            if i == 69 {
                last_probe = Some(opened);
            }
        }
        assert!(local
            .reply_to_probe(epoch(), 0, last_probe.as_ref().unwrap())
            .unwrap()
            .is_none());
        assert_eq!(local.next_control, next_start + 64);
        assert!(local.check(epoch()).is_ok());
    }

    // 3. Pre-wrap `seal_rudp` still returns Ok(None) when all 64 skip candidates
    // are occupied before any 0x50 wrap.
    {
        let (mut local, mut peer) = make_pair();
        let start = local.first_tx_rudp;
        peer.next_rudp = u32::from(start);
        for i in 0..80u16 {
            let p = peer.seal(epoch(), 0, 0x50, &[0x50, i as u8]).unwrap();
            assert!(local.open(epoch(), &p).unwrap().is_some());
        }
        assert!(local.seal_rudp(epoch(), 0, b"ack").unwrap().is_none());
        assert!(local.check(epoch()).is_ok());
    }

    // 3b. Pre-wrap saturated `seal_rudp` whose 64-step scan crosses 65535 -> 0
    // returns Ok(None) (no early pre-wrap reuse), advances `next_rudp` past the
    // wrap with `tx_wrapped_mask` set, and does NOT falsely set `tx_full_cycle_mask`.
    {
        let (mut local, mut peer) = make_pair();
        peer.next_rudp = 65_500;
        for i in 0..64u16 {
            let p = peer.seal(epoch(), 0, 0x50, &[0x50, i as u8]).unwrap();
            assert!(local.open(epoch(), &p).unwrap().is_some());
        }
        // Reset rx_wrapped_mask so this isolates the TX-scan-only boundary case.
        local.rx_wrapped_mask = 0;
        local.next_rudp = 65_500;
        assert!(local.seal_rudp(epoch(), 0, b"ack").unwrap().is_none());
        assert_eq!(local.next_rudp, 28);
        let bit = window::family_wrap_bit(0x50).unwrap();
        assert_ne!(local.tx_wrapped_mask & bit, 0);
        assert_eq!(local.tx_full_cycle_mask & bit, 0);
        // Untouched sequence 500 (< first_tx_rudp) must not appear used.
        assert!(!local.tx_has_used(0x50, 500));
    }

    // 4. Peer wrapping `0x30` from 65535 -> 0 (where local already used 0) sets
    // `rx_wrapped_mask` before the overlap check so the wrap packet opens cleanly.
    {
        let (mut local, mut peer) = make_pair();
        local.next_qos = 0;
        let _ = local.seal_qos_p2s(epoch(), 0, &[0x0b, 1]).unwrap();
        peer.next_qos = u32::from(u16::MAX);
        let p_65535 = peer.seal_qos_p2s(epoch(), 0, &[0x0b, 2]).unwrap();
        let p_0 = peer.seal_qos_p2s(epoch(), 0, &[0x0b, 3]).unwrap();
        assert_eq!(
            local.open(epoch(), &p_65535).unwrap().unwrap().sequence,
            65535
        );
        assert_eq!(local.open(epoch(), &p_0).unwrap().unwrap().sequence, 0);
        assert!(local.known_audio_overlaps() >= 1);
    }
}

#[test]
fn inbound_peer_climb_past_low_rate_start_counts_overlap_without_closing() {
    for kind in [0x50u8, 0x70] {
        let mut local = Live96::new([7; 32], 11, context(), epoch()).unwrap();
        let mut peer = Live96::new([7; 32], 11, swapped(context()), epoch()).unwrap();
        for ch in [&mut local, &mut peer] {
            ch.authorize_transmit(
                epoch(),
                TransmitScope::LegacyRelayAudio { key_generation: 1 },
            )
            .unwrap();
            ch.set_allow_legacy_wrap(true);
        }
        let first_tx = if kind == 0x50 {
            local.first_tx_rudp
        } else {
            local.first_tx_control
        };
        let _ = local.seal(epoch(), 0, kind, &[8, 1, 18, 2, 8, 1]).unwrap();
        for seq in (0u32..u32::from(first_tx)).step_by(500) {
            peer.next_rudp = seq;
            peer.next_control = seq;
            let p = peer.seal(epoch(), 0, kind, &[8, 2, seq as u8]).unwrap();
            assert!(local.open(epoch(), &p).unwrap().is_some());
        }
        peer.next_rudp = u32::from(first_tx);
        peer.next_control = u32::from(first_tx);
        let climbing_hit = peer.seal(epoch(), 0, kind, &[8, 9, 9]).unwrap();
        assert_eq!(
            local
                .open(epoch(), &climbing_hit)
                .unwrap()
                .unwrap()
                .sequence,
            first_tx
        );
        assert_eq!(local.known_audio_overlaps(), 1);
        assert!(local.check(epoch()).is_ok());

        // If a 0x70 peer keeps climbing past `next_control` and later sends a probe,
        // `reply_to_probe` skips peer-used sequences instead of stalling.
        if kind == 0x70 {
            let passed = peer.seal(epoch(), 0, 0x70, &[8, 9, 10]).unwrap();
            assert!(local.open(epoch(), &passed).unwrap().is_some());
            let probe = peer.seal_probe_init(epoch(), 0).unwrap();
            let opened_probe = local.open(epoch(), &probe).unwrap().unwrap();
            let reply = local
                .reply_to_probe(epoch(), 0, &opened_probe)
                .unwrap()
                .expect("probe reply skips past peer-used sequences");
            assert_eq!(
                peer.open(epoch(), &reply).unwrap().unwrap().sequence,
                first_tx + 3
            );
        }

        // Without `set_allow_legacy_wrap(true)`, the same inbound overlap still closes.
        let mut strict_legacy = Live96::new([7; 32], 11, context(), epoch()).unwrap();
        strict_legacy
            .authorize_transmit(
                epoch(),
                TransmitScope::LegacyRelayAudio { key_generation: 1 },
            )
            .unwrap();
        let _ = strict_legacy
            .seal(epoch(), 0, kind, &[8, 1, 18, 2, 8, 1])
            .unwrap();
        assert_eq!(
            strict_legacy
                .open(epoch(), &climbing_hit)
                .err()
                .expect("default legacy scope closes on inbound 0x50/0x70 overlap")
                .downcast_ref::<LiveMediaError>(),
            Some(&LiveMediaError::CrossDirectionNonceReuse)
        );
    }
}
