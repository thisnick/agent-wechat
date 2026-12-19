use super::*;
#[test]
fn aggregate_keeps_member_metadata_separate_from_single_nested_payload() {
    let bytes = [0x65, 2, 0x34, 0x12, 7, 0x78, 0x56, 9, 1, 0xaa];
    let aggregate = parse_aggregate_audio(&bytes).unwrap();
    assert_eq!(aggregate.members, [(0x1234, 7), (0x5678, 9)]);
    assert_eq!(aggregate.nested_kind, 1);
    assert_eq!(aggregate.nested_payload, [0xaa]);
    for length in 0..bytes.len() {
        assert!(parse_aggregate_audio(&bytes[..length]).is_err());
    }
    assert!(parse_aggregate_audio(&[0x65, 0, 2, 1]).is_err());
}

#[test]
fn receive_only_context_observes_protected_self_member_without_transmit_permission() {
    let mut receive = Live96::new_receive_only(
        [7; 32],
        11,
        MediaContext {
            own_member: 1,
            peer_member: 1,
            ..context()
        },
        epoch(),
    )
    .unwrap();
    let raw = ordinary95_single(0, 0, 0, &[1]).unwrap();
    let mut sending = peer();
    let packet = sending.seal_audio(epoch(), 1, &raw).unwrap();
    assert!(receive.open(epoch(), &packet).unwrap().is_some());
    assert!(receive
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 }
        )
        .is_err());
    assert!(receive.seal_audio(epoch(), 1, &raw).is_err());
}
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
fn receiver() -> Live96 {
    Live96::new([7; 32], 11, context(), epoch()).unwrap()
}
fn peer() -> Live96 {
    let mut c = context();
    std::mem::swap(&mut c.own_member, &mut c.peer_member);
    let mut sender = Live96::new([7; 32], 11, c, epoch()).unwrap();
    sender
        .authorize_transmit(
            epoch(),
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    sender
}
#[test]
fn legacy_audio_start_depends_on_the_authenticated_member() {
    let mut local = receiver();
    let mut peer_context = context();
    std::mem::swap(&mut peer_context.own_member, &mut peer_context.peer_member);
    let mut remote = Live96::new([7; 32], 11, peer_context, epoch()).unwrap();
    for channel in [&mut local, &mut remote] {
        channel
            .authorize_transmit(
                epoch(),
                TransmitScope::LegacyRelayAudio { key_generation: 1 },
            )
            .unwrap();
    }
    // Independent HMAC-SHA256 vectors for the same room and two member IDs.
    assert_eq!(local.first_tx_audio, 440);
    assert_eq!(remote.first_tx_audio, 429);
    assert_eq!(local.next_audio, 440);
    assert_eq!(remote.next_audio, 429);
}

#[test]
fn legacy_receive_reuse_filters_all_retained_variants_without_closing() {
    for kind in [0x10, 0x70] {
        let mut receive = Live96::new_legacy_receive_only([7; 32], 11, context(), epoch()).unwrap();
        let mut packets = Vec::new();
        for variant in 0..=MAX_NONCE_VARIANTS {
            let packet = peer().seal(epoch(), 0, kind, &[8, variant as u8]).unwrap();
            let opened = receive.open(epoch(), &packet).unwrap();
            assert_eq!(opened.is_some(), variant < MAX_NONCE_VARIANTS);
            packets.push(packet);
        }
        for packet in &packets {
            assert!(receive.open(epoch(), packet).unwrap().is_none());
        }
        assert_eq!(receive.rx.len(), 1);
        assert_eq!(
            receive.rx.values().next().unwrap().len(),
            MAX_NONCE_VARIANTS
        );
        let mut sending = peer();
        sending.seal(epoch(), 0, kind, &[8, 0]).unwrap();
        let next = sending.seal(epoch(), 0, kind, &[8, 1]).unwrap();
        assert!(receive.open(epoch(), &next).unwrap().is_some());
        assert!(receive
            .authorize_transmit(
                epoch(),
                TransmitScope::LegacyRelayAudio { key_generation: 1 }
            )
            .is_err());
    }
}

#[test]
fn rudp_sealing_skips_peer_sequences_and_detects_cross_direction_reuse() {
    let mut local = receiver();
    local
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    let mut remote = peer();
    assert!(local.first_tx_rudp >= 1024);
    let start = local.first_tx_rudp;

    // A peer 0x50 packet at our next sequence makes the ack skip that nonce.
    remote.next_rudp = u32::from(start);
    let peer_data = remote.seal(epoch(), 0, 0x50, &[8, 1]).unwrap();
    assert!(local.open(epoch(), &peer_data).unwrap().is_some());
    let ack = local.seal_rudp(epoch(), 0, &[8, 2]).unwrap().unwrap();
    assert_eq!(u16::from_le_bytes([ack[15], ack[16]]), start + 1);

    // Another peer packet at the sequence we skipped is not mistaken for reuse of ours.
    remote.next_rudp = u32::from(start);
    let late_variant = remote.seal(epoch(), 0, 0x50, &[8, 4]).unwrap();
    assert!(local.open(epoch(), &late_variant).unwrap().is_some());

    // A later peer 0x50 packet reusing the sequence we sent on is rejected.
    remote.next_rudp = u32::from(start) + 1;
    let reused = remote.seal(epoch(), 0, 0x50, &[8, 3]).unwrap();
    assert!(local.open(epoch(), &reused).is_err());
}

#[test]
fn legacy_relay_keeps_control_and_send_exhaustion_fences() {
    let mut local = receiver();
    local
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    let mut remote = peer();
    assert!(local.first_tx_control >= 1024);
    local.seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 2]).unwrap();
    // Force a true cross-direction nonce collision at local's control sequence.
    remote.next_control = u32::from(local.first_tx_control);
    let control = remote.seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 1]).unwrap();
    assert!(local.open(epoch(), &control).is_err());

    // LegacyRelayAudio starts 0x70 at a member-bound offset >= 1024, so an
    // initial probe never collides with an official peer starting at seq 0,
    // and two LegacyRelayAudio peers can both send initial probes and reply.
    let mut local = receiver();
    local
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    let mut official_peer = peer();
    let local_init = local.seal_probe_init(epoch(), 0).unwrap();
    let opened_by_official = official_peer.open(epoch(), &local_init).unwrap().unwrap();
    assert_eq!(opened_by_official.packed_kind, 0x70);
    assert_eq!(opened_by_official.payload(), &[8, 1, 18, 2, 8, 1]);
    let official_init = official_peer.seal_probe_init(epoch(), 0).unwrap();
    let opened_by_local = local.open(epoch(), &official_init).unwrap().unwrap();
    assert_eq!(opened_by_local.sequence, 0);
    let reply = local
        .reply_to_probe(epoch(), 0, &opened_by_local)
        .unwrap()
        .expect("reply must succeed without colliding with peer seq 0");
    let opened_reply = official_peer.open(epoch(), &reply).unwrap().unwrap();
    assert_eq!(opened_reply.payload(), &[8, 1, 18, 2, 8, 2]);

    let mut peer_a = receiver();
    peer_a
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    let mut peer_b = Live96::new(
        [7; 32],
        11,
        MediaContext {
            own_member: context().peer_member,
            peer_member: context().own_member,
            ..context()
        },
        epoch(),
    )
    .unwrap();
    peer_b
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    assert_ne!(peer_a.first_tx_control, peer_b.first_tx_control);
    let init_a = peer_a.seal_probe_init(epoch(), 0).unwrap();
    let init_b = peer_b.seal_probe_init(epoch(), 0).unwrap();
    let open_b_from_a = peer_b.open(epoch(), &init_a).unwrap().unwrap();
    let open_a_from_b = peer_a.open(epoch(), &init_b).unwrap().unwrap();
    let reply_b = peer_b
        .reply_to_probe(epoch(), 0, &open_b_from_a)
        .unwrap()
        .expect("peer_b replies to peer_a init probe");
    let reply_a = peer_a
        .reply_to_probe(epoch(), 0, &open_a_from_b)
        .unwrap()
        .expect("peer_a replies to peer_b init probe");
    assert_eq!(
        peer_a.open(epoch(), &reply_b).unwrap().unwrap().payload(),
        &[8, 1, 18, 2, 8, 2]
    );
    assert_eq!(
        peer_b.open(epoch(), &reply_a).unwrap().unwrap().payload(),
        &[8, 1, 18, 2, 8, 2]
    );

    let mut local = receiver();
    local
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    local.next_audio = u32::from(u16::MAX);
    let raw = ordinary95_pair(0, 1, 320, &[1], &[2]).unwrap();
    local.seal_audio(epoch(), 0, &raw).unwrap();
    assert!(local.seal_audio(epoch(), 0, &raw).is_err());
}

#[test]
fn original_aead_matches_independent_literal_vectors() {
    // Independent original eight-byte-nonce ChaCha/Poly1305 known answers.
    // This tests the primitive only, not a relay envelope or key lifecycle.
    let vectors = [
        (
            "43b718d5a398bf36a5f3904a469febac12f7b5b22efa1ae5cc5deb54e75f5574",
            "f06be3d7749e299c",
            "",
            "a02210edb5c4fd736d7366ae81089103",
        ),
        (
            "9456a10f0c4b0644e9524fedcc329f052c443f55df5d911f4c172e07121e3740",
            "beb908121cb81960",
            "67736a080137aef7b92f53145b6ec56622",
            "4576fc20a665cd99f668062c319677cd82a2bbd02898dbd27db411e002570cf3d5",
        ),
        (
            "4b0fdc9081934247c7e945a10ca2ef52989dad5a2477fe041a6780e06d9254ed",
            "948fb8afa967f654",
            "1169e988a0972d513ca73734aad2e21f053d292b78d3eb9d3a6486da320d3e9bc67871bb80fdceb0f18b197aa8862b69b2b83993bab8bff256ff7c87ff9a486beb",
            "ff673095b4835ccdbbd73719c1351799309fca1063534ccd3fb8a5a5b4492b282ef72fa53cb0af85ed86900773e081dcd78ae54215970a122fef411d62561ad3dd67a359f949c8d666c180287b67f297d3",
        ),
    ];
    for (key_hex, nonce_hex, plaintext_hex, expected_hex) in vectors {
        let key = hex::decode(key_hex).unwrap().try_into().unwrap();
        let nonce = hex::decode(nonce_hex).unwrap().try_into().unwrap();
        let plaintext = hex::decode(plaintext_hex).unwrap();
        let expected = hex::decode(expected_hex).unwrap();
        assert_eq!(seal_original(&key, nonce, &plaintext).unwrap(), expected);
        assert_eq!(&*open_original(&key, nonce, &expected).unwrap(), &plaintext);
    }
}
#[test]
fn literal_primary_layout_and_extent() {
    let single = ordinary95_single(3, 1, 320, &[1, 2]).unwrap();
    assert_eq!(
        single,
        [1, 3, 0, 0, 0x95, 0x74, 0, 1, 0, 0, 1, 64, 1, 2, 0, 1, 2]
    );
    assert_eq!(
        parse_ordinary95(&single).unwrap().primaries,
        vec![&[1, 2][..]]
    );
    let raw = ordinary95_pair(3, 1, 320, &[1, 2], &[3]).unwrap();
    assert_eq!(
        &raw[..17],
        &[1, 3, 0, 0, 0x95, 0x74, 0, 1, 0, 0, 1, 64, 2, 2, 0, 1, 0]
    );
    let decoded = parse_ordinary95(&raw).unwrap();
    assert_eq!(decoded.primaries, vec![&[1, 2][..], &[3][..]]);
    let mut trailing = raw;
    trailing.push(0);
    assert!(parse_ordinary95(&trailing).is_err());
}
#[test]
fn unauthorized_sender_fails_and_authenticated_receiver_rejects_replay() {
    let raw = ordinary95_pair(0, 1, 320, &[1], &[2]).unwrap();
    let mut receiver = receiver();
    assert!(receiver.seal_audio(epoch(), 0, &raw).is_err());
    let mut peer = peer();
    let packet = peer.seal_audio(epoch(), 0, &raw).unwrap();
    assert_eq!(&packet[..2], &[0x96, 19]);
    let clear = receiver.open(epoch(), &packet).unwrap().unwrap();
    assert_eq!(clear.payload(), raw);
    assert!(receiver.open(epoch(), &packet).unwrap().is_none());
    let mut corrupt = packet;
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(receiver.open(epoch(), &corrupt).is_err());
}
#[test]
fn strict_scope_rejects_overlap_and_isolated_scope_expires() {
    let raw = ordinary95_pair(0, 1, 320, &[1], &[2]).unwrap();
    let mut peer = peer();
    let packet = peer.seal_audio(epoch(), 0, &raw).unwrap();
    let mut receiver = receiver();
    receiver.open(epoch(), &packet).unwrap();
    receiver
        .authorize_transmit(
            epoch(),
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    assert!(receiver.seal_audio(epoch(), 0, &raw).is_err());
    // The same collision fails closed when local transmission happens first.
    let mut sender_first = self::receiver();
    sender_first
        .authorize_transmit(
            epoch(),
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    sender_first.seal_audio(epoch(), 0, &raw).unwrap();
    assert!(sender_first.open(epoch(), &packet).is_err());
    assert!(sender_first.seal_audio(epoch(), 1, &raw).is_err());
    let mut diagnostic = self::receiver();
    diagnostic
        .authorize_transmit(
            epoch(),
            TransmitScope::IsolatedCompatibilityTest {
                intent_id: [1; 32],
                deadline_ms: 100,
                allow_known_audio_overlap: true,
            },
        )
        .unwrap();
    diagnostic.open(epoch(), &packet).unwrap();
    assert!(diagnostic.seal_audio(epoch(), 1, &raw).is_ok());
    assert_eq!(diagnostic.known_audio_overlaps(), 1);
    assert!(diagnostic.seal_audio(epoch(), 100, &raw).is_err());
}
#[test]
fn authenticated_controls_preserve_nonce_fence_and_ignore_unhandled_messages() {
    let mut other_peer = peer();
    let other = other_peer.seal(epoch(), 0, 0x70, &[8, 7]).unwrap();
    let mut other_receiver = receiver();
    let opened = other_receiver.open(epoch(), &other).unwrap().unwrap();
    assert!(other_receiver
        .reply_to_probe(epoch(), 0, &opened)
        .unwrap()
        .is_none());
    assert!(other_receiver.check(epoch()).is_ok());

    let mut peer = peer();
    let request = peer.seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 1]).unwrap();
    let mut receiver = receiver();
    let opened = receiver.open(epoch(), &request).unwrap().unwrap();
    receiver
        .authorize_transmit(
            epoch(),
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    assert!(receiver
        .reply_to_probe(epoch(), 0, &opened)
        .unwrap()
        .is_none());
    assert!(receiver.check(epoch()).is_ok());
    // Omitting a reply does not disable the underlying reuse fence.
    assert!(receiver
        .seal(epoch(), 0, 0x70, &[8, 1, 18, 2, 8, 2])
        .is_err());
}

#[test]
fn live98_arq_packets_use_their_own_counter_without_touching_the_video_ledger() {
    let mut sender = peer();
    let mut recv = receiver();
    // A normal video packet at sequence 0.
    let video = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[9, 0, 8, 3])
        .unwrap();
    assert!(recv.open(epoch(), &video).unwrap().is_some());

    // A retransmission (extension byte 4) and a NACK (extension byte 2) whose bytes
    // 15..18 carry the sender's separate ARQ counter, here also 0. Reusing that value
    // must not register as a nonce conflict, which would close the receiver.
    sender.next_video = 0;
    let retransmit = sender
        .seal_inner(epoch(), 0, 0x21, 4, true, &[0x67, 9, 0, 8, 3])
        .unwrap();
    let opened = recv.open(epoch(), &retransmit).unwrap().unwrap();
    assert_eq!(opened.extension_byte(), 4);
    assert_eq!(opened.payload(), &[0x67, 9, 0, 8, 3]);
    // The same retransmission delivered twice is dropped as a duplicate.
    assert!(recv.open(epoch(), &retransmit).unwrap().is_none());

    // The NACK as sent on the wire (kind 0x61) and as relay-rewritten (0x21).
    for (seq, wire_kind) in [(0u32, 0x61u8), (1, 0x21)] {
        sender.next_video = seq;
        let mut nack = sender
            .seal_inner(
                epoch(),
                0,
                0x61,
                2,
                true,
                &[0x06, 1, 8, 0, 8, 0, 0, 1, 0, 1, 0, 2],
            )
            .unwrap();
        nack[14] = wire_kind;
        let opened = recv.open(epoch(), &nack).unwrap().unwrap();
        assert_eq!(opened.payload()[0], 0x06);
        let mut flipped = nack;
        flipped[14] = if wire_kind == 0x61 { 0x21 } else { 0x61 };
        assert!(recv.open(epoch(), &flipped).unwrap().is_none());
    }

    // Relabelling an already-accepted video packet with extension byte 4 (unauthenticated)
    // falls through to the main video ledger and is suppressed as a replay rather than
    // entering the ARQ ledger.
    let mut video_as_ext4 = video.clone();
    video_as_ext4[19] = 4;
    assert!(recv.open(epoch(), &video_as_ext4).unwrap().is_none());

    // A fresh non-`0x67` packet with extension byte 4 opens through the normal video
    // sequence ledger rather than bypassing it or being rejected on the extension byte.
    sender.next_video = 1;
    let ext4_normal = sender
        .seal_inner(epoch(), 0, 0x21, 4, true, &[0x66, 1, 8, 0, 0, 8])
        .unwrap();
    let opened_ext4 = recv.open(epoch(), &ext4_normal).unwrap().unwrap();
    assert_eq!(opened_ext4.extension_byte(), 4);
    assert_eq!(opened_ext4.payload(), &[0x66, 1, 8, 0, 0, 8]);

    // Non-ARQ extension bytes (e.g. 3) open through the normal video replay ledger
    // rather than bypassing it, so replaying with a different extension byte is still dropped.
    let ext3 = sender
        .seal_inner(epoch(), 0, 0x21, 3, true, &[9, 0, 8, 3])
        .unwrap();
    let opened_ext3 = recv.open(epoch(), &ext3).unwrap().unwrap();
    assert_eq!(opened_ext3.extension_byte(), 3);
    let mut ext3_relabelled = ext3;
    ext3_relabelled[19] = 1;
    assert!(recv.open(epoch(), &ext3_relabelled).unwrap().is_none());
    let next_video = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[9, 0, 8, 4])
        .unwrap();
    assert!(recv.open(epoch(), &next_video).unwrap().is_some());

    // A conflicting non-`0x67` payload reusing sequence 0 with extension byte 4 hits the
    // main sequence ledger and closes a strict receiver with NonceConflict.
    sender.next_video = 0;
    let conflicting_ext4 = sender
        .seal_inner(epoch(), 0, 0x21, 4, true, &[0x66, 1, 8, 0, 0, 8])
        .unwrap();
    assert_eq!(
        recv.open(epoch(), &conflicting_ext4)
            .err()
            .expect("conflicting sequence 0 closes strict receiver")
            .downcast_ref::<LiveMediaError>(),
        Some(&LiveMediaError::NonceConflict)
    );
}

#[test]
fn video_rtcp_tx_mask_relay_rewrite_and_live98_roundtrip() {
    let mut sender = peer();
    let video_pkt = sender
        .seal_video(epoch(), 0, 1, true, &[15, 1, 0, 3])
        .unwrap();
    assert_eq!(video_pkt[14], 0x21);
    assert_eq!(video_pkt[17], 1);
    let mut rtcp_pkt = sender
        .seal_video_rtcp(epoch(), 0, 1, &[0x66, 1, 8, 0, 0, 8])
        .unwrap();
    assert_eq!(rtcp_pkt[14], 0x61);
    assert_eq!(rtcp_pkt[17], 0);
    // Relay rewrites 0x61 -> 0x21 (0x61 & 0x2f) before delivery.
    rtcp_pkt[14] &= 0x2f;

    let mut recv = receiver();
    let opened_video = recv.open(epoch(), &video_pkt).unwrap().unwrap();
    assert_eq!(opened_video.packed_kind, 0x21);
    assert_eq!(opened_video.extension_byte(), 1);
    assert_eq!(opened_video.payload(), &[15, 1, 0, 3]);

    let opened_rtcp = recv.open(epoch(), &rtcp_pkt).unwrap().unwrap();
    assert_eq!(opened_rtcp.packed_kind, 0x21);
    assert_eq!(opened_rtcp.extension_byte(), 0);
    assert_eq!(opened_rtcp.payload(), &[0x66, 1, 8, 0, 0, 8]);
    // Shared slot-12 counter advances monotonically across video and RTCP.
    assert_eq!(opened_rtcp.sequence32(), opened_video.sequence32() + 1);

    // Video NACK matches the active room envelope: Live96 (0x96, ext_byte=0) by default.
    let mut nack96_pkt = sender
        .seal_video_nack(epoch(), 0, 1, &[0x06, 0, 8, 1, 8, 0, 1, 1])
        .unwrap();
    assert_eq!(&nack96_pkt[..2], &[0x96, 19]);
    assert_eq!(nack96_pkt[14], 0x61);
    assert_eq!(nack96_pkt[17], 0);
    nack96_pkt[14] &= 0x2f;
    let opened_nack96 = recv.open(epoch(), &nack96_pkt).unwrap().unwrap();
    assert_eq!(opened_nack96.magic(), 0x96);
    assert_eq!(opened_nack96.packed_kind, 0x21);
    assert_eq!(opened_nack96.extension_byte(), 0);
    assert_eq!(opened_nack96.payload(), &[0x06, 0, 8, 1, 8, 0, 1, 1]);
    assert_eq!(opened_nack96.sequence32(), opened_rtcp.sequence32() + 1);

    // Live98 (0x98, 21-byte header) with seq32 >= 65536, advancing monotonic next_audio.
    let raw_audio = ordinary95_single(0, 1, 320, &[1, 2, 3]).unwrap();
    sender.set_prefer_live98_tx(true);
    // When Live98 TX is enabled, video NACK uses Live98 (0x98, ext_byte=2).
    let mut nack98_pkt = sender
        .seal_video_nack(epoch(), 0, 1, &[0x06, 1, 8, 1, 8, 0, 1, 2])
        .unwrap();
    assert_eq!(&nack98_pkt[..2], &[0x98, 21]);
    assert_eq!(nack98_pkt[14], 0x61);
    assert_eq!(nack98_pkt[19], 2);
    // Verify unmasked 0x61 (ext_byte=2) is accepted directly on receive, while an
    // unsupported packet family (0x81) is still rejected without closing the channel.
    let mut bad_family = nack98_pkt.clone();
    bad_family[14] = 0x81;
    assert_eq!(
        recv.open(epoch(), &bad_family)
            .err()
            .expect("unsupported family fails")
            .downcast_ref::<LiveMediaError>(),
        Some(&LiveMediaError::UnsupportedFamilyOrExtension)
    );
    let direct_nack98 = sender
        .seal_video_nack(epoch(), 0, 1, &[0x06, 1, 8, 1, 8, 0, 1, 3])
        .unwrap();
    let opened_direct_nack98 = recv.open(epoch(), &direct_nack98).unwrap().unwrap();
    assert_eq!(opened_direct_nack98.packed_kind, 0x61);
    assert_eq!(opened_direct_nack98.extension_byte(), 2);
    assert_eq!(opened_direct_nack98.payload(), &[0x06, 1, 8, 1, 8, 0, 1, 3]);
    nack98_pkt[14] &= 0x2f;
    let opened_nack98 = recv.open(epoch(), &nack98_pkt).unwrap().unwrap();
    assert_eq!(opened_nack98.magic(), 0x98);
    assert_eq!(opened_nack98.packed_kind, 0x21);
    assert_eq!(opened_nack98.extension_byte(), 2);
    assert_eq!(opened_nack98.payload(), &[0x06, 1, 8, 1, 8, 0, 1, 2]);
    assert_eq!(opened_nack98.sequence32(), opened_nack96.sequence32() + 1);
    sender.next_audio = 0x0001_0005;
    let live98 = sender.seal_audio(epoch(), 0, &raw_audio).unwrap();
    assert_eq!(&live98[..2], &[0x98, 21]);
    assert_eq!(unverified_live_member(&live98).unwrap(), (0x98, 1));
    let opened98 = recv.open(epoch(), &live98).unwrap().unwrap();
    assert_eq!(opened98.magic(), 0x98);
    assert_eq!(opened98.sequence32(), 0x0001_0005);
    assert_eq!(opened98.payload(), raw_audio);

    // Live98 video packet with extension_byte == 2 opens cleanly.
    let ext2_pkt = sender
        .seal_inner(epoch(), 0, 0x21, 2, true, &[9, 0, 8, 3])
        .unwrap();
    let opened_ext2 = recv.open(epoch(), &ext2_pkt).unwrap().unwrap();
    assert_eq!(opened_ext2.magic(), 0x98);
    assert_eq!(opened_ext2.packed_kind, 0x21);
    assert_eq!(opened_ext2.extension_byte(), 2);
    assert_eq!(opened_ext2.payload(), &[9, 0, 8, 3]);

    // Initial 0x70 probe roundtrips and elicits the expected reply shape.
    let init_probe = sender.seal_probe_init(epoch(), 0).unwrap();
    let opened_probe = recv.open(epoch(), &init_probe).unwrap().unwrap();
    assert_eq!(opened_probe.packed_kind, 0x70);
    assert_eq!(opened_probe.payload(), &[8, 1, 18, 2, 8, 1]);

    // VerifiedGeneration fails closed if TX tries to reuse a high Live98 RX sequence.
    recv.authorize_transmit(
        epoch(),
        TransmitScope::VerifiedGeneration { key_generation: 1 },
    )
    .unwrap();
    recv.set_prefer_live98_tx(true);
    recv.next_audio = 0x0001_0005;
    assert!(recv.seal_audio(epoch(), 0, &raw_audio).is_err());
}

#[test]
fn live98_variable_header_and_audio_extension_open_independent_vector() {
    // Assemble a raw Live98 (`0x98`) packet whose ciphertext+tag comes directly from the
    // independent original 8-byte-nonce ChaCha20-Poly1305 known-answer vector #2
    // (not produced by `Live96::seal_*`), with a 25-byte cleartext header (4 extension bytes
    // after the 21-byte fixed header), `kind = 0x10` (audio), and non-zero `ext_byte = 2`.
    let key: [u8; 32] =
        hex::decode("9456a10f0c4b0644e9524fedcc329f052c443f55df5d911f4c172e07121e3740")
            .unwrap()
            .try_into()
            .unwrap();
    let vector_nonce =
        u64::from_le_bytes(hex::decode("beb908121cb81960").unwrap().try_into().unwrap());
    let kind = 0x10u8;
    let seq32 = 0x0001_0005u32;
    let nonce_base = vector_nonce
        .wrapping_sub(u64::from(kind) << 32)
        .wrapping_sub(u64::from(seq32));
    // First 2 plaintext bytes of vector #2 are `[0x67, 0x73]` (protected peer member `0x7367`).
    let peer_member = u16::from_le_bytes([0x67, 0x73]);
    let expected_payload = hex::decode("6a080137aef7b92f53145b6ec56622").unwrap();
    let ciphertext_and_tag =
        hex::decode("4576fc20a665cd99f668062c319677cd82a2bbd02898dbd27db411e002570cf3d5").unwrap();

    let mut packet = Vec::new();
    packet.extend([0x98, 25]); // magic=0x98, hdr_len=25 (21 fixed + 4 extra header bytes)
    packet.extend(9u64.to_le_bytes()); // room_id
    packet.extend(peer_member.to_le_bytes()); // clear member
    packet.extend(7u16.to_le_bytes()); // clear_sequence
    packet.push(kind); // 0x10 audio
    packet.extend(seq32.to_le_bytes()); // 32-bit sequence
    packet.extend([2, 0]); // ext_byte=2, connection_id=0
    packet.extend([0xde, 0xad, 0xbe, 0xef]); // 4 extra cleartext header bytes
    packet.extend(&ciphertext_and_tag);

    assert_eq!(
        unverified_live_member(&packet).unwrap(),
        (0x98, peer_member)
    );

    let mut recv = Live96::new(
        key,
        nonce_base,
        MediaContext {
            room_id: 9,
            own_member: 1,
            peer_member,
            connection_id: 0,
        },
        epoch(),
    )
    .unwrap();
    let opened = recv.open(epoch(), &packet).unwrap().unwrap();
    assert_eq!(opened.magic(), 0x98);
    assert_eq!(opened.packed_kind, 0x10);
    assert_eq!(opened.sequence32(), seq32);
    assert_eq!(opened.extension_byte(), 2);
    assert_eq!(opened.payload(), expected_payload);

    // Replaying the same ciphertext with different cleartext header length or extension byte
    // must still be suppressed as a duplicate.
    let mut padded_replay = packet[..21].to_vec();
    padded_replay[1] = 29;
    padded_replay[19] = 0;
    padded_replay.extend([0u8; 8]);
    padded_replay.extend(&ciphertext_and_tag);
    assert!(recv.open(epoch(), &padded_replay).unwrap().is_none());
}

#[test]
fn variable_header_length_and_extension_bytes_enforce_bounds_and_families() {
    let mut sender = peer();
    let mut recv = receiver();

    // Live96 (`0x96`) with extra cleartext header bytes (`hdr_len = 23`) opens cleanly.
    let raw_audio = ordinary95_single(0, 1, 320, &[1, 2, 3]).unwrap();
    let base96 = sender.seal_audio(epoch(), 0, &raw_audio).unwrap();
    let mut extended96 = base96[..19].to_vec();
    extended96[1] = 23;
    extended96.extend([0x11, 0x22, 0x33, 0x44]);
    extended96.extend(&base96[19..]);
    assert_eq!(unverified_live_member(&extended96).unwrap(), (0x96, 1));
    let opened96 = recv.open(epoch(), &extended96).unwrap().unwrap();
    assert_eq!(opened96.magic(), 0x96);
    assert_eq!(opened96.payload(), raw_audio);

    // Non-zero extension bytes open across all single-stream families (`0x10`, `0x30`, `0x50`, `0x70`)
    // on both `Live96` (`0x96`) and `Live98` (`0x98`).
    for use_live98 in [false, true] {
        for (kind, ext) in [(0x10u8, 1u8), (0x30, 2), (0x50, 3), (0x70, 5)] {
            let pkt = sender
                .seal_inner(epoch(), 0, kind, ext, use_live98, &[8, 1, 2, 3])
                .unwrap();
            let opened = recv.open(epoch(), &pkt).unwrap().unwrap();
            assert_eq!(opened.magic(), if use_live98 { 0x98 } else { 0x96 });
            assert_eq!(opened.packed_kind, kind);
            assert_eq!(opened.extension_byte(), ext);
            assert_eq!(opened.payload(), &[8, 1, 2, 3]);
        }
    }

    // Live98 ARQ retransmit (`ext = 4`, `0x67`) and NACK (`ext = 2`, `0x06`) with extended
    // cleartext headers (`hdr_len = 25`) open and deduplicate cleanly through `rx_arq`.
    for (kind, ext, body) in [
        (0x21u8, 4u8, &[0x67u8, 9, 0, 8, 3][..]),
        (0x61u8, 2u8, &[0x06u8, 1, 8, 0, 8][..]),
    ] {
        let base = sender
            .seal_inner(epoch(), 0, kind, ext, true, body)
            .unwrap();
        let mut ext_arq = base[..21].to_vec();
        ext_arq[1] = 25;
        ext_arq.extend([0xaa, 0xbb, 0xcc, 0xdd]);
        ext_arq.extend(&base[21..]);
        let opened = recv.open(epoch(), &ext_arq).unwrap().unwrap();
        assert_eq!(opened.extension_byte(), ext);
        assert_eq!(opened.payload(), body);
        assert!(recv.open(epoch(), &ext_arq).unwrap().is_none());
    }

    // Unsupported families and non-zero low nibbles on single-stream families stay rejected.
    let sample = sender
        .seal_inner(epoch(), 0, 0x10, 1, true, &[8, 1, 2, 3])
        .unwrap();
    for bad_kind in [0x00u8, 0x11, 0x31, 0x51, 0x71, 0x80, 0xf0] {
        let mut bad = sample.clone();
        bad[14] = bad_kind;
        assert_eq!(
            recv.open(epoch(), &bad)
                .err()
                .expect("unsupported kind fails")
                .downcast_ref::<LiveMediaError>(),
            Some(&LiveMediaError::UnsupportedFamilyOrExtension),
            "kind 0x{bad_kind:02x}"
        );
    }

    // Header lengths below the minimum, longer than the packet, or ciphertext extents outside
    // 19..=1500 fail shape check; max `u8::MAX` header length with minimal ciphertext passes.
    for (magic, min_hdr) in [(0x96u8, 19u8), (0x98, 21)] {
        let mut short_hdr = vec![0u8; usize::from(min_hdr) + 19];
        short_hdr[0] = magic;
        short_hdr[1] = min_hdr - 1;
        assert!(unverified_live_member(&short_hdr).is_err());

        let mut hdr_exceeds_pkt = vec![0u8; 40];
        hdr_exceeds_pkt[0] = magic;
        hdr_exceeds_pkt[1] = u8::MAX;
        assert!(unverified_live_member(&hdr_exceeds_pkt).is_err());

        let mut max_hdr_min_cipher = vec![0u8; usize::from(u8::MAX) + 19];
        max_hdr_min_cipher[0] = magic;
        max_hdr_min_cipher[1] = u8::MAX;
        assert!(unverified_live_member(&max_hdr_min_cipher).is_ok());

        let mut short_cipher = vec![0u8; usize::from(min_hdr) + 4 + 18];
        short_cipher[0] = magic;
        short_cipher[1] = min_hdr + 4;
        assert!(unverified_live_member(&short_cipher).is_err());

        let mut exact_min = vec![0u8; usize::from(min_hdr) + 4 + 19];
        exact_min[0] = magic;
        exact_min[1] = min_hdr + 4;
        assert!(unverified_live_member(&exact_min).is_ok());

        let mut exact_max = vec![0u8; usize::from(min_hdr) + 4 + 1500];
        exact_max[0] = magic;
        exact_max[1] = min_hdr + 4;
        assert!(unverified_live_member(&exact_max).is_ok());

        let mut over_max = vec![0u8; usize::from(min_hdr) + 4 + 1501];
        over_max[0] = magic;
        over_max[1] = min_hdr + 4;
        assert!(unverified_live_member(&over_max).is_err());
    }
}

/// Convert a standard 21-byte `Live98` datagram with `seq32 <= u16::MAX` into an
/// equivalent 19-byte `Live96` datagram carrying the exact same ciphertext and tag.
fn rewrite_live98_as_live96(packet: &[u8], kind: u8, ext_byte: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len() - 2);
    out.extend([0x96, HEADER as u8]);
    out.extend_from_slice(&packet[2..14]);
    out.push(kind);
    out.extend_from_slice(&packet[15..17]);
    out.extend([ext_byte, packet[20]]);
    out.extend_from_slice(&packet[21..]);
    out
}

/// Convert a standard 19-byte `Live96` datagram into an equivalent 21-byte `Live98`
/// datagram carrying the exact same zero-extended sequence, ciphertext and tag.
fn rewrite_live96_as_live98(packet: &[u8], kind: u8, ext_byte: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len() + 2);
    out.extend([0x98, HEADER_LIVE98 as u8]);
    out.extend_from_slice(&packet[2..14]);
    out.push(kind);
    out.extend_from_slice(&packet[15..17]);
    out.extend([0, 0]);
    out.extend([ext_byte, packet[18]]);
    out.extend_from_slice(&packet[19..]);
    out
}

#[test]
fn live98_arq_dedup_keys_on_nonce_kind_and_cross_checks_main_ledger() {
    let mut sender = peer();

    // 1. Strict receiver with a colliding normal video packet at sequence 0:
    // mutating unauthenticated cleartext bytes on an accepted ARQ packet must be
    // suppressed as a duplicate instead of crossing into `self.rx` and closing
    // the channel with `NonceConflict`.
    let mut strict = receiver();
    let video0 = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[9, 0, 8, 3])
        .unwrap();
    assert!(strict.open(epoch(), &video0).unwrap().is_some());

    sender.next_video = 0;
    let arq_retransmit = sender
        .seal_inner(epoch(), 0, 0x21, 4, true, &[0x67, 9, 0, 8, 3])
        .unwrap();
    assert!(strict.open(epoch(), &arq_retransmit).unwrap().is_some());

    // Mutate `ext_byte`, wire `kind`, and envelope `magic` on the accepted `0x67`.
    for mutated_ext in [0u8, 1, 2, 3] {
        let mut mutated = arq_retransmit.clone();
        mutated[19] = mutated_ext;
        assert!(strict.open(epoch(), &mutated).unwrap().is_none());
    }
    let mut retransmit_as_61 = arq_retransmit.clone();
    retransmit_as_61[14] = 0x61;
    assert!(strict.open(epoch(), &retransmit_as_61).unwrap().is_none());
    let retransmit_as_live96 = rewrite_live98_as_live96(&arq_retransmit, 0x21, 1);
    assert!(strict
        .open(epoch(), &retransmit_as_live96)
        .unwrap()
        .is_none());

    // Accept a Live98 `0x06` NACK as `0x61` at the same sequence 0, then verify
    // rewriting `0x61 -> 0x21`, stripping `ext_byte`, or downgrading to `Live96`
    // all suppress as duplicates without triggering `NonceConflict`.
    sender.next_video = 0;
    let nack0 = sender
        .seal_inner(
            epoch(),
            0,
            0x61,
            2,
            true,
            &[0x06, 1, 8, 0, 8, 0, 0, 1, 0, 1, 0, 2],
        )
        .unwrap();
    assert!(strict.open(epoch(), &nack0).unwrap().is_some());
    let mut nack0_as_21 = nack0.clone();
    nack0_as_21[14] = 0x21;
    assert!(strict.open(epoch(), &nack0_as_21).unwrap().is_none());
    let mut nack0_ext0 = nack0.clone();
    nack0_ext0[19] = 0;
    assert!(strict.open(epoch(), &nack0_ext0).unwrap().is_none());
    let nack0_as_live96 = rewrite_live98_as_live96(&nack0, 0x21, 0);
    assert!(strict.open(epoch(), &nack0_as_live96).unwrap().is_none());

    // And the symmetric NACK direction (`0x21 -> 0x61`).
    sender.next_video = 1;
    let mut nack1 = sender
        .seal_inner(
            epoch(),
            0,
            0x61,
            2,
            true,
            &[0x06, 1, 8, 0, 8, 0, 0, 1, 0, 2, 0, 3],
        )
        .unwrap();
    nack1[14] = 0x21;
    assert!(strict.open(epoch(), &nack1).unwrap().is_some());
    nack1[14] = 0x61;
    assert!(strict.open(epoch(), &nack1).unwrap().is_none());

    // Strict channel must still be healthy and accept the next video packet.
    sender.next_video = 1;
    let video1 = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[9, 0, 8, 4])
        .unwrap();
    assert!(strict.open(epoch(), &video1).unwrap().is_some());

    // 2. Reverse direction (`self.rx` -> `rx_arq`): packets accepted into the main
    // ledger must not replay when relabelled as Live98 ARQ packets.
    sender.next_video = 5;
    let live96_nack = sender
        .seal_inner(
            epoch(),
            0,
            0x21,
            0,
            false,
            &[0x06, 1, 8, 0, 8, 0, 0, 1, 0, 5, 0, 6],
        )
        .unwrap();
    assert!(strict.open(epoch(), &live96_nack).unwrap().is_some());
    let live96_nack_as_arq = rewrite_live96_as_live98(&live96_nack, 0x61, 2);
    assert!(strict.open(epoch(), &live96_nack_as_arq).unwrap().is_none());

    sender.next_video = 6;
    let normal_0x67 = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[0x67, 9, 0, 8, 6])
        .unwrap();
    assert!(strict.open(epoch(), &normal_0x67).unwrap().is_some());
    let mut normal_0x67_as_arq = normal_0x67;
    normal_0x67_as_arq[19] = 4;
    assert!(strict.open(epoch(), &normal_0x67_as_arq).unwrap().is_none());

    sender.next_video = 0x0001_0000;
    let high_video = sender
        .seal_inner(epoch(), 0, 0x21, 1, true, &[9, 0, 8, 7])
        .unwrap();
    assert!(strict.open(epoch(), &high_video).unwrap().is_some());
    // Even after `high_video` evicts sequences 5 and 6 from `self.rx`, relabelling
    // the previously accepted main-ledger `0x06`/`0x67` packets as Live98 ARQ must
    // still be suppressed via `rx_arq`.
    assert!(!strict.rx.contains_key(&strict.nonce32(0x21, 5)));
    assert!(!strict.rx.contains_key(&strict.nonce32(0x21, 6)));
    assert!(strict.open(epoch(), &live96_nack_as_arq).unwrap().is_none());
    assert!(strict.open(epoch(), &normal_0x67_as_arq).unwrap().is_none());

    strict.rx_high_overflow.insert(0x21, true);
    assert!(!strict.rx_arq.is_empty());
    assert!(!strict.rx_high_seen.is_empty());
    assert!(!strict.rx_high_overflow.is_empty());

    strict.close();
    assert!(strict.rx_arq.is_empty());
    assert!(strict.rx_high_seen.is_empty());
    assert!(strict.rx_high_overflow.is_empty());

    // 3. Permissive (`LegacyRelayAudio`) receiver: mutating `ext_byte`, `magic`, or
    // `kind` on accepted ARQ packets must not replay across `self.rx` or inflate
    // `received_nonce_reuses`, whether or not `self.rx` already holds that sequence.
    let mut legacy = receiver();
    legacy
        .authorize_transmit(
            epoch(),
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    assert!(legacy.open(epoch(), &video0).unwrap().is_some());
    assert!(legacy.open(epoch(), &arq_retransmit).unwrap().is_some());
    let mut legacy_mutated = arq_retransmit.clone();
    legacy_mutated[19] = 0;
    assert!(legacy.open(epoch(), &legacy_mutated).unwrap().is_none());
    assert!(legacy.received_nonce_reuses().is_empty());

    // No colliding video packet at sequence 10 either: mutating `ext_byte` must not
    // replay once through `self.rx` or add an entry to `self.rx`.
    sender.next_video = 10;
    let arq10 = sender
        .seal_inner(epoch(), 0, 0x21, 4, true, &[0x67, 9, 0, 8, 10])
        .unwrap();
    assert!(legacy.open(epoch(), &arq10).unwrap().is_some());
    let mut arq10_ext1 = arq10;
    arq10_ext1[19] = 1;
    assert!(legacy.open(epoch(), &arq10_ext1).unwrap().is_none());
    assert!(!legacy.rx.contains_key(&legacy.nonce32(0x21, 10)));
    assert!(legacy.open(epoch(), &nack0).unwrap().is_some());
    assert!(legacy.open(epoch(), &nack0_as_21).unwrap().is_none());
    assert!(legacy.open(epoch(), &nack0_ext0).unwrap().is_none());
    assert!(legacy.received_nonce_reuses().is_empty());
}
