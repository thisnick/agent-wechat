//! Bidirectional wrap tests for encrypted legacy mobile relay variants (`0x75` and `0x97`).

use super::*;

#[test]
fn encrypted_mobile_variants_v75_and_v97_carry_audio_bidirectionally_across_wrap() {
    let key = [0x42u8; 32];
    let room_key = 0x1122_3344_5566_7788u64;
    let room_id = 0x1122_3344u64;

    for envelope in [LegacyEnvelopeKind::V75, LegacyEnvelopeKind::V97] {
        let mut peer_a =
            LegacyRelayCipher::new(Some(key), room_key, room_id, 0, 1, envelope).unwrap();
        let mut peer_b =
            LegacyRelayCipher::new(Some(key), room_key, room_id, 1, 2, envelope).unwrap();
        peer_a.set_allow_sequence_wrap(true);
        peer_b.set_allow_sequence_wrap(true);

        let type_offset = match envelope {
            LegacyEnvelopeKind::V97 => 14,
            LegacyEnvelopeKind::V75 => 12,
            LegacyEnvelopeKind::LegacyXor => unreachable!(),
        };

        for codec in [LegacyAudioCodec::Silk, LegacyAudioCodec::Opus] {
            for cycle in 0..3u8 {
                peer_a.next_sn = u16::MAX - 2;
                peer_b.next_sn = u16::MAX - 2;
                peer_a.next_seq_by_type[usize::from(LEGACY_DATA_TYPE_AUDIO)] =
                    u32::from(u16::MAX - 1);
                peer_b.next_seq_by_type[usize::from(LEGACY_DATA_TYPE_AUDIO)] =
                    u32::from(u16::MAX - 1);
                peer_a.next_seq_by_type[0x51] = u32::from(u16::MAX - 1);
                peer_b.next_seq_by_type[0x51] = u32::from(u16::MAX - 1);

                let mut rtp_seq = u16::MAX - 1;
                let mut rtp_ts = u32::MAX - 320;
                for step in 0..6u16 {
                    // Each step seals one 0x76 packet and one 0x51 packet, advancing `sn` by 2.
                    let expected_sn = (u16::MAX - 2).wrapping_add(step.wrapping_mul(2));
                    let expected_seq = (u16::MAX - 1).wrapping_add(step);
                    let body_a = [0xa0 | cycle, step as u8, 0x11, 0x22];
                    let body_b = [0xb0 | cycle, step as u8, 0x33, 0x44];
                    let wire_a = pack_legacy_audio(codec, rtp_seq, rtp_ts, &body_a).unwrap();
                    let wire_b = pack_legacy_audio(codec, rtp_seq, rtp_ts, &body_b).unwrap();

                    let pkt_a = peer_a.seal(LEGACY_DATA_TYPE_AUDIO, &wire_a).unwrap();
                    let pkt_b = peer_b.seal(LEGACY_DATA_TYPE_AUDIO, &wire_b).unwrap();

                    // Own echoed packets stay ignored in both directions across the wrap.
                    assert!(peer_a.open(&pkt_a).unwrap().is_none());
                    assert!(peer_b.open(&pkt_b).unwrap().is_none());

                    // Both directions decrypt, preserve sequence/sn, and parse audio frames.
                    let open_b = peer_b.open(&pkt_a).unwrap().expect("A -> B packet");
                    assert_eq!(open_b.member_idx, 0);
                    assert_eq!(open_b.sn, expected_sn);
                    assert_eq!(open_b.seq, expected_seq);
                    let parsed_b = parse_legacy_audio(open_b.payload()).unwrap();
                    assert_eq!(parsed_b.codec, codec);
                    assert_eq!(parsed_b.sequence, rtp_seq);
                    assert_eq!(parsed_b.timestamp, rtp_ts);
                    assert_eq!(parsed_b.frames, vec![&body_a[..]]);

                    let open_a = peer_a.open(&pkt_b).unwrap().expect("B -> A packet");
                    assert_eq!(open_a.member_idx, 1);
                    assert_eq!(open_a.sn, expected_sn);
                    assert_eq!(open_a.seq, expected_seq);
                    let parsed_a = parse_legacy_audio(open_a.payload()).unwrap();
                    assert_eq!(parsed_a.codec, codec);
                    assert_eq!(parsed_a.sequence, rtp_seq);
                    assert_eq!(parsed_a.timestamp, rtp_ts);
                    assert_eq!(parsed_a.frames, vec![&body_b[..]]);

                    // Relay 0x76 -> 0x51 RX remapping stays valid across the wrap both ways.
                    let mut remapped_a = pkt_a.clone();
                    remapped_a[type_offset] = 0x51;
                    let open_rm_b = peer_b.open(&remapped_a).unwrap().expect("A -> B 0x51");
                    assert_eq!(open_rm_b.data_type, 0x51);
                    assert_eq!(open_rm_b.seq, expected_seq);
                    assert_eq!(
                        parse_legacy_audio(open_rm_b.payload()).unwrap().frames,
                        vec![&body_a[..]]
                    );

                    let mut remapped_b = pkt_b.clone();
                    remapped_b[type_offset] = 0x51;
                    let open_rm_a = peer_a.open(&remapped_b).unwrap().expect("B -> A 0x51");
                    assert_eq!(open_rm_a.data_type, 0x51);
                    assert_eq!(open_rm_a.seq, expected_seq);
                    assert_eq!(
                        parse_legacy_audio(open_rm_a.payload()).unwrap().frames,
                        vec![&body_b[..]]
                    );

                    // Tampered post-wrap packets still fail authentication.
                    let mut tampered = pkt_a;
                    *tampered.last_mut().unwrap() ^= 1;
                    assert!(peer_b.open(&tampered).is_err());

                    // Relay 0x51 -> 0x55/0x56 RX remapping also survives wrap in both directions.
                    let mut aux_a = peer_a.seal(0x51, &wire_a).unwrap();
                    aux_a[type_offset] = if step % 2 == 0 { 0x55 } else { 0x56 };
                    let aux_open_b = peer_b.open(&aux_a).unwrap().expect("A -> B 0x55/0x56");
                    assert_eq!(aux_open_b.seq, expected_seq);
                    assert_eq!(aux_open_b.payload(), wire_a.as_slice());

                    let mut aux_b = peer_b.seal(0x51, &wire_b).unwrap();
                    aux_b[type_offset] = if step % 2 == 0 { 0x56 } else { 0x55 };
                    let aux_open_a = peer_a.open(&aux_b).unwrap().expect("B -> A 0x55/0x56");
                    assert_eq!(aux_open_a.seq, expected_seq);
                    assert_eq!(aux_open_a.payload(), wire_b.as_slice());

                    rtp_seq = rtp_seq.wrapping_add(1);
                    rtp_ts = rtp_ts.wrapping_add(320);
                }
            }
        }
    }
}

#[test]
fn independent_post_wrap_seq0_vectors_open_for_v75_and_v97() {
    // Wire packets generated externally in Python 3 (standalone DJB ChaCha20-Poly1305)
    // for post-wrap sn=0, seq=0, compressed-RTP seq=0, ts=0, SILK frame [0xde, 0xad, 0xbe].
    const IND_KEY: [u8; 32] = [0x42u8; 32];
    const IND_ROOM_KEY: u64 = 0x0506_0708_090a_0b0c;
    const IND_ROOM_ID: u64 = 0x0102_0304;
    const WRAP_75: &[u8] = &[
        0x75, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x00, 0x76, 0x00, 0x00,
        0x5d, 0x0c, 0xc9, 0xe2, 0x6b, 0xb5, 0x97, 0x3a, 0xc7, 0x43, 0x99, 0xa7, 0x27, 0x4e, 0x69,
        0x2f, 0x2c, 0x3a, 0x91, 0x8d, 0x91, 0xa7, 0xde, 0xea, 0x7d, 0x0c, 0xf4, 0x22, 0x31, 0xff,
    ];
    const WRAP_97: &[u8] = &[
        0x97, 0x11, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x00, 0x04, 0x00, 0x00, 0x76,
        0x00, 0x00, 0x5d, 0x0c, 0xc9, 0xe2, 0x6b, 0xb5, 0x97, 0x3a, 0xc7, 0x43, 0x99, 0xa7, 0x27,
        0x4e, 0x69, 0x2f, 0x2c, 0x3a, 0x91, 0x8d, 0x91, 0xa7, 0xde, 0xea, 0x7d, 0x0c, 0xf4, 0x22,
        0x31, 0xff,
    ];

    let rx = LegacyRelayCipher::new(
        Some(IND_KEY),
        IND_ROOM_KEY,
        IND_ROOM_ID,
        1,
        0,
        LegacyEnvelopeKind::V97,
    )
    .unwrap();
    for (packet, expected_magic) in [(WRAP_75, LEGACY_MAGIC_75), (WRAP_97, LEGACY_MAGIC_97)] {
        let opened = rx.open(packet).unwrap().expect("wrapped external vector");
        assert_eq!(opened.magic, expected_magic);
        assert_eq!(opened.sn, 0);
        assert_eq!(opened.seq, 0);
        let parsed = parse_legacy_audio(opened.payload()).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Silk);
        assert_eq!(parsed.sequence, 0);
        assert_eq!(parsed.timestamp, 0);
        assert_eq!(parsed.frames, vec![&[0xde, 0xad, 0xbe][..]]);
    }
}

#[cfg(feature = "voice-silk")]
#[test]
fn encrypted_mobile_variants_v75_and_v97_decode_silk_tone_both_ways_across_wrap() {
    let key = [0x37u8; 32];
    let room_key = 0x8877_6655_4433_2211u64;
    let room_id = 0x2233_4455u64;

    for envelope in [LegacyEnvelopeKind::V75, LegacyEnvelopeKind::V97] {
        let mut peer_a =
            LegacyRelayCipher::new(Some(key), room_key, room_id, 0, 1, envelope).unwrap();
        let mut peer_b =
            LegacyRelayCipher::new(Some(key), room_key, room_id, 1, 2, envelope).unwrap();
        peer_a.set_allow_sequence_wrap(true);
        peer_b.set_allow_sequence_wrap(true);
        peer_a.next_sn = u16::MAX - 9;
        peer_b.next_sn = u16::MAX - 9;
        peer_a.next_seq_by_type[usize::from(LEGACY_DATA_TYPE_AUDIO)] = u32::from(u16::MAX - 9);
        peer_b.next_seq_by_type[usize::from(LEGACY_DATA_TYPE_AUDIO)] = u32::from(u16::MAX - 9);

        let mut enc_a = crate::silk::SilkFrameEncoder::new(24_000).unwrap();
        let mut enc_b = crate::silk::SilkFrameEncoder::new(24_000).unwrap();
        let mut dec_a = crate::silk::SilkFrameDecoder::new().unwrap();
        let mut dec_b = crate::silk::SilkFrameDecoder::new().unwrap();

        let (mut pre_a_to_b, mut post_a_to_b) = (0.0f64, 0.0f64);
        let (mut pre_b_to_a, mut post_b_to_a) = (0.0f64, 0.0f64);
        let mut rtp_seq = u16::MAX - 9;
        let mut rtp_ts = u32::MAX - 9 * 320;

        for idx in 0..20u32 {
            let pcm_a: Vec<i16> = (0..320)
                .map(|i| {
                    let t = (idx * 320 + i) as f64 / 16_000.0;
                    (8_000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16
                })
                .collect();
            let pcm_b: Vec<i16> = (0..320)
                .map(|i| {
                    let t = (idx * 320 + i) as f64 / 16_000.0;
                    (8_000.0 * (2.0 * std::f64::consts::PI * 880.0 * t).sin()) as i16
                })
                .collect();

            let raw_a = enc_a.encode_frame(&pcm_a).unwrap();
            let raw_b = enc_b.encode_frame(&pcm_b).unwrap();
            let wire_a =
                pack_legacy_audio(LegacyAudioCodec::Silk, rtp_seq, rtp_ts, &raw_a).unwrap();
            let wire_b =
                pack_legacy_audio(LegacyAudioCodec::Silk, rtp_seq, rtp_ts, &raw_b).unwrap();
            let pkt_a = peer_a.seal(LEGACY_DATA_TYPE_AUDIO, &wire_a).unwrap();
            let pkt_b = peer_b.seal(LEGACY_DATA_TYPE_AUDIO, &wire_b).unwrap();

            let open_b = peer_b.open(&pkt_a).unwrap().unwrap();
            let open_a = peer_a.open(&pkt_b).unwrap().unwrap();
            let expected_seq = (u16::MAX - 9).wrapping_add(idx as u16);
            assert_eq!(open_b.seq, expected_seq);
            assert_eq!(open_a.seq, expected_seq);

            let parsed_b = parse_legacy_audio(open_b.payload()).unwrap();
            let parsed_a = parse_legacy_audio(open_a.payload()).unwrap();
            let dec_for_b = dec_b.decode_frame(parsed_b.frames[0]).unwrap();
            let dec_for_a = dec_a.decode_frame(parsed_a.frames[0]).unwrap();
            let energy_b: f64 = dec_for_b.iter().map(|&s| f64::from(s).powi(2)).sum();
            let energy_a: f64 = dec_for_a.iter().map(|&s| f64::from(s).powi(2)).sum();
            if (3..10).contains(&idx) {
                pre_a_to_b += energy_b;
                pre_b_to_a += energy_a;
            } else if idx >= 10 {
                // idx >= 10 has wrapped past u16::MAX (seq 0..9).
                post_a_to_b += energy_b;
                post_b_to_a += energy_a;
            }

            rtp_seq = rtp_seq.wrapping_add(1);
            rtp_ts = rtp_ts.wrapping_add(320);
        }

        assert!(pre_a_to_b > 1e8, "{envelope:?} pre-wrap A->B silent");
        assert!(post_a_to_b > 1e8, "{envelope:?} post-wrap A->B silent");
        assert!(pre_b_to_a > 1e8, "{envelope:?} pre-wrap B->A silent");
        assert!(post_b_to_a > 1e8, "{envelope:?} post-wrap B->A silent");
    }
}
