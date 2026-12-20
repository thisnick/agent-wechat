use super::*;
use crate::calls::video_packet::{
    parse_irequest, parse_rsm_packet_header, RsmVideoPacketizer, VideoWireCodec,
    P2S_MAX_SIZE_FORMAT_1080, P2S_MAX_SIZE_FORMAT_720,
};

#[test]
fn nack_tracker_handles_reorder_wraparound_recovery_and_expiry() {
    let mut tracker = VideoNackTracker::new();

    // Anchor near 16-bit wraparound and skip 0xffff and 0x0000.
    assert!(!tracker.observe_seq(0xfffe, 0));
    assert!(!tracker.observe_seq(0x0001, 5));
    assert!(tracker.poll_due_ranges(20).is_none());

    // 0xffff arrives during the reorder wait -> only [0x0000, 0x0001) is NACKed.
    assert!(!tracker.observe_seq(0xffff, 22));
    let (seq1, ranges1) = tracker
        .poll_due_ranges(25)
        .expect("missing 0x0000 should trigger NACK after reorder delay");
    assert_eq!(seq1, 1);
    assert_eq!(ranges1, vec![(0x0000, 0x0001)]);

    // Retransmitted 0x0000 registers as ARQ-recovered.
    assert!(tracker.observe_seq(0x0000, 60));
    assert_eq!(tracker.arq_recovered_total(), 1);
    assert!(tracker.poll_due_ranges(200).is_none());

    // Contiguous range [0x0002, 0x0005) is NACKed once and never repeated.
    assert!(!tracker.observe_seq(0x0005, 210));
    let (_, r_a) = tracker.poll_due_ranges(250).expect("single NACK");
    assert_eq!(r_a, vec![(0x0002, 0x0005)]);
    assert!(tracker.poll_due_ranges(345).is_none());
    assert!(tracker.poll_due_ranges(540).is_none());
}

#[test]
fn nack_tracker_reorder_wait_follows_jitter_within_bounds() {
    let mut tracker = VideoNackTracker::new();
    tracker.set_jitter_ms(60);
    assert!(!tracker.observe_seq(10, 0));
    assert!(!tracker.observe_seq(12, 0));
    assert!(tracker.poll_due_ranges(59).is_none());
    assert_eq!(tracker.poll_due_ranges(60).unwrap().1, vec![(11, 12)]);

    // Large jitter is capped at 100 ms, tiny jitter floored at 20 ms.
    tracker.set_jitter_ms(500);
    assert!(!tracker.observe_seq(14, 100));
    assert!(tracker.poll_due_ranges(199).is_none());
    assert_eq!(tracker.poll_due_ranges(200).unwrap().1, vec![(13, 14)]);
    tracker.set_jitter_ms(1);
    assert!(!tracker.observe_seq(16, 300));
    assert_eq!(tracker.poll_due_ranges(320).unwrap().1, vec![(15, 16)]);
}

#[test]
fn nack_tracker_emits_wraparound_range_and_counts_late_recovery() {
    let mut tracker = VideoNackTracker::new();
    assert!(!tracker.observe_seq(0xfffe, 0));
    assert!(!tracker.observe_seq(0x0001, 5));
    let (arq0, ranges0) = tracker
        .poll_due_ranges(45)
        .expect("wrap-straddling range [0xffff, 0x0001) should be emitted");
    assert_eq!(arq0, 1);
    assert_eq!(ranges0, vec![(0xffff, 0x0001)]);
    assert!(tracker.poll_due_ranges(140).is_none());
    // Keep tracked until NACK_TRACK_MS so a late retransmission still counts.
    assert!(tracker.observe_seq(0xffff, 260));
    assert!(tracker.observe_seq(0x0000, 265));
    assert_eq!(tracker.arq_recovered_total(), 2);
}

#[test]
fn nack_tracker_ignores_virtual_orientation_packets() {
    let mut tx = RsmVideoPacketizer::new(2, 1).with_orientation(1);
    let vf = tx
        .build_orientation_metadata_packet(VideoWireCodec::H264, 100, 15)
        .unwrap();
    let hdr = parse_rsm_packet_header(&vf).unwrap();
    assert!(hdr.is_virtual_frame);
    assert_eq!(hdr.pkg_seq, None);
    let mut tracker = VideoNackTracker::new();
    assert!(!tracker.observe_header(&hdr, 100));
    assert_eq!(tracker.pending_count(), 0);
}

#[test]
fn p2s_accumulator_reports_loss_freezes_idle_windows_and_presync_stalls() {
    let mut tel = VideoP2sAccumulator::new(0);
    let mut pktz = RsmVideoPacketizer::new(7, 1).with_orientation(1);
    let p_frame = vec![0, 0, 0, 1, 0x41, 0x9a, 0x11, 0x22, 0x33, 0x44];
    let idr_frame = vec![
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let mk_frame = |is_keyframe: bool, prior_frames_dropped: bool| ReassembledVideoFrame {
        codec: VideoWireCodec::H264,
        member_id: 7,
        stream_id: 1,
        frame_index: 1,
        timestamp_ms: 0,
        orientation: 1,
        prior_frames_dropped,
        fec_recovered: false,
        is_keyframe,
        has_codec_config: is_keyframe,
        payload: vec![],
    };

    // 9 H.264 P-frames over 560 ms BEFORE initial keyframe sync (`keyframe_synced = false`).
    for i in 0..9u32 {
        let at = 40 + u64::from(i) * 65;
        let pkts = pktz
            .packetize(VideoWireCodec::H264, &p_frame, i * 66, 15, 500)
            .unwrap();
        for pkt in &pkts {
            let hdr = parse_rsm_packet_header(pkt).unwrap();
            tel.observe_packet(&hdr, pkt.len(), false, at);
        }
        tel.observe_frame(&mk_frame(false, false), false, at);
    }
    let r1 = tel.snapshot(7, 1, 1, 0x1d, 600);
    assert_eq!(r1.decode_type, 9);
    assert_eq!(r1.recv_fps, 15);
    assert_eq!(r1.play_fps, 0);
    assert_eq!(r1.play_frames, 0);
    assert_eq!((r1.heavy_freeze_cnt, r1.heavy_freeze_time_ratio), (0, 0));

    // Recovery IDR arrives at 1250 ms (`keyframe_synced = true`), followed by clean P-frames.
    let idr_pkts = pktz
        .packetize(VideoWireCodec::H264, &idr_frame, 1250, 15, 500)
        .unwrap();
    for pkt in &idr_pkts {
        let hdr = parse_rsm_packet_header(pkt).unwrap();
        tel.observe_packet(&hdr, pkt.len(), false, 1250);
    }
    tel.observe_frame(&mk_frame(true, false), true, 1250);
    for i in 1..15u32 {
        let at = 1250 + u64::from(i) * 66;
        let pkts = pktz
            .packetize(VideoWireCodec::H264, &p_frame, 1250 + i * 66, 15, 500)
            .unwrap();
        for pkt in &pkts {
            let hdr = parse_rsm_packet_header(pkt).unwrap();
            tel.observe_packet(&hdr, pkt.len(), false, at);
        }
        tel.observe_frame(&mk_frame(false, false), true, at);
    }
    // The first played frame starts the timing, so the wait for it is not a freeze.
    let r_synced = tel.snapshot(7, 1, 1, 0x1d, 2250);
    assert!(r_synced.play_fps > 0);
    assert_eq!(
        (r_synced.light_freeze_cnt, r_synced.heavy_freeze_cnt),
        (0, 0)
    );
    assert_eq!(r_synced.heavy_freeze_time_ratio, 0);

    // Clean 1s window has smooth play_fps and 0% freeze.
    for i in 0..15u32 {
        let at = 2300 + u64::from(i) * 66;
        let pkts = pktz
            .packetize(VideoWireCodec::H264, &p_frame, 2300 + i * 66, 15, 500)
            .unwrap();
        for pkt in &pkts {
            let hdr = parse_rsm_packet_header(pkt).unwrap();
            tel.observe_packet(&hdr, pkt.len(), false, at);
        }
        tel.observe_frame(&mk_frame(false, false), true, at);
    }
    let r_clean = tel.snapshot(7, 1, 1, 0x1d, 3250);
    assert_eq!(r_clean.play_fps, 15);
    assert_eq!(r_clean.heavy_freeze_cnt, 0);
    assert_eq!(r_clean.heavy_freeze_time_ratio, 0);

    // Idle window (camera off) clears anchors without loss or freezes.
    let r_idle = tel.snapshot(7, 1, 1, 0x1d, 4250);
    assert_eq!(r_idle.loss_pct, 0);
    assert_eq!(r_idle.heavy_freeze_cnt, 0);
    assert_eq!(r_idle.actual_member_num, 0);

    // Video resumes: its first played frame ends no freeze.
    let observe =
        |tel: &mut VideoP2sAccumulator, pktz: &mut RsmVideoPacketizer, at: u64, dropped: bool| {
            for pkt in pktz
                .packetize(VideoWireCodec::H264, &p_frame, at as u32, 15, 500)
                .unwrap()
            {
                let hdr = parse_rsm_packet_header(&pkt).unwrap();
                tel.observe_packet(&hdr, pkt.len(), false, at);
            }
            tel.observe_frame(&mk_frame(false, dropped), true, at);
        };
    for i in 0..10 {
        observe(&mut tel, &mut pktz, 4_310 + i * 66, false);
    }
    let r_resumed = tel.snapshot(7, 1, 1, 0x1d, 5_000);
    assert!(r_resumed.play_fps > 0);
    assert_eq!(r_resumed.heavy_freeze_cnt, 0);

    // Mid-stream unrecovered drop holds P-frames: nothing played and no freeze figures yet.
    for i in 0..10 {
        observe(&mut tel, &mut pktz, 5_010 + i * 66, i == 0);
    }
    let r_hold = tel.snapshot(7, 1, 1, 0x1d, 5_700);
    assert!(r_hold.recv_fps > 0);
    assert_eq!((r_hold.play_fps, r_hold.play_frames), (0, 0));
    assert_eq!((r_hold.light_freeze_cnt, r_hold.heavy_freeze_cnt), (0, 0));
    assert_eq!(r_hold.heavy_freeze_time_ratio, 0);

    // The keyframe that ends the hold reports the whole freeze, once.
    tel.observe_frame(&mk_frame(true, false), true, 7_000);
    let r_recovered = tel.snapshot(7, 1, 1, 0x1d, 7_100);
    assert_eq!(r_recovered.heavy_freeze_cnt, 1);
    assert_eq!(r_recovered.heavy_freeze_time_ratio, 100);
    tel.observe_frame(&mk_frame(false, false), true, 7_166);
    let r_after = tel.snapshot(7, 1, 1, 0x1d, 8_100);
    assert_eq!(r_after.heavy_freeze_cnt, 0);
}

#[test]
fn p2s_freezes_are_gaps_between_played_frames() {
    let play = |tel: &mut VideoP2sAccumulator, at: u64, dropped: bool| {
        let frame = ReassembledVideoFrame {
            codec: VideoWireCodec::H264,
            member_id: 7,
            stream_id: 1,
            frame_index: 1,
            timestamp_ms: 0,
            orientation: 1,
            prior_frames_dropped: dropped,
            fec_recovered: false,
            is_keyframe: false,
            has_codec_config: false,
            payload: vec![],
        };
        tel.observe_frame(&frame, true, at);
    };
    let mut tel = VideoP2sAccumulator::new(0);
    // 1000 ms starts the timing. Gaps of 199 ms (none), 200, 499 (light) and 500 ms (heavy).
    for at in [1_000, 1_199, 1_399, 1_898, 2_398] {
        play(&mut tel, at, false);
    }
    let report = tel.snapshot(7, 1, 1, 0x1d, 2_500);
    assert_eq!((report.light_freeze_cnt, report.heavy_freeze_cnt), (2, 1));
    assert_eq!(
        (
            report.light_freeze_time_ratio,
            report.heavy_freeze_time_ratio
        ),
        (27, 20)
    );

    // A hold that runs out ends at the P-frame shown then.
    tel.reset(10_000);
    play(&mut tel, 12_000, false);
    play(&mut tel, 12_100, true);
    play(&mut tel, 12_100 + POST_DROP_KEYFRAME_HOLD_MS - 1, false);
    let held = tel.snapshot(7, 1, 1, 0x1d, 12_100 + POST_DROP_KEYFRAME_HOLD_MS - 1);
    assert_eq!((held.play_frames, held.heavy_freeze_cnt), (1, 0));
    play(&mut tel, 12_100 + POST_DROP_KEYFRAME_HOLD_MS, false);
    let shown = tel.snapshot(7, 1, 1, 0x1d, 18_000);
    assert_eq!((shown.play_frames, shown.heavy_freeze_cnt), (1, 1));
}

#[test]
fn p2s_reports_no_bandwidth_estimate() {
    let mut tel = VideoP2sAccumulator::new(0);
    let mut pktz = RsmVideoPacketizer::new(7, 1).with_orientation(1);
    // 1000 kbps in ten packets per second. `lost` of them do not arrive.
    let mut window =
        |tel: &mut VideoP2sAccumulator, second: u64, lost: usize, synced: bool, frames: u64| {
            for i in 0..10u64 {
                let at = second * 1_000 + i * 90;
                let pkts = pktz
                    .packetize(VideoWireCodec::H264, &[0, 0, 0, 1, 0x41, 0x9a], 0, 15, 500)
                    .unwrap();
                let hdr = parse_rsm_packet_header(&pkts[0]).unwrap();
                if i == 0 || i as usize > lost {
                    tel.observe_packet(&hdr, 12_500, false, at);
                }
                if i < frames {
                    let frame = ReassembledVideoFrame {
                        codec: VideoWireCodec::H264,
                        member_id: 7,
                        stream_id: 1,
                        frame_index: 1,
                        timestamp_ms: 0,
                        orientation: 1,
                        prior_frames_dropped: false,
                        fec_recovered: false,
                        is_keyframe: false,
                        has_codec_config: false,
                        payload: vec![],
                    };
                    tel.observe_frame(&frame, synced, at);
                }
            }
            tel.snapshot(7, 1, 1, 0x1d, (second + 1) * 1_000)
        };
    // Before and after the first keyframe, without a played frame, after a freeze and with
    // loss. Each report still tells its freezes and loss.
    let reports = [
        window(&mut tel, 0, 0, false, 10),
        window(&mut tel, 1, 0, true, 10),
        window(&mut tel, 2, 0, true, 0),
        window(&mut tel, 3, 0, true, 10),
        window(&mut tel, 4, 5, true, 10),
    ];
    assert!(reports.iter().all(|report| report.est_bw_kbps == 0));
    assert!(reports.iter().all(|report| report.recv_kbps > 0));
    assert_eq!(reports[2].play_frames, 0);
    assert_eq!(reports[3].heavy_freeze_cnt, 1);
    assert_eq!((reports[4].loss_pct, reports[4].heavy_freeze_cnt), (50, 0));
}

#[test]
fn keyframe_policy_handles_presync_proactive_escalation_stream0_fallback_and_sync_clear() {
    let mut policy = VideoKeyframePolicy::new(0).with_proactive_initial_requests(6);
    assert!(policy.should_force_irequest());
    assert_eq!(policy.recommended_p2s_interval_ms(), 1000);

    // Before 500 ms initial delay, no proactive IRequest is emitted.
    assert!(policy.poll_due(3, 7, 400).is_empty());

    // At 500 ms, first proactive IRequest fires forced with lost_point_seq = 0.
    let reqs0 = policy.poll_due(3, 7, 500);
    assert_eq!(reqs0.len(), 1);
    assert_eq!(reqs0[0].reason, KeyframeRequestReason::InitialSync);
    assert_eq!(reqs0[0].stream_id, 1);
    assert_eq!(reqs0[0].lost_point_seq, 0);
    assert!(reqs0[0].force);
    assert!(!reqs0[0].is_stream0_fallback);
    let parsed = parse_irequest(&reqs0[0].payload).unwrap();
    assert_eq!(parsed.local_member, 3);
    assert_eq!(parsed.target_member, 7);

    // Second proactive at 2000 ms (streak = 1) -> still forced, no stream-0 fallback yet.
    let reqs1 = policy.poll_due(3, 7, 2000);
    assert_eq!(reqs1.len(), 1);
    assert!(reqs1[0].force);

    // Third proactive at 3500 ms (streak = 2) -> emits primary stream 1 + stream-0 fallback!
    let reqs2 = policy.poll_due(3, 7, 3500);
    assert_eq!(reqs2.len(), 2);
    assert_eq!(reqs2[0].stream_id, 1);
    assert!(!reqs2[0].is_stream0_fallback);
    assert_eq!(reqs2[1].stream_id, 0);
    assert!(reqs2[1].is_stream0_fallback);

    // Observe a P-frame on stream 2 -> recommended P2S speeds up to 550 ms.
    let make_frame = |stream_id: u8, kf: bool, cfg: bool, dropped: bool| ReassembledVideoFrame {
        codec: VideoWireCodec::H264,
        member_id: 7,
        stream_id,
        frame_index: 1,
        timestamp_ms: 100,
        orientation: 2,
        prior_frames_dropped: dropped,
        fec_recovered: false,
        is_keyframe: kf,
        has_codec_config: cfg,
        payload: vec![],
    };
    assert!(!policy.observe_frame(&make_frame(2, false, false, false)));
    assert_eq!(policy.recommended_p2s_interval_ms(), 550);

    // Bare IDR before codec config does not satisfy keyframe_synced, though it resets streak.
    assert!(!policy.observe_frame(&make_frame(2, true, false, false)));
    assert!(!policy.is_keyframe_synced());

    // Separate parameter-set unit + subsequent bare IDR satisfies keyframe_synced.
    assert!(!policy.observe_frame(&make_frame(2, false, true, false)));
    assert!(!policy.is_keyframe_synced());
    assert!(!policy.observe_frame(&make_frame(2, true, false, false)));
    assert!(policy.is_keyframe_synced());
    assert_eq!(policy.recommended_p2s_interval_ms(), 1000);

    // Observe a packet with total_pkg_seq = 42, then simulate mid-stream drop:
    // first mid-stream request is unforced with lost_point_seq = 42, second alternates forced!
    let mut pktz = RsmVideoPacketizer::new(7, 2);
    let pkts = pktz
        .packetize(
            VideoWireCodec::H264,
            &[0, 0, 0, 1, 0x41, 0x9a],
            200,
            15,
            500,
        )
        .unwrap();
    let mut hdr = parse_rsm_packet_header(&pkts[0]).unwrap();
    hdr.total_pkg_seq = 42;
    policy.observe_packet(2, &hdr);

    assert!(policy.observe_frame(&make_frame(2, false, false, true)));
    let drop1 = policy.poll_due(3, 7, 5000);
    assert_eq!(drop1.len(), 1);
    assert_eq!(drop1[0].reason, KeyframeRequestReason::FrameDrop);
    assert_eq!(drop1[0].stream_id, 2);
    assert_eq!(drop1[0].lost_point_seq, 42);
    assert!(!drop1[0].force);

    policy.note_assembly_drop();
    let drop2 = policy.poll_due(3, 7, 6300);
    assert_eq!(drop2.len(), 1);
    assert!(drop2[0].force);
    assert_eq!(drop2[0].target_member, 7);

    // Local target override applies only to LocalRequest and clears once retries exhaust.
    policy.queue_local_request_for(9, 1);
    policy.note_assembly_drop();
    let drop3 = policy.poll_due(3, 7, 7600);
    assert_eq!(drop3[0].reason, KeyframeRequestReason::FrameDrop);
    assert_eq!(drop3[0].target_member, 7);

    let local1 = policy.poll_due(3, 7, 8700);
    assert_eq!(local1[0].reason, KeyframeRequestReason::LocalRequest);
    assert_eq!(local1[0].target_member, 9);

    policy.note_assembly_drop();
    let drop4 = policy.poll_due(3, 7, 10_000);
    assert_eq!(drop4[0].reason, KeyframeRequestReason::FrameDrop);
    assert_eq!(drop4[0].target_member, 7);
}

#[test]
fn missing_keyframe_steps_requested_picture_size_down_until_one_arrives() {
    let frame = |is_keyframe: bool, prior_frames_dropped: bool| ReassembledVideoFrame {
        codec: VideoWireCodec::H264,
        member_id: 7,
        stream_id: 1,
        frame_index: 1,
        timestamp_ms: 0,
        orientation: 1,
        prior_frames_dropped,
        fec_recovered: false,
        is_keyframe,
        has_codec_config: is_keyframe,
        payload: vec![],
    };
    let mut policy = VideoKeyframePolicy::new(0);
    assert_eq!(
        policy.requested_max_size_format(5_000),
        P2S_MAX_SIZE_FORMAT_640
    );

    // Joined mid-stream: P-frames without a keyframe start the wait.
    policy.observe_frame(&frame(false, false));
    policy.track_keyframe_wait(1_000);
    policy.observe_frame(&frame(false, false));
    policy.track_keyframe_wait(1_100);
    assert_eq!(
        policy.requested_max_size_format(2_100),
        P2S_MAX_SIZE_FORMAT_640
    );
    assert_eq!(
        policy.requested_max_size_format(2_200),
        P2S_MAX_SIZE_FORMAT_480
    );
    assert_eq!(
        policy.requested_max_size_format(6_200),
        P2S_MAX_SIZE_FORMAT_640
    );
    assert_eq!(
        policy.requested_max_size_format(10_200),
        P2S_MAX_SIZE_FORMAT_480
    );

    // A keyframe ends the wait and restores the normal size.
    policy.observe_frame(&frame(true, false));
    policy.track_keyframe_wait(10_300);
    assert_eq!(
        policy.requested_max_size_format(12_000),
        P2S_MAX_SIZE_FORMAT_640
    );

    // A later drop starts a new wait from that moment.
    policy.observe_frame(&frame(false, true));
    policy.track_keyframe_wait(20_000);
    assert_eq!(
        policy.requested_max_size_format(21_000),
        P2S_MAX_SIZE_FORMAT_640
    );
    assert_eq!(
        policy.requested_max_size_format(21_300),
        P2S_MAX_SIZE_FORMAT_480
    );

    // Configured HD formats (1080p/720p) alternate during recovery and survive reset.
    let mut hd = VideoKeyframePolicy::new(0)
        .with_max_size_formats(P2S_MAX_SIZE_FORMAT_1080, P2S_MAX_SIZE_FORMAT_720);
    assert_eq!(hd.requested_max_size_format(0), P2S_MAX_SIZE_FORMAT_1080);
    hd.observe_frame(&frame(false, false));
    hd.track_keyframe_wait(1_000);
    assert_eq!(hd.requested_max_size_format(2_200), P2S_MAX_SIZE_FORMAT_720);
    assert_eq!(
        hd.requested_max_size_format(6_200),
        P2S_MAX_SIZE_FORMAT_1080
    );
    hd.reset(10_000);
    assert_eq!(
        hd.requested_max_size_format(10_000),
        P2S_MAX_SIZE_FORMAT_1080
    );
}
