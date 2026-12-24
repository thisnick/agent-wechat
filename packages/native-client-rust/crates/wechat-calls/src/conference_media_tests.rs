use super::*;
use crate::{audio::AudioEncoder, opus::OpusEncoder};
use wechat_protocol::calls::audio_packet::{ordinary95_single, TransmitScope};

fn make_pair() -> (ConferenceReceiver, Live96, MediaEpoch, Vec<u8>) {
    let selected = SelectedRelay {
        room_id: 42,
        room_key: 77,
        own_member: 0,
        connection_id: 1,
        endpoint: "127.0.0.1:6000".parse().unwrap(),
        media_key: zeroize::Zeroizing::new([7; 32]),
        merge_mode: false,
    };
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let rx = ConferenceReceiver::new(&selected, 1, epoch).unwrap();
    let mut tx = Live96::new(
        [7; 32],
        77,
        MediaContext {
            room_id: 42,
            own_member: 1,
            peer_member: 0,
            connection_id: 1,
        },
        epoch,
    )
    .unwrap();
    tx.authorize_transmit(
        epoch,
        TransmitScope::LegacyRelayAudio {
            key_generation: epoch.key_generation,
        },
    )
    .unwrap();
    tx.set_allow_legacy_wrap(true);
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    let mut encoder = OpusEncoder::new(format, 24_000).unwrap();
    // Audible 400 Hz tone so decoded peak exceeds the > 8 silence threshold.
    let pcm: Vec<i16> = (0..320)
        .map(|i| {
            let phase = (i as f32) * std::f32::consts::TAU * 400.0 / 16000.0;
            (phase.sin() * 6000.0) as i16
        })
        .collect();
    let encoded = encoder.encode(&pcm).unwrap();
    (rx, tx, epoch, encoded)
}

#[test]
fn conference_audio_timestamp_unwraps_past_half_range_and_full_32bit_wrap() {
    let (mut rx, mut tx, epoch, opus) = make_pair();

    // Advance in 2^30-tick steps (quarter of the 32-bit range, < 2^31) across
    // 2^31 (where a fixed-origin receiver dropped every frame) and across two
    // full 32-bit wraps (u32::MAX -> 0), including an inactive decode stretch.
    let step: u32 = 1 << 30;
    let mut expected_offset = 0u64;
    let mut ts = 0u32;
    let mut rtp_seq = 1u16;

    // 1. Initial frame at ts = 0.
    let raw = ordinary95_single(0, rtp_seq, ts, &opus).unwrap();
    let pkt = tx.seal_audio(epoch, 0, &raw).unwrap();
    let out = rx.consume_media(epoch, &pkt, 0, true).unwrap();
    assert_eq!(out.audio.len(), 1);
    assert_eq!(out.audio[0].sample_offset, 0);

    // 2. Step across 2^31 and two full 32-bit wraps (10 * 2^30 = 2.5 * 2^32).
    // Include inactive decode windows (!decode_audio) across 2^31 boundaries so
    // the unwrapped timeline stays continuous even when a speaker is muted.
    for i in 1..=10u64 {
        rtp_seq = rtp_seq.wrapping_add(1);
        ts = ts.wrapping_add(step);
        expected_offset += u64::from(step);
        let elapsed_ms = i * 9_000_000; // reaches 90,000 s (> 24 h, > u16::MAX s)
        let decode_audio = i != 3 && i != 4;
        let raw = ordinary95_single(0, rtp_seq, ts, &opus).unwrap();
        let pkt = tx.seal_audio(epoch, elapsed_ms, &raw).unwrap();
        let out = rx
            .consume_media(epoch, &pkt, elapsed_ms, decode_audio)
            .unwrap();
        if decode_audio {
            assert_eq!(out.audio.len(), 1, "frame dropped at step {i} (ts={ts})");
            assert_eq!(
                out.audio[0].sample_offset, expected_offset,
                "sample_offset mismatch at step {i}"
            );
        } else {
            assert!(out.audio.is_empty());
        }
    }

    // 3. Backward timestamp (delta >= 2^31) must still be skipped without
    // rewinding the presentation clock, and the next forward frame still plays.
    rtp_seq = rtp_seq.wrapping_add(1);
    let backward_ts = ts.wrapping_sub(320);
    let raw_back = ordinary95_single(0, rtp_seq, backward_ts, &opus).unwrap();
    let pkt_back = tx.seal_audio(epoch, 90_000_020, &raw_back).unwrap();
    let out_back = rx
        .consume_media(epoch, &pkt_back, 90_000_020, true)
        .unwrap();
    assert!(
        out_back.audio.is_empty(),
        "backward timestamp must be dropped"
    );

    rtp_seq = rtp_seq.wrapping_add(1);
    ts = ts.wrapping_add(320);
    expected_offset += 320;
    let raw_fwd = ordinary95_single(0, rtp_seq, ts, &opus).unwrap();
    let pkt_fwd = tx.seal_audio(epoch, 90_000_040, &raw_fwd).unwrap();
    let out_fwd = rx.consume_media(epoch, &pkt_fwd, 90_000_040, true).unwrap();
    assert_eq!(out_fwd.audio.len(), 1);
    assert_eq!(out_fwd.audio[0].sample_offset, expected_offset);

    // 4. nonzero_second_bins must record second bins beyond u16::MAX (65,535 s)
    // without saturating at 65,535, and stay capped on long calls.
    assert!(
        rx.report.nonzero_second_bins.contains_key(&90_000),
        "expected bin 90_000 in {:?}",
        rx.report.nonzero_second_bins.keys().collect::<Vec<_>>()
    );
    assert!(!rx
        .report
        .nonzero_second_bins
        .contains_key(&u32::from(u16::MAX)));

    for extra_sec in 1..=1_100u64 {
        rtp_seq = rtp_seq.wrapping_add(1);
        ts = ts.wrapping_add(320);
        expected_offset += 320;
        let raw_extra = ordinary95_single(0, rtp_seq, ts, &opus).unwrap();
        let pkt_extra = tx
            .seal_audio(epoch, (90_000 + extra_sec) * 1000, &raw_extra)
            .unwrap();
        let out_extra = rx
            .consume_media(epoch, &pkt_extra, (90_000 + extra_sec) * 1000, true)
            .unwrap();
        assert_eq!(out_extra.audio.len(), 1);
        assert!(out_extra.nonzero_audio);
        assert_eq!(out_extra.audio[0].sample_offset, expected_offset);
    }
    assert_eq!(rx.report.nonzero_second_bins.len(), 1024);
}
