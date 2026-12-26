//! Annex-B parameter-set extraction, ITU-T H.264/H.265 SPS picture-size parsing,
//! and orientation-independent receive video dimension bounds.
use crate::call_types::{CallVideoCodec, CallVideoFormat};
use wechat_call_contracts::video_sps;
use wechat_calls::video_codec::VideoCodec;

fn to_call_codec(codec: VideoCodec) -> CallVideoCodec {
    match codec {
        VideoCodec::H264 => CallVideoCodec::H264,
        VideoCodec::H265 => CallVideoCodec::H265,
        VideoCodec::Jpeg => CallVideoCodec::Jpeg,
    }
}

pub(super) fn extract_codec_config_nalus(codec: VideoCodec, annexb: &[u8]) -> Option<Vec<u8>> {
    video_sps::extract_codec_config_nalus(to_call_codec(codec), annexb)
}

pub(super) fn contains_sps_nalu(codec: VideoCodec, annexb: &[u8]) -> bool {
    video_sps::contains_sps_nalu(to_call_codec(codec), annexb)
}

pub(super) fn sequence_picture_sizes(codec: VideoCodec, annexb: &[u8]) -> Option<Vec<(u32, u32)>> {
    video_sps::sequence_picture_sizes(to_call_codec(codec), annexb)
}

pub(super) fn sequence_picture_size(codec: VideoCodec, annexb: &[u8]) -> Option<(u32, u32)> {
    video_sps::sequence_picture_size(to_call_codec(codec), annexb)
}

pub(super) fn sequence_edge_envelope(codec: VideoCodec, annexb: &[u8]) -> Option<(u32, u32)> {
    video_sps::sequence_edge_envelope(to_call_codec(codec), annexb)
}

/// Whether a cropped picture of `size` fits within `format`'s orientation-independent
/// long/short edge bounds.
pub(super) fn fits_video_bounds(size: (u32, u32), format: CallVideoFormat) -> bool {
    let long = size.0.max(size.1);
    let short = size.0.min(size.1);
    let max_long = u32::from(format.max_width.max(format.max_height));
    let max_short = u32::from(format.max_width.min(format.max_height));
    long <= max_long && short <= max_short
}

/// Whether a decoder whose output has size `shown` has to be started again to show pictures of
/// size `new`. FFmpeg scales its output to the first picture size, which loses detail when the
/// picture grows and distorts it when it turns. A smaller picture that isn't turned keeps the
/// decoder, so a sender that changes between two sizes doesn't restart it each time.
pub(super) fn needs_new_decoder(shown: (u32, u32), new: (u32, u32)) -> bool {
    new.0 > shown.0 || new.1 > shown.1 || (new.0 > new.1) != (shown.0 > shown.1)
}
