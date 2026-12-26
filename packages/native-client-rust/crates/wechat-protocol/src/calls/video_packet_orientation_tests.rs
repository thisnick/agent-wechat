//! Orientation packetization, virtual-frame parsing, and mid-call update tests for
//! kind-3 MP/iLink RSM video packets.
//!
//! Includes hand-constructed raw wire byte vectors built directly from the kind-3
//! RSM header and protobuf field 3 wire layout (not produced by `RsmVideoPacketizer`).

use super::*;

/// Hand-construct a raw kind-3 H.265 virtual-frame orientation metadata packet for
/// member 2 / stream 1 directly from wire bytes (bypassing `RsmVideoPacketizer`),
/// placing `proto_tail` after the 128-byte leading block.
fn raw_wire_vf_packet(
    total_pkg_seq: u16,
    timestamp_ms: u32,
    header_orientation: u8,
    x_groups: u8,
    proto_tail: &[u8],
) -> Vec<u8> {
    let mp_ms: u16 = 2 | (1u16 << 11);
    let mut pkt = Vec::with_capacity(3 + 21 + 5 + 0x80 + proto_tail.len());
    // 3-byte MP/iLink prefix: [H.265 (0x0f), LE16(member 2 | (stream 1 << 11))].
    pkt.push(0x0f);
    pkt.extend_from_slice(&mp_ms.to_le_bytes());
    // 21-byte kind-3 header: hkind=3, is_iframe=0, frame_idx_lo=0x10; pkg_idx_lo6=3, r_lo2=0.
    pkt.push(0x03 | (0x10 << 3));
    pkt.push(0x03 << 2);
    pkt.extend_from_slice(&total_pkg_seq.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // virtual frames keep pkg_seq = 0
    pkt.extend_from_slice(&timestamp_ms.to_be_bytes());
    pkt.push(0x00); // fps/kbps_hi
    pkt.push(0x00); // kbps_lo
    pkt.push((1 << 2) | 3); // s_lo6 = 1, frame_count_minus_1 = 3
    pkt.push((header_orientation & 0x07) << 5);
    pkt.push(0x00); // r_hi4 = 0, group_idx_x = 0
    pkt.push(x_groups & 0x07);
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    // ext_len = 5, followed by 5-byte TLV extension: ext_mask = 0x004c, frame_idx_hi = 0 | 0x0800, bw_est_seq = 1.
    pkt.push(5);
    pkt.extend_from_slice(&[0x00, 0x4c, 0x00, 0x08, 0x01]);
    // 128-byte leading block followed by raw protobuf wire bytes.
    pkt.resize(pkt.len() + 0x80, 0);
    pkt.extend_from_slice(proto_tail);
    pkt
}

/// Hand-construct a raw single-packet kind-3 H.265 media packet for member 2 / stream 1
/// directly from wire bytes (bypassing `RsmVideoPacketizer`).
fn raw_wire_h265_media_packet(
    frame_idx: u16,
    total_pkg_seq: u16,
    pkg_seq: u16,
    timestamp_ms: u32,
    is_iframe: bool,
    header_orientation: u8,
    annexb: &[u8],
) -> Vec<u8> {
    let mp_ms: u16 = 2 | (1u16 << 11);
    let frame_idx_lo = (frame_idx & 0x1f) as u8;
    let frame_idx_hi = (frame_idx >> 5) & 0x07ff;
    let mut pkt = Vec::with_capacity(3 + 21 + 5 + 4 + annexb.len());
    // 3-byte MP/iLink prefix: H.265 (0x0f) + member/stream.
    pkt.push(0x0f);
    pkt.extend_from_slice(&mp_ms.to_le_bytes());
    // 21-byte kind-3 header: hkind=3, is_iframe, frame_idx_lo; pkg_idx=1, r=0.
    pkt.push(0x03 | (u8::from(is_iframe) << 2) | (frame_idx_lo << 3));
    pkt.push(0x01 << 2);
    pkt.extend_from_slice(&total_pkg_seq.to_be_bytes());
    pkt.extend_from_slice(&pkg_seq.to_be_bytes());
    pkt.extend_from_slice(&timestamp_ms.to_be_bytes());
    pkt.push(15); // fps = 15, kbps_hi = 0
    pkt.push(0x2c); // kbps_lo = 44 (300 kbps -> 0x012c)
    pkt.push(1 << 2); // s_lo6 = 1, frame_count = 1 (encoded as 0)
    pkt.push((header_orientation & 0x07) << 5);
    pkt.push(0x00); // r_hi4 = 0, group_idx_x = 0
    pkt.push(0x49); // x_groups = 1, hpp = 1, sw_enc = 1
    pkt.extend_from_slice(&[0x00, 0x00, 0x01, 0x01]); // s_ovf=0, pkg_ovf=0, f_pkt=1, f_tot=1
    pkt.push(5); // ext_len
    pkt.extend_from_slice(&[
        0x00,
        0x44,
        (frame_idx_hi & 0xff) as u8,
        ((frame_idx_hi >> 8) & 0x07) as u8,
        0x01,
    ]);
    // 1-section framed Annex-B payload: [BE16(len), BE16(0), annexb].
    pkt.extend_from_slice(&(annexb.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(annexb);
    pkt
}

#[test]
fn raw_wire_virtual_frame_with_non_unit_x_groups_updates_orientation() {
    // Raw protobuf bytes: field 1 (fps) = 15 (0x08 0x0f), field 3 (orientation) = 2 (0x18 0x02).
    // Header byte 15 carries x_groups = 2 instead of 0/1.
    let vf = raw_wire_vf_packet(1, 1000, 5, 2, &[0x08, 0x0f, 0x18, 0x02]);
    let vf_hdr = parse_rsm_packet_header(&vf).unwrap();
    assert!(vf_hdr.is_virtual_frame);
    assert_eq!(vf_hdr.x_groups, 2);
    assert_eq!(vf_hdr.pkg_seq, None);
    assert_eq!(vf_hdr.virtual_frame_orientation, Some(2));

    let slice = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x55, 0x66];
    let media = raw_wire_h265_media_packet(1, 2, 1, 1033, false, 5, &slice);

    let mut rx = RsmVideoReassembler::new();
    assert_eq!(rx.ingest(&vf).unwrap(), RsmIngestOutcome::Pending);
    let RsmIngestOutcome::Frame(frame) = rx.ingest(&media).unwrap() else {
        panic!("expected media frame");
    };
    assert_eq!(frame.orientation, 2);
    assert_eq!(
        VideoRotation::from_wire(frame.orientation, false),
        VideoRotation::Deg0
    );
}

#[test]
fn raw_wire_mid_call_orientation_cycle_updates_reassembled_frames() {
    let slice = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x11, 0x22];
    let mut rx = RsmVideoReassembler::new();
    let mut total_seq = 0u16;
    let mut media_seq = 0u16;
    let mut frame_idx = 0u16;
    let mut ts = 1000u32;

    for (vf_code, expected_rotation) in [
        (1u8, VideoRotation::Deg90),
        (2u8, VideoRotation::Deg0),
        (3u8, VideoRotation::Deg270),
        (4u8, VideoRotation::Deg180),
        (1u8, VideoRotation::Deg90),
    ] {
        total_seq += 1;
        // Raw protobuf: field 1 = 15, field 3 = vf_code.
        let vf = raw_wire_vf_packet(total_seq, ts, 5, 0, &[0x08, 0x0f, 0x18, vf_code]);
        assert_eq!(rx.ingest(&vf).unwrap(), RsmIngestOutcome::Pending);

        total_seq += 1;
        media_seq += 1;
        frame_idx += 1;
        ts += 66;
        // Regular media packets keep fixed workMode = 3 header orientation code 5.
        let media =
            raw_wire_h265_media_packet(frame_idx, total_seq, media_seq, ts, false, 5, &slice);
        let RsmIngestOutcome::Frame(frame) = rx.ingest(&media).unwrap() else {
            panic!("expected reassembled frame for orientation {vf_code}");
        };
        assert_eq!(frame.orientation, vf_code);
        assert_eq!(
            VideoRotation::from_wire(frame.orientation, false),
            expected_rotation
        );
    }
}

#[test]
fn raw_wire_explicit_zero_updates_and_absent_field3_preserves_orientation() {
    let slice = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x33, 0x44];
    let mut rx = RsmVideoReassembler::new();

    // Establish orientation = 2 via VF field 3 = 2.
    let vf_two = raw_wire_vf_packet(1, 1000, 5, 0, &[0x08, 0x0f, 0x18, 0x02]);
    assert_eq!(rx.ingest(&vf_two).unwrap(), RsmIngestOutcome::Pending);

    // A VF packet omitting field 3 (carrying only field 1 = 15) leaves prior orientation intact.
    let vf_omitted = raw_wire_vf_packet(2, 1033, 5, 0, &[0x08, 0x0f]);
    assert_eq!(
        parse_rsm_packet_header(&vf_omitted)
            .unwrap()
            .virtual_frame_orientation,
        None
    );
    assert_eq!(rx.ingest(&vf_omitted).unwrap(), RsmIngestOutcome::Pending);
    let f1 = raw_wire_h265_media_packet(1, 3, 1, 1066, false, 5, &slice);
    let RsmIngestOutcome::Frame(out1) = rx.ingest(&f1).unwrap() else {
        panic!("expected frame 1");
    };
    assert_eq!(out1.orientation, 2);

    // An explicit protobuf field 3 = 0 (`0x18 0x00`) updates orientation to 0 (90° CW in direct).
    let vf_zero = raw_wire_vf_packet(4, 1100, 5, 0, &[0x08, 0x0f, 0x18, 0x00]);
    assert_eq!(
        parse_rsm_packet_header(&vf_zero)
            .unwrap()
            .virtual_frame_orientation,
        Some(0)
    );
    assert_eq!(rx.ingest(&vf_zero).unwrap(), RsmIngestOutcome::Pending);
    let f2 = raw_wire_h265_media_packet(2, 5, 2, 1133, false, 5, &slice);
    let RsmIngestOutcome::Frame(out2) = rx.ingest(&f2).unwrap() else {
        panic!("expected frame 2");
    };
    assert_eq!(out2.orientation, 0);
    assert_eq!(
        VideoRotation::from_wire(out2.orientation, false),
        VideoRotation::Deg90
    );
}

#[test]
fn encoder_restart_with_workmode3_header_code_5_keeps_known_orientation() {
    let idr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa, 0xbb];
    let mut rx = RsmVideoReassembler::new();

    // Portrait workMode = 3 peer: VF at ts 1000 (code 1 = 90° CW), IDR index 40 at ts 1066,
    // then a restarted IDR index 1 at ts 1200, all carrying fixed media header code 5.
    let vf = raw_wire_vf_packet(1, 1000, 5, 0, &[0x08, 0x0f, 0x18, 0x01]);
    assert_eq!(rx.ingest(&vf).unwrap(), RsmIngestOutcome::Pending);
    let pre = raw_wire_h265_media_packet(40, 2, 1, 1066, true, 5, &idr);
    let RsmIngestOutcome::Frame(before) = rx.ingest(&pre).unwrap() else {
        panic!("expected pre-restart IDR");
    };
    assert_eq!(before.orientation, 1);
    assert_eq!(
        VideoRotation::from_wire(before.orientation, false),
        VideoRotation::Deg90
    );

    // Restarted IDR carries fixed media header code 5 (not a real orientation): `restart()`
    // must keep the last known orientation (1) rather than turning the picture sideways to 0°.
    let restarted = raw_wire_h265_media_packet(1, 3, 2, 1200, true, 5, &idr);
    let RsmIngestOutcome::Frame(after) = rx.ingest(&restarted).unwrap() else {
        panic!("expected post-restart IDR");
    };
    assert_eq!(after.orientation, 1);
    assert_eq!(
        VideoRotation::from_wire(after.orientation, false),
        VideoRotation::Deg90
    );

    // An unset media header code (0) across a later restart also preserves the known orientation.
    let restarted_unset = raw_wire_h265_media_packet(1, 4, 3, 2500, true, 0, &idr);
    let RsmIngestOutcome::Frame(after_unset) = rx.ingest(&restarted_unset).unwrap() else {
        panic!("expected second post-restart IDR");
    };
    assert_eq!(after_unset.orientation, 1);
}

#[test]
fn encoder_restart_with_explicit_header_orientation_clears_stale_virtual_frame() {
    let slice = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x77, 0x88];
    let idr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa, 0xbb];
    let mut rx = RsmVideoReassembler::new();

    // Stream starts with VF orientation = 2 and advances past frame index 32 + timestamp > 5000 ms.
    let vf_two = raw_wire_vf_packet(1, 10_000, 5, 0, &[0x08, 0x0f, 0x18, 0x02]);
    assert_eq!(rx.ingest(&vf_two).unwrap(), RsmIngestOutcome::Pending);
    let pre = raw_wire_h265_media_packet(40, 2, 1, 10_066, true, 5, &idr);
    let RsmIngestOutcome::Frame(before_restart) = rx.ingest(&pre).unwrap() else {
        panic!("expected pre-restart IDR");
    };
    assert_eq!(before_restart.orientation, 2);

    // Encoder restarts with low frame index (1), reset timestamp (100 ms), and an explicit
    // display orientation (1) in the media header before any new VF arrives: `restart()` clears
    // stale `vf_orientation = Some(2)` so the new IDR reports its explicit header orientation.
    let restarted = raw_wire_h265_media_packet(1, 3, 2, 100, true, 1, &idr);
    let RsmIngestOutcome::Frame(after_restart) = rx.ingest(&restarted).unwrap() else {
        panic!("expected post-restart IDR");
    };
    assert_eq!(after_restart.orientation, 1);

    // A subsequent VF packet on the restarted stream applies normally.
    let vf_three = raw_wire_vf_packet(4, 166, 5, 0, &[0x08, 0x0f, 0x18, 0x03]);
    assert_eq!(rx.ingest(&vf_three).unwrap(), RsmIngestOutcome::Pending);
    let post_p = raw_wire_h265_media_packet(2, 5, 3, 200, false, 5, &slice);
    let RsmIngestOutcome::Frame(after_vf) = rx.ingest(&post_p).unwrap() else {
        panic!("expected post-restart P-frame");
    };
    assert_eq!(after_vf.orientation, 3);
}

#[test]
fn encoder_restart_preserves_fresh_virtual_frame_sent_ahead_of_restarted_idr() {
    let idr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa, 0xbb];
    let mut rx = RsmVideoReassembler::new();

    // Pre-restart stream at frame 40, timestamp 10_066 ms with VF orientation = 2.
    let vf_old = raw_wire_vf_packet(1, 10_000, 5, 0, &[0x08, 0x0f, 0x18, 0x02]);
    assert_eq!(rx.ingest(&vf_old).unwrap(), RsmIngestOutcome::Pending);
    let pre = raw_wire_h265_media_packet(40, 2, 1, 10_066, true, 5, &idr);
    let RsmIngestOutcome::Frame(before) = rx.ingest(&pre).unwrap() else {
        panic!("expected pre-restart IDR");
    };
    assert_eq!(before.orientation, 2);

    // A fresh post-restart VF packet (orientation = 3, ts = 100 ms) immediately ahead of a
    // restarted IDR carrying an explicit header orientation (1) is preserved instead of cleared.
    let vf_new = raw_wire_vf_packet(3, 100, 5, 0, &[0x08, 0x0f, 0x18, 0x03]);
    assert_eq!(rx.ingest(&vf_new).unwrap(), RsmIngestOutcome::Pending);
    let restarted = raw_wire_h265_media_packet(1, 4, 2, 100, true, 1, &idr);
    let RsmIngestOutcome::Frame(after) = rx.ingest(&restarted).unwrap() else {
        panic!("expected post-restart IDR");
    };
    assert_eq!(after.orientation, 3);
    assert_eq!(
        VideoRotation::from_wire(after.orientation, false),
        VideoRotation::Deg270
    );
}

#[test]
fn encoder_restart_past_256_frames_clears_stale_vf_only_for_explicit_header() {
    let idr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaa, 0xbb];

    // Case 1: last completed frame is index 1000 with VF orientation 2, then a restarted IDR
    // arrives with index 1 (lag = 999 >= 256) and explicit header orientation 1.
    let mut rx = RsmVideoReassembler::new();
    let vf_two = raw_wire_vf_packet(1, 65_000, 5, 0, &[0x08, 0x0f, 0x18, 0x02]);
    assert_eq!(rx.ingest(&vf_two).unwrap(), RsmIngestOutcome::Pending);
    let pre = raw_wire_h265_media_packet(1000, 2, 1, 66_000, true, 5, &idr);
    let RsmIngestOutcome::Frame(before) = rx.ingest(&pre).unwrap() else {
        panic!("expected pre-restart IDR at index 1000");
    };
    assert_eq!(before.orientation, 2);

    let restarted = raw_wire_h265_media_packet(1, 3, 2, 67_000, true, 1, &idr);
    let RsmIngestOutcome::Frame(after) = rx.ingest(&restarted).unwrap() else {
        panic!("expected post-restart IDR at index 1");
    };
    assert_eq!(after.orientation, 1);
    assert_eq!(
        VideoRotation::from_wire(after.orientation, false),
        VideoRotation::Deg90
    );

    // Case 2: restarting from index 1000 with fixed media header code 5 must still keep the
    // known VF orientation (1) rather than flipping sideways.
    let mut rx_keep = RsmVideoReassembler::new();
    let vf_one = raw_wire_vf_packet(1, 65_000, 5, 0, &[0x08, 0x0f, 0x18, 0x01]);
    assert_eq!(rx_keep.ingest(&vf_one).unwrap(), RsmIngestOutcome::Pending);
    let pre_keep = raw_wire_h265_media_packet(1000, 2, 1, 66_000, true, 5, &idr);
    let RsmIngestOutcome::Frame(before_keep) = rx_keep.ingest(&pre_keep).unwrap() else {
        panic!("expected pre-restart IDR at index 1000");
    };
    assert_eq!(before_keep.orientation, 1);

    let restarted_fixed = raw_wire_h265_media_packet(1, 3, 2, 67_000, true, 5, &idr);
    let RsmIngestOutcome::Frame(after_keep) = rx_keep.ingest(&restarted_fixed).unwrap() else {
        panic!("expected post-restart IDR with fixed code 5");
    };
    assert_eq!(after_keep.orientation, 1);
    assert_eq!(
        VideoRotation::from_wire(after_keep.orientation, false),
        VideoRotation::Deg90
    );
}

#[test]
fn captured_desktop_virtual_frame_bytes_parse_and_set_upright_orientation() {
    // Captured kind-3 virtual-frame header (3-byte prefix + 21-byte EncFecHeader + 5-byte TLV)
    // and 39-byte protobuf tail from an official macOS WeChat 4.2.1 direct video call
    // (codec 0x00, member 0, stream 1, orientation field 3 = 2, no addresses or account data).
    const CAPTURED_HEADER: [u8; 29] = [
        0x00, 0x00, 0x08, 0x8b, 0x0c, 0x00, 0x03, 0x00, 0x00, 0x12, 0xc7, 0xf8, 0xea, 0x00, 0x00,
        0x07, 0xa0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x4c, 0x00, 0x08, 0x01,
    ];
    const CAPTURED_PROTO: [u8; 39] = [
        0x08, 0x18, 0x10, 0x00, 0x18, 0x02, 0x20, 0x01, 0x28, 0x00, 0x30, 0x00, 0x38, 0x00, 0x40,
        0x00, 0x48, 0x00, 0x50, 0xe5, 0xb8, 0x02, 0x58, 0xbd, 0xd3, 0x02, 0x60, 0x86, 0xce, 0x02,
        0x68, 0x00, 0x70, 0x00, 0x78, 0x00, 0x80, 0x01, 0x00,
    ];
    let mut vf = Vec::with_capacity(CAPTURED_HEADER.len() + 0x80 + CAPTURED_PROTO.len());
    vf.extend_from_slice(&CAPTURED_HEADER);
    vf.resize(CAPTURED_HEADER.len() + 0x80, 0);
    vf.extend_from_slice(&CAPTURED_PROTO);

    let hdr = parse_rsm_packet_header(&vf).unwrap();
    assert_eq!(hdr.codec, VideoWireCodec::Vcodec1);
    assert_eq!(hdr.member_id, 0);
    assert_eq!(hdr.stream_id, 1);
    assert!(hdr.is_virtual_frame);
    assert_eq!(hdr.orientation, 5);
    assert_eq!(hdr.x_groups, 1);
    assert_eq!(hdr.pkg_seq, None);
    assert_eq!(hdr.virtual_frame_orientation, Some(2));

    // Feed into reassembler followed by a media packet on the same member 0 / stream 1.
    let mut media = raw_wire_h265_media_packet(
        2,
        4,
        1,
        hdr.timestamp_ms.wrapping_add(40),
        false,
        5,
        &[0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x11, 0x22],
    );
    // Retarget the synthetic media packet to member 0 / stream 1 to match the captured VF.
    let mp_ms: u16 = 1u16 << 11;
    media[1..3].copy_from_slice(&mp_ms.to_le_bytes());

    let mut rx = RsmVideoReassembler::new();
    assert_eq!(rx.ingest(&vf).unwrap(), RsmIngestOutcome::Pending);
    let RsmIngestOutcome::Frame(frame) = rx.ingest(&media).unwrap() else {
        panic!("expected media frame after captured virtual frame");
    };
    assert_eq!(frame.orientation, 2);
    assert_eq!(
        VideoRotation::from_wire(frame.orientation, false),
        VideoRotation::Deg0
    );
}
