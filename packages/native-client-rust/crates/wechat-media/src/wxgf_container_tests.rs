use super::*;

/// A valid version-2 still: header, no atoms, one 5-byte frame header, one colour payload.
const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/static.wxgf");
/// The fixture's HEVC colour stream (VPS, SPS, PPS, IDR).
fn hevc() -> &'static [u8] {
    &FIXTURE[28..]
}

/// Header bytes (fields only, no picture data) of Saved stickers written by the official
/// Linux client 4.1.13.26: a version-0 animation (135x240, 44 frames, JBIG alpha, fixed
/// 100 ms stored as milliseconds, 768-byte palette) and a version-2 animation (220x150,
/// 9 frames, the same flags, its 100 ms stored as 10 centiseconds).
const OFFICIAL_V0_HEADER: &[u8] = &[
    0x77, 0x78, 0x67, 0x66, 0x14, 0x00, 0x00, 0x00, 0x87, 0x00, 0xf0, 0x00, 0x2b, 0x00, 0x00, 0x81,
    0x80, 0x32, 0x4c, 0x40,
];
const OFFICIAL_V2_HEADER: &[u8] = &[
    0x77, 0x78, 0x67, 0x66, 0x15, 0x00, 0x02, 0x00, 0xdc, 0x00, 0x96, 0x00, 0x08, 0x00, 0x00, 0x00,
    0x81, 0x80, 0x05, 0x4c, 0x40,
];

#[test]
fn official_headers_parse_to_their_fields() {
    let mut v0 = OFFICIAL_V0_HEADER.to_vec();
    v0.push(0);
    let header = header(&v0).unwrap();
    assert_eq!(
        (
            header.version,
            header.width,
            header.height,
            header.frame_count
        ),
        (0, 135, 240, 44)
    );
    assert!(header.has_alpha && header.fixed_duration && header.fixed_disposal);
    assert!(!header.progressive);
    assert_eq!((header.palette_len, header.len), (768, 20));

    let mut v2 = OFFICIAL_V2_HEADER.to_vec();
    v2.push(0);
    let header = super::header(&v2).unwrap();
    assert_eq!(
        (
            header.version,
            header.width,
            header.height,
            header.frame_count
        ),
        (2, 220, 150, 9)
    );
    assert!(header.has_alpha && header.fixed_duration && header.fixed_disposal);
    assert_eq!((header.palette_len, header.len), (768, 21));
}

#[derive(Clone, Copy)]
struct Shape {
    version: u16,
    frames: u16,
    alpha: bool,
    fixed_duration: bool,
    fixed_disposal: bool,
    palette_bits: Option<u8>,
    progressive: bool,
}

const STILL: Shape = Shape {
    version: 0,
    frames: 1,
    alpha: false,
    fixed_duration: true,
    fixed_disposal: true,
    palette_bits: None,
    progressive: false,
};

fn build_header(shape: Shape) -> Vec<u8> {
    let mut bits = Vec::new();
    let mut push = |value: u32, count: usize| {
        for shift in (0..count).rev() {
            bits.push((value >> shift) & 1 == 1);
        }
    };
    push(u32::from(shape.version), 16);
    push(32, 16);
    push(24, 16);
    push(u32::from(shape.frames - 1), 16);
    if shape.version >= 2 {
        push(u32::from(shape.progressive), 8);
    }
    push(0, 16);
    push(u32::from(shape.alpha), 1);
    if shape.alpha {
        push(1, 7);
    }
    push(u32::from(shape.fixed_duration), 1);
    if shape.fixed_duration {
        push(100, 16);
    }
    push(u32::from(shape.fixed_disposal), 1);
    if shape.fixed_disposal {
        push(0, 2);
    }
    push(u32::from(shape.palette_bits.is_some()), 1);
    if let Some(palette) = shape.palette_bits {
        push(u32::from(palette), 4);
    }
    let mut out = b"wxgf\0".to_vec();
    out.extend(bits.chunks(8).map(|chunk| {
        chunk
            .iter()
            .enumerate()
            .fold(0u8, |byte, (i, bit)| byte | (u8::from(*bit) << (7 - i)))
    }));
    out[4] = out.len() as u8;
    out
}

fn payload(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// One frame record for `shape`, with the given alpha and colour payloads.
fn record(out: &mut Vec<u8>, shape: Shape, alpha: &[u8], color: &[u8]) {
    if shape.version >= 2 {
        out.extend_from_slice(&[0, 0, 0, 0x7f, 0xff]);
    }
    if !shape.fixed_duration {
        out.extend_from_slice(&10u16.to_be_bytes());
    }
    if !shape.fixed_disposal {
        out.push(0);
    }
    if shape.alpha {
        payload(out, alpha);
    }
    if shape.version >= 2 && shape.progressive {
        out.push(1);
    }
    payload(out, color);
}

#[test]
fn fixture_is_a_version_2_still_and_trailing_bytes_are_ignored() {
    let container = read_frames(FIXTURE).unwrap();
    assert_eq!((container.header.width, container.header.height), (32, 24));
    assert_eq!(container.first.color, 28..FIXTURE.len());
    let mut with_trailer = FIXTURE.to_vec();
    with_trailer.extend_from_slice(b"opaque-wxgf-source-trailer");
    assert_eq!(
        read_frames(&with_trailer).unwrap().first.color,
        28..FIXTURE.len()
    );
}

#[test]
fn version_0_animation_with_alpha_and_palette_yields_frame_1_colour() {
    let shape = Shape {
        frames: 3,
        alpha: true,
        palette_bits: Some(2),
        ..STILL
    };
    let mut bytes = build_header(shape);
    bytes.extend_from_slice(&[0x11; 12]);
    let jbig_alpha = [0, 0, 1, 0, 0, 0, 0, 32, 0, 0, 0, 24];
    let color_start = bytes.len() + 4 + jbig_alpha.len() + 4;
    record(&mut bytes, shape, &jbig_alpha, hevc());
    record(&mut bytes, shape, &jbig_alpha, b"\0\0\0\x01\x02\x01\x00");
    record(&mut bytes, shape, &jbig_alpha, b"");
    let container = read_frames(&bytes).unwrap();
    assert_eq!(container.header.frame_count, 3);
    assert_eq!(
        container.first.color,
        color_start..color_start + hevc().len()
    );
    assert!(container.first.alpha.is_some());
    // A truncated last record is reported.
    assert_eq!(
        read_frames(&bytes[..bytes.len() - 1])
            .err()
            .unwrap()
            .to_string(),
        "wxgf_invalid"
    );
}

#[test]
fn an_hevc_alpha_stream_larger_than_the_colour_is_never_chosen() {
    let shape = Shape {
        alpha: true,
        ..STILL
    };
    let mut alpha = hevc().to_vec();
    alpha.extend_from_slice(hevc());
    let mut bytes = build_header(shape);
    let alpha_start = bytes.len() + 4;
    record(&mut bytes, shape, &alpha, hevc());
    let first = read_frames(&bytes).unwrap().first;
    assert_eq!(first.alpha, Some(alpha_start..alpha_start + alpha.len()));
    assert_eq!(&bytes[first.color], hevc());
}

#[test]
fn per_frame_durations_disposals_and_version_1_records() {
    for version in [0, 1] {
        let shape = Shape {
            version,
            frames: 2,
            fixed_duration: false,
            fixed_disposal: false,
            ..STILL
        };
        let mut bytes = build_header(shape);
        record(&mut bytes, shape, b"", hevc());
        record(&mut bytes, shape, b"", b"");
        let container = read_frames(&bytes).unwrap();
        assert_eq!(container.header.progressive, version == 1);
        assert_eq!(&bytes[container.first.color], hevc());
    }
}

fn v2_with_atoms(atoms: &[u8], shape: Shape) -> Vec<u8> {
    let mut bytes = build_header(shape);
    bytes.extend_from_slice(atoms);
    record(&mut bytes, shape, b"", hevc());
    bytes
}

#[test]
fn version_2_atoms_and_frame_headers_are_skipped() {
    let shape = Shape {
        version: 2,
        palette_bits: Some(0),
        ..STILL
    };
    // Palette (1, short length) and colour mode (3, atom version 2) atoms.
    let atoms = [1, 0, 3, 0xaa, 0xbb, 0xcc, 3, 2, 2, 0xc7, 0xbe];
    let bytes = v2_with_atoms(&atoms, shape);
    assert_eq!(&bytes[read_frames(&bytes).unwrap().first.color], hevc());
    // u16 and i32 atom lengths, and an extended atom ID.
    let atoms = [
        0xff, 0x01, 0x00, 0, 0, 0, 2, 9, 9, 6, 0, 1, 0, 0, 0, 2, 0, 80,
    ];
    let bytes = v2_with_atoms(
        &atoms,
        Shape {
            version: 3,
            ..shape
        },
    );
    assert!(read_frames(&bytes).is_ok());
    // A colour VVC atom with mode 0 still means HEVC.
    let bytes = v2_with_atoms(&[9, 0, 5, 0, 0, 0, 0, 0], shape);
    assert!(read_frames(&bytes).is_ok());
    // 9- and 13-byte frame headers and the progressive skip byte.
    for (tag, extra) in [(0u16, 4usize), (1, 8)] {
        let progressive = Shape {
            progressive: true,
            ..shape
        };
        let mut bytes = build_header(progressive);
        bytes.extend_from_slice(&[0, 0, 0]);
        bytes.extend_from_slice(&tag.to_be_bytes());
        bytes.extend(std::iter::repeat_n(0, extra));
        bytes.push(1);
        payload(&mut bytes, hevc());
        assert_eq!(&bytes[read_frames(&bytes).unwrap().first.color], hevc());
    }
}

#[test]
fn grid_and_vvc_images_are_valid_but_not_previewed() {
    let shape = Shape {
        version: 4,
        ..STILL
    };
    for atoms in [
        vec![2, 0, 9, 0, 32, 0, 24, 0, 16, 0, 24, 2],
        vec![11, 0, 3, 0, 0, 0],
        vec![9, 0, 5, 1, 0, 0, 0, 0],
    ] {
        let bytes = v2_with_atoms(&atoms, shape);
        assert!(matches!(read(&bytes), Ok(Layout::Unsupported)), "{atoms:?}");
        let inspected = crate::inspect_image(&bytes).unwrap();
        assert_eq!((inspected.width, inspected.height), (32, 24));
        assert_eq!(
            read_frames(&bytes).err().unwrap().to_string(),
            "wxgf_unsupported",
            "{atoms:?}"
        );
        assert_eq!(
            wxgf_hevc_still(&bytes).err().unwrap().to_string(),
            "wxgf_unsupported"
        );
    }
    // A zero-length VVC atom is not mistaken for a mode byte from the next atom.
    let bytes = v2_with_atoms(&[9, 0, 0, 0, 0, 3, 0, 2, 0, 1], shape);
    assert!(matches!(read(&bytes), Ok(Layout::Frames(_))));
}

#[test]
fn rejected_atoms_and_endless_atom_streams_are_invalid() {
    let shape = Shape {
        version: 4,
        ..STILL
    };
    for atoms in [
        vec![7, 0, 2, 0, 0],
        vec![3, 6, 2, 0, 0],
        vec![3, 0, 1, 0x7f, 0xff, 0xff, 0xff],
    ] {
        assert_eq!(
            read_frames(&v2_with_atoms(&atoms, shape))
                .err()
                .unwrap()
                .to_string(),
            "wxgf_invalid",
            "{atoms:?}"
        );
    }
    let endless: Vec<u8> = std::iter::repeat_n([3u8, 0, 2, 0, 1], 257)
        .flatten()
        .collect();
    assert_eq!(
        read_frames(&v2_with_atoms(&endless, shape))
            .err()
            .unwrap()
            .to_string(),
        "wxgf_partition_limit"
    );
}

#[test]
fn malformed_frame_headers_lengths_and_versions_are_rejected() {
    let shape = Shape {
        version: 2,
        ..STILL
    };
    let good = v2_with_atoms(&[], shape);
    let at = build_header(shape).len();
    for (offset, value) in [(0, 1u8), (1, 6), (2, 4)] {
        let mut bytes = good.clone();
        bytes[at + offset] = value;
        assert!(
            read_frames(&bytes).is_err(),
            "frame header byte {offset} = {value}"
        );
    }
    for length in [-1i32, i32::MAX] {
        let mut bytes = good.clone();
        bytes[at + 5..at + 9].copy_from_slice(&length.to_be_bytes());
        assert!(read_frames(&bytes).is_err());
    }
    let mut version_6 = good.clone();
    version_6[6] = 6;
    assert_eq!(
        read_frames(&version_6).err().unwrap().to_string(),
        "wxgf_invalid"
    );
    for cut in [0, 4, 14, at, at + 7, good.len() - 1] {
        assert!(read_frames(&good[..cut]).is_err(), "cut at {cut}");
    }
    for header_len in [0u8, 4, 14, 255] {
        let mut bytes = good.clone();
        bytes[4] = header_len;
        assert!(read_frames(&bytes).is_err(), "header length {header_len}");
    }
}

#[test]
fn dimensions_frame_count_and_size_are_bounded() {
    let mut wide = FIXTURE.to_vec();
    wide[7..9].copy_from_slice(&4097u16.to_be_bytes());
    assert_eq!(
        read_frames(&wide).err().unwrap().to_string(),
        "image_decode_limit"
    );
    // The header claims 65,536 frames; the walk stops at the first missing record.
    let mut many = FIXTURE.to_vec();
    many[11..13].copy_from_slice(&u16::MAX.to_be_bytes());
    assert_eq!(
        read_frames(&many).err().unwrap().to_string(),
        "wxgf_invalid"
    );
    let mut oversized = FIXTURE.to_vec();
    oversized.resize(MAX_IMAGE_BYTES + 1, 0);
    assert_eq!(
        read_frames(&oversized).err().unwrap().to_string(),
        "image_size_limit"
    );
}

#[test]
fn first_frame_needs_parameter_sets_and_bounded_nal_units() {
    let mut no_sps = Vec::new();
    no_sps.extend_from_slice(b"\0\0\0\x01\x40\x01\x0c\0\0\0\x01\x26\x01\x80");
    assert!(validate_hevc(&no_sps).is_err());
    let mut stream = Vec::new();
    for _ in 0..=MAX_NAL_UNITS {
        stream.extend_from_slice(b"\0\0\0\x01\x40\x01\x0c");
    }
    assert_eq!(
        validate_hevc(&stream).unwrap_err().to_string(),
        "wxgf_partition_limit"
    );
    let shape = STILL;
    let mut three_byte = build_header(shape);
    let mut color = hevc().to_vec();
    color.remove(0);
    record(&mut three_byte, shape, b"", &color);
    assert!(read_frames(&three_byte).is_ok());
}

#[test]
fn hevc_still_returns_parameter_sets_and_the_first_key_picture() {
    let still = wxgf_hevc_still(FIXTURE).unwrap();
    assert_eq!((still.width, still.height), (32, 24));
    assert_eq!(still.parameter_sets.len(), 3);
    assert!(!still.slices.is_empty());
    assert!(still.slices.iter().all(|nal| (nal[0] >> 1) & 0x3f <= 21));

    // A dependent picture after the key picture is not part of the still.
    let shape = Shape { frames: 1, ..STILL };
    let mut color = hevc().to_vec();
    color.extend_from_slice(b"\0\0\0\x01\x02\x01\x80");
    let mut bytes = build_header(shape);
    record(&mut bytes, shape, b"", &color);
    assert_eq!(
        wxgf_hevc_still(&bytes).unwrap().slices.len(),
        still.slices.len()
    );
}

/// Record framing values (frame headers and payload lengths) copied from the official
/// version-2 sticker above, with synthetic payloads of those lengths: the walk must end
/// exactly at the last record, as it does on the real file.
#[test]
fn official_version_2_record_framing_is_walked_to_the_end() {
    const RECORDS: [(u16, i32); 9] = [
        (4411, 4300),
        (4397, 4286),
        (111, 0),
        (3839, 3728),
        (111, 0),
        (3825, 3714),
        (111, 0),
        (4051, 3940),
        (111, 0),
    ];
    let mut bytes = OFFICIAL_V2_HEADER.to_vec();
    bytes.extend_from_slice(&[1, 0, 0, 0x03, 0x00]);
    bytes.extend(std::iter::repeat_n(0, 768));
    bytes.extend_from_slice(&[3, 2, 2, 0xc7, 0xbe]);
    for (index, (record_len, color_len)) in RECORDS.into_iter().enumerate() {
        let start = bytes.len();
        bytes.extend_from_slice(&[0, 0, 0]);
        bytes.extend_from_slice(&record_len.to_be_bytes());
        payload(&mut bytes, &[0x5a; 98]);
        let mut color = if index == 0 {
            hevc().to_vec()
        } else {
            Vec::new()
        };
        color.resize(color_len as usize, 0);
        payload(&mut bytes, &color);
        assert_eq!(bytes.len() - start, usize::from(record_len));
    }
    let container = read_frames(&bytes).unwrap();
    assert_eq!(container.end, bytes.len());
    assert_eq!(container.first.alpha.as_ref().unwrap().len(), 98);
    assert_eq!(container.first.color.len(), 4300);
}

#[test]
fn hevc_still_needs_a_key_picture_and_all_parameter_sets() {
    let shape = STILL;
    // VPS, SPS, PPS then only a dependent (TRAIL_R) picture.
    let mut no_key = hevc().to_vec();
    let idr = no_key
        .windows(4)
        .position(|w| w[..3] == *b"\0\0\x01" && (16..=21).contains(&((w[3] >> 1) & 0x3f)))
        .unwrap();
    no_key[idr + 3] = 0x02;
    let mut bytes = build_header(shape);
    record(&mut bytes, shape, b"", &no_key);
    assert_eq!(
        wxgf_hevc_still(&bytes).err().unwrap().to_string(),
        "wxgf_key_picture_missing"
    );
}

/// Main's old synthetic fixture put a length prefix where the version-2 frame header goes.
/// The old reader stored such files, so inspection still accepts them from the header;
/// the still and preview refuse them.
#[test]
fn inspection_accepts_a_valid_header_whose_records_do_not_parse() {
    let mut old_layout = FIXTURE[..19].to_vec();
    old_layout[16..19].copy_from_slice(&[0, 0, 0]);
    payload(&mut old_layout, hevc());
    let inspected = crate::inspect_image(&old_layout).unwrap();
    assert_eq!((inspected.width, inspected.height), (32, 24));
    assert_eq!(
        read_frames(&old_layout).err().unwrap().to_string(),
        "wxgf_invalid"
    );
    assert!(wxgf_hevc_still(&old_layout).is_err());
    // A bad header is still refused.
    let mut bad = old_layout.clone();
    bad[6] = 6;
    assert!(crate::inspect_image(&bad).is_err());
}
