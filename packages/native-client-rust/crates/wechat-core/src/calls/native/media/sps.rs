//! Annex-B parameter-set extraction, ITU-T H.264/H.265 SPS picture-size parsing,
//! and orientation-independent receive video dimension bounds.
use crate::call_types::CallVideoFormat;
use wechat_calls::video_codec::VideoCodec;

/// Whether a cropped picture of `size` fits within `format`'s orientation-independent
/// long/short edge bounds.
pub(super) fn fits_video_bounds(size: (u32, u32), format: CallVideoFormat) -> bool {
    let long = size.0.max(size.1);
    let short = size.0.min(size.1);
    let max_long = u32::from(format.max_width.max(format.max_height));
    let max_short = u32::from(format.max_width.min(format.max_height));
    long <= max_long && short <= max_short
}

fn is_sps_header(codec: VideoCodec, header: u8) -> bool {
    match codec {
        VideoCodec::H265 => (header >> 1) & 0x3f == 33,
        VideoCodec::H264 => header & 0x1f == 7,
        VideoCodec::Jpeg => false,
    }
}

/// Extract codec parameter-set NALUs (`VPS`/`SPS`/`PPS` for H.265, `SPS`/`PPS` for H.264)
/// from an Annex-B access unit so later IDR keyframes without inline headers can still
/// initialize the FFmpeg decoder.
pub(super) fn extract_codec_config_nalus(codec: VideoCodec, annexb: &[u8]) -> Option<Vec<u8>> {
    extract_nalus(annexb, |header| match codec {
        VideoCodec::H265 => matches!((header >> 1) & 0x3f, 32..=34),
        VideoCodec::H264 => matches!(header & 0x1f, 7 | 8),
        VideoCodec::Jpeg => false,
    })
}

/// Whether `annexb` carries at least one sequence parameter set NALU for `codec`.
pub(super) fn contains_sps_nalu(codec: VideoCodec, annexb: &[u8]) -> bool {
    let mut found = false;
    for_each_nalu(annexb, |nalu| {
        if let Some(&header) = nalu.first() {
            if is_sps_header(codec, header) {
                found = true;
            }
        }
    });
    found
}

/// Maximum total horizontal or vertical conformance/frame crop accepted for
/// passthrough bounds admission. Standard macroblock (16px) and HEVC CTU (64px)
/// alignment padding stays well below this limit while blocking pathological
/// coded-picture sizes cropped down to a tiny window.
const MAX_SPS_CROP_PIXELS: u32 = 127;

/// Cropped picture sizes `(width, height)` parsed from every sequence parameter set
/// NALU in an Annex-B access unit. Returns `None` if no SPS is present or any SPS
/// cannot be parsed cleanly.
pub(super) fn sequence_picture_sizes(codec: VideoCodec, annexb: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut sizes = Vec::new();
    let mut parse_failed = false;
    for_each_nalu(annexb, |nalu| {
        let Some(&header) = nalu.first() else {
            return;
        };
        if !is_sps_header(codec, header) {
            return;
        }
        let parsed = match codec {
            VideoCodec::H264 => parse_h264_sps_size(nalu),
            VideoCodec::H265 => parse_h265_sps_size(nalu),
            VideoCodec::Jpeg => None,
        };
        match parsed {
            Some(size) => sizes.push(size),
            None => parse_failed = true,
        }
    });
    if parse_failed || sizes.is_empty() {
        None
    } else {
        Some(sizes)
    }
}

/// Cropped picture size `(width, height)` parsed from the sequence parameter set(s)
/// of an Annex-B access unit, preserving orientation. Returns `None` if no SPS is
/// present or any SPS cannot be parsed cleanly.
pub(super) fn sequence_picture_size(codec: VideoCodec, annexb: &[u8]) -> Option<(u32, u32)> {
    sequence_picture_sizes(codec, annexb)?
        .into_iter()
        .max_by_key(|&(w, h)| (w.max(h), w.min(h)))
}

/// Componentwise `(max_long, max_short)` edge envelope across every SPS in `annexb`.
/// Passing [`fits_video_bounds`] on this envelope is equivalent to every SPS in the
/// access unit fitting within the track's edge limits. Returns `None` if no SPS is
/// present or any SPS cannot be parsed cleanly.
pub(super) fn sequence_edge_envelope(codec: VideoCodec, annexb: &[u8]) -> Option<(u32, u32)> {
    let sizes = sequence_picture_sizes(codec, annexb)?;
    let mut max_long = 0u32;
    let mut max_short = 0u32;
    for (w, h) in sizes {
        max_long = max_long.max(w.max(h));
        max_short = max_short.max(w.min(h));
    }
    Some((max_long, max_short))
}

fn parse_h264_sps_size(nalu: &[u8]) -> Option<(u32, u32)> {
    if nalu.first().is_none_or(|&b| b & 0x80 != 0) {
        return None;
    }
    let mut bits = SequenceBits::new(nalu);
    bits.skip(8)?; // NAL header
    let profile = bits.read(8)?;
    bits.skip(16)?; // constraint flags and level
    bits.ue()?; // seq_parameter_set_id
    let mut chroma_format_idc = 1u32;
    let mut separate_colour_plane_flag = 0u32;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = bits.ue()?;
        if chroma_format_idc > 3 {
            return None;
        }
        if chroma_format_idc == 3 {
            separate_colour_plane_flag = bits.read(1)?;
        }
        bits.ue()?; // bit_depth_luma_minus8
        bits.ue()?; // bit_depth_chroma_minus8
        bits.skip(1)?; // qpprime_y_zero_transform_bypass_flag
        if bits.read(1)? == 1 {
            let count = if chroma_format_idc != 3 { 8 } else { 12 };
            for i in 0..count {
                if bits.read(1)? == 1 {
                    skip_h264_scaling_list(&mut bits, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.ue()?; // log2_max_frame_num_minus4
    match bits.ue()? {
        0 => {
            bits.ue()?;
        }
        1 => {
            bits.skip(1)?; // delta_pic_order_always_zero_flag
            bits.se()?; // offset_for_non_ref_pic
            bits.se()?; // offset_for_top_to_bottom_field
            let cycle_len = bits.ue()?;
            if cycle_len > 255 {
                return None;
            }
            for _ in 0..cycle_len {
                bits.se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    bits.ue()?; // max_num_ref_frames
    bits.skip(1)?; // gaps_in_frame_num_value_allowed_flag
    let coded_width = bits.ue()?.checked_add(1)?.checked_mul(16)?;
    let map_height = bits.ue()?.checked_add(1)?.checked_mul(16)?;
    let frames_only = bits.read(1)?;
    let coded_height = map_height.checked_mul(2 - frames_only)?;
    if frames_only == 0 {
        bits.skip(1)?; // mb_adaptive_frame_field_flag
    }
    bits.skip(1)?; // direct_8x8_inference_flag
    let (width, height) = if bits.read(1)? == 1 {
        let left = bits.ue()?;
        let right = bits.ue()?;
        let top = bits.ue()?;
        let bottom = bits.ue()?;
        let chroma_array_type = if separate_colour_plane_flag == 0 {
            chroma_format_idc
        } else {
            0
        };
        let (crop_unit_x, crop_unit_y) = if chroma_array_type == 0 {
            (1u32, 2 - frames_only)
        } else {
            let sub_width_c = if matches!(chroma_array_type, 1 | 2) {
                2
            } else {
                1
            };
            let sub_height_c = if chroma_array_type == 1 { 2 } else { 1 };
            (sub_width_c, sub_height_c * (2 - frames_only))
        };
        let crop_x = crop_unit_x.checked_mul(left.checked_add(right)?)?;
        let crop_y = crop_unit_y.checked_mul(top.checked_add(bottom)?)?;
        if crop_x > MAX_SPS_CROP_PIXELS || crop_y > MAX_SPS_CROP_PIXELS {
            return None;
        }
        (
            coded_width.checked_sub(crop_x)?,
            coded_height.checked_sub(crop_y)?,
        )
    } else {
        (coded_width, coded_height)
    };
    (width > 0 && height > 0).then_some((width, height))
}

fn skip_h264_scaling_list(bits: &mut SequenceBits, size: usize) -> Option<()> {
    let mut last_scale = 8i32;
    let mut next_scale = 8i32;
    for _ in 0..size {
        if next_scale != 0 {
            let delta = bits.se()?;
            next_scale = last_scale.checked_add(delta)?.rem_euclid(256);
        }
        if next_scale != 0 {
            last_scale = next_scale;
        }
    }
    Some(())
}

fn parse_h265_sps_size(nalu: &[u8]) -> Option<(u32, u32)> {
    // Reject non-zero forbidden_zero_bit or nuh_layer_id > 0 (Annex F multilayer SPS
    // uses a different RBSP layout after sps_seq_parameter_set_id).
    if nalu.len() < 2 || (nalu[0] & 0x81) != 0 || (nalu[1] & 0xf8) != 0 {
        return None;
    }
    let mut bits = SequenceBits::new(nalu);
    bits.skip(16 + 4)?; // NAL header and VPS id
    let max_sub_layers_minus1 = bits.read(3)? as usize;
    if max_sub_layers_minus1 > 6 {
        return None;
    }
    bits.skip(1 + 88 + 8)?; // temporal nesting flag, general profile and level
    if max_sub_layers_minus1 > 0 {
        let mut profile_present = [false; 7];
        let mut level_present = [false; 7];
        for i in 0..max_sub_layers_minus1 {
            profile_present[i] = bits.read(1)? == 1;
            level_present[i] = bits.read(1)? == 1;
        }
        bits.skip((8 - max_sub_layers_minus1) * 2)?; // reserved_zero_2bits
        for i in 0..max_sub_layers_minus1 {
            if profile_present[i] {
                bits.skip(88)?;
            }
            if level_present[i] {
                bits.skip(8)?;
            }
        }
    }
    bits.ue()?; // sps_seq_parameter_set_id
    let chroma_format_idc = bits.ue()?;
    if chroma_format_idc > 3 {
        return None;
    }
    if chroma_format_idc == 3 {
        bits.skip(1)?; // separate_colour_plane_flag
    }
    let coded_width = bits.ue()?;
    let coded_height = bits.ue()?;
    let (width, height) = if bits.read(1)? == 1 {
        let left = bits.ue()?;
        let right = bits.ue()?;
        let top = bits.ue()?;
        let bottom = bits.ue()?;
        let sub_width_c = if matches!(chroma_format_idc, 1 | 2) {
            2u32
        } else {
            1u32
        };
        let sub_height_c = if chroma_format_idc == 1 { 2u32 } else { 1u32 };
        let crop_x = sub_width_c.checked_mul(left.checked_add(right)?)?;
        let crop_y = sub_height_c.checked_mul(top.checked_add(bottom)?)?;
        if crop_x > MAX_SPS_CROP_PIXELS || crop_y > MAX_SPS_CROP_PIXELS {
            return None;
        }
        (
            coded_width.checked_sub(crop_x)?,
            coded_height.checked_sub(crop_y)?,
        )
    } else {
        (coded_width, coded_height)
    };
    (width > 0 && height > 0).then_some((width, height))
}

/// Reads a parameter set's bits without its emulation prevention bytes.
struct SequenceBits {
    bytes: Vec<u8>,
    position: usize,
}

impl SequenceBits {
    fn new(nalu: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(nalu.len());
        let mut zeros = 0;
        for &byte in nalu {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            bytes.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        Self { bytes, position: 0 }
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.position = self.position.checked_add(count)?;
        (self.position <= self.bytes.len() * 8).then_some(())
    }

    /// `count` bits, at most 31.
    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.bytes.get(self.position / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.position % 8)) & 1);
            self.position += 1;
        }
        Some(value)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 24 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }

    fn se(&mut self) -> Option<i32> {
        let code = self.ue()?;
        let mag = i32::try_from(code.div_ceil(2)).ok()?;
        Some(if code % 2 == 1 { mag } else { -mag })
    }
}

/// Whether a decoder whose output has size `shown` has to be started again to show pictures of
/// size `new`. FFmpeg scales its output to the first picture size, which loses detail when the
/// picture grows and distorts it when it turns. A smaller picture that isn't turned keeps the
/// decoder, so a sender that changes between two sizes doesn't restart it each time.
pub(super) fn needs_new_decoder(shown: (u32, u32), new: (u32, u32)) -> bool {
    new.0 > shown.0 || new.1 > shown.1 || (new.0 > new.1) != (shown.0 > shown.1)
}

fn start_code_len(annexb: &[u8], i: usize) -> usize {
    if i + 3 <= annexb.len() && annexb[i] == 0 && annexb[i + 1] == 0 {
        if annexb[i + 2] == 1 {
            return 3;
        }
        if i + 4 <= annexb.len() && annexb[i + 2] == 0 && annexb[i + 3] == 1 {
            return 4;
        }
    }
    0
}

fn for_each_nalu<'a>(annexb: &'a [u8], mut visit: impl FnMut(&'a [u8])) {
    let mut i = 0usize;
    let mut prev: Option<usize> = None;
    while i + 3 <= annexb.len() {
        let sc_len = start_code_len(annexb, i);
        if sc_len > 0 {
            if let Some(body_start) = prev {
                if body_start < i {
                    visit(&annexb[body_start..i]);
                }
            }
            prev = Some(i + sc_len);
            i += sc_len;
        } else {
            i += 1;
        }
    }
    if let Some(body_start) = prev {
        if body_start < annexb.len() {
            visit(&annexb[body_start..]);
        }
    }
}

/// Extract the NALUs whose first header byte `wanted` accepts, with their start codes.
fn extract_nalus(annexb: &[u8], wanted: impl Fn(u8) -> bool) -> Option<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= annexb.len() {
        let sc_len = start_code_len(annexb, i);
        if sc_len > 0 {
            starts.push((i, sc_len));
            i += sc_len;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for idx in 0..starts.len() {
        let (start, sc_len) = starts[idx];
        let end = starts.get(idx + 1).map_or(annexb.len(), |&(next, _)| next);
        if start + sc_len >= end {
            continue;
        }
        if wanted(annexb[start + sc_len]) {
            out.extend_from_slice(&annexb[start..end]);
        }
    }
    (!out.is_empty()).then_some(out)
}
