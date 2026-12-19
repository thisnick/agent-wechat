use super::*;
use std::sync::mpsc;
use wechat_protocol::calls::video_packet::VideoWireCodec;

fn frame(generation: u32, keyframe: bool) -> DirectVideoTx {
    DirectVideoTx {
        generation,
        codec: VideoWireCodec::H264,
        timestamp_ms: 100,
        fps: 15,
        kbps: 3500,
        annexb: vec![0, 0, 0, 1, if keyframe { 0x65 } else { 0x41 }, 0x88, 1, 2],
    }
}

#[test]
fn blocked_packet_yields_and_retries_the_same_datagram_in_order() {
    let (tx, rx) = mpsc::channel();
    tx.send(frame(1, true)).unwrap();
    let mut pacer = VideoTxPacer::new(3, 1);
    let mut built = 0;
    let mut attempts = Vec::new();
    let mut frames = 0;
    for now in [0, 20, 40] {
        let refresh = pacer
            .drain_and_pace(
                &rx,
                1,
                now,
                4,
                |_| frames += 1,
                |_, _, retry| {
                    VideoTxSendAction::submit(
                        retry,
                        || {
                            built += 1;
                            Ok(vec![built])
                        },
                        |wire| {
                            attempts.push(wire[0]);
                            Ok(now == 40)
                        },
                    )
                },
            )
            .unwrap();
        assert!(!refresh);
        assert_eq!(pacer.has_pending_packets(), now != 40);
        if now < 40 {
            assert_eq!(attempts.len(), now as usize / 20 + 1);
        }
    }
    // The video and its orientation are built once each, including two failed sends.
    assert_eq!(frames, 1);
    assert_eq!(attempts, [1, 1, 1, 2]);
    assert_eq!(built, 2);
}

#[test]
fn stopping_or_switching_generation_discards_unsent_bytes() {
    for stop in [false, true] {
        let (tx, rx) = mpsc::channel();
        let mut pacer = VideoTxPacer::new(3, 1);
        tx.send(frame(1, true)).unwrap();
        pacer
            .drain_and_pace(
                &rx,
                1,
                0,
                4,
                |_| {},
                |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42])),
            )
            .unwrap();
        if stop {
            pacer
                .drain_and_pace(&rx, 0, 1, 4, |_| {}, |_, _, _| panic!("sent after stop"))
                .unwrap();
            assert!(!pacer.has_pending_packets());
        }
        tx.send(frame(2, true)).unwrap();
        let mut sent = 0;
        pacer
            .drain_and_pace(
                &rx,
                2,
                2,
                4,
                |_| {},
                |generation, _, retry| {
                    assert_eq!(generation, 2);
                    assert!(retry.is_none());
                    sent += 1;
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert!(sent > 0);
    }
}

fn expire_stalled_frame(
    queued_keyframe: bool,
) -> (
    mpsc::Sender<DirectVideoTx>,
    mpsc::Receiver<DirectVideoTx>,
    VideoTxPacer,
) {
    const START: u64 = 10;
    let (tx, rx) = mpsc::channel();
    let mut pacer = VideoTxPacer::new(3, 1);
    tx.send(frame(1, true)).unwrap();
    for now in [START, START + 1, START + MAX_STALLED_FRAME_MS - 1] {
        assert!(!pacer
            .drain_and_pace(
                &rx,
                1,
                now,
                4,
                |_| {},
                |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
            )
            .unwrap());
    }
    tx.send(frame(1, false)).unwrap();
    if queued_keyframe {
        tx.send(frame(1, true)).unwrap();
    }
    assert!(pacer
        .drain_and_pace(
            &rx,
            1,
            START + MAX_STALLED_FRAME_MS,
            4,
            |_| {},
            |_, _, _| panic!("stale send")
        )
        .unwrap());
    assert!(!pacer.has_pending_packets());
    (tx, rx, pacer)
}

#[test]
fn expiry_keeps_a_waiting_keyframe() {
    let (_tx, rx, mut pacer) = expire_stalled_frame(true);
    let mut resumed = false;
    let refresh = pacer
        .drain_and_pace(
            &rx,
            1,
            1011,
            4,
            |_| {},
            |_, _, retry| {
                assert!(retry.is_none());
                resumed = true;
                Ok(VideoTxSendAction::Sent)
            },
        )
        .unwrap();
    assert!(resumed && !refresh);
}

#[test]
fn expiry_skips_dependent_frames_until_a_keyframe() {
    let (tx, rx, mut pacer) = expire_stalled_frame(false);
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            1011,
            4,
            |_| {},
            |_, _, _| panic!("expired reference")
        )
        .unwrap());
    tx.send(frame(1, true)).unwrap();
    let mut resumed = false;
    pacer
        .drain_and_pace(
            &rx,
            1,
            1020,
            4,
            |_| {},
            |_, _, retry| {
                assert!(retry.is_none());
                resumed = true;
                Ok(VideoTxSendAction::Sent)
            },
        )
        .unwrap();
    assert!(resumed);
}

#[test]
fn stalled_pacer_drains_bounded_channel_for_waiting_keyframe() {
    let (tx, rx) = mpsc::sync_channel(1);
    let mut pacer = VideoTxPacer::new(3, 1);
    tx.try_send(frame(1, true)).unwrap();
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            10,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    // Draining on each pass keeps a bounded bridge channel open for later frames during a stall.
    tx.try_send(frame(1, false)).unwrap();
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            500,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    tx.try_send(frame(1, true)).unwrap();
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            1009,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    assert!(pacer
        .drain_and_pace(&rx, 1, 1010, 4, |_| {}, |_, _, _| panic!("stale send"))
        .unwrap());
    assert!(!pacer.has_pending_packets());
    // The bounded channel is already empty when expiry triggers a keyframe request.
    tx.try_send(frame(1, false)).unwrap();
    let mut sent = 0;
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            1011,
            4,
            |_| {},
            |_, _, retry| {
                assert!(retry.is_none());
                sent += 1;
                Ok(VideoTxSendAction::Sent)
            },
        )
        .unwrap());
    assert!(sent > 0);
}

#[test]
fn queue_overflow_during_stall_requests_keyframe_once_and_drops_post_gap_p_frames() {
    let (tx, rx) = mpsc::channel();
    let mut pacer = VideoTxPacer::new(3, 1);
    tx.send(frame(1, true)).unwrap();
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            10,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    for _ in 0..16 {
        tx.send(frame(1, false)).unwrap();
    }
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            20,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    // The 17th queued P-frame overflows the buffer and triggers one keyframe request.
    tx.send(frame(1, false)).unwrap();
    assert!(pacer
        .drain_and_pace(
            &rx,
            1,
            30,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());
    // Additional P-frames dropped while already overflowed do not re-trigger the request.
    tx.send(frame(1, false)).unwrap();
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            40,
            4,
            |_| {},
            |_, _, _| Ok(VideoTxSendAction::Blocked(vec![42]))
        )
        .unwrap());

    // Unblocking before the 1 s expiry finishes the stalled frame and intact 16-frame prefix.
    let mut frames_started = 0;
    for step in 0..20u64 {
        assert!(!pacer
            .drain_and_pace(
                &rx,
                1,
                50 + step,
                4,
                |_| frames_started += 1,
                |_, _, _| Ok(VideoTxSendAction::Sent),
            )
            .unwrap());
    }
    assert_eq!(frames_started, 16);
    assert!(!pacer.has_pending_packets());

    // Dependent frames after the overflow gap are dropped until a keyframe arrives.
    tx.send(frame(1, false)).unwrap();
    assert!(!pacer
        .drain_and_pace(&rx, 1, 200, 4, |_| {}, |_, _, _| panic!("post-gap P-frame"))
        .unwrap());
    tx.send(frame(1, true)).unwrap();
    let mut resumed = false;
    assert!(!pacer
        .drain_and_pace(
            &rx,
            1,
            210,
            4,
            |_| {},
            |_, _, retry| {
                assert!(retry.is_none());
                resumed = true;
                Ok(VideoTxSendAction::Sent)
            },
        )
        .unwrap());
    assert!(resumed);
}

#[test]
fn permanent_send_failures_propagate() {
    let result = VideoTxSendAction::submit(
        None,
        || Ok(vec![1]),
        |_| Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset).into()),
    );
    assert!(result.is_err());
}
