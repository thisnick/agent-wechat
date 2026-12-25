//! Call request advertisements for this implementation.
use super::*;
use wechat_protocol::{
    calls::voice_offer::{VideoOfferOptions, VoiceOffer},
    crypto,
};

/// Independent Linux SDK metadata for the selected direct voice subset. It
/// advertises our supported codec/layout, not another client's copied identity.
/// Only returned current capabilities determine whether media may start.
pub fn independent_voice_parameters() -> Result<VoiceParameters> {
    build_parameters(None, false)
}

/// Independent Linux SDK metadata advertising Opus audio together with standard
/// H.265/HEVC and H.264/AVC video codecs at HD tiers (1920 long edge for direct calls,
/// 640 for conferences).
pub fn independent_video_parameters(conference: bool) -> Result<VoiceParameters> {
    build_parameters(
        Some(VideoOfferOptions {
            hevc: true,
            h264: true,
            video_flags: if conference { 100 } else { 178 },
        }),
        conference,
    )
}

fn build_parameters(video: Option<VideoOfferOptions>, conference: bool) -> Result<VoiceParameters> {
    let major = env!("CARGO_PKG_VERSION_MAJOR").parse::<u8>()?;
    let minor = env!("CARGO_PKG_VERSION_MINOR").parse::<u8>()?;
    let patch = env!("CARGO_PKG_VERSION_PATCH").parse::<u8>()?;
    let version = i32::from_be_bytes([major, minor, patch, 0]);
    let offer = match video {
        Some(options) if !conference => {
            VoiceOffer::from_owned_random_video_hd(version, crypto::random::<32>()?, options)?
        }
        Some(options) => {
            VoiceOffer::from_owned_random_video(version, crypto::random::<32>()?, options)?
        }
        None => VoiceOffer::from_owned_random(version, crypto::random::<32>()?)?,
    };
    let sdk = offer.sdk_info().to_vec();
    let group = p::message(&[
        p::bytes(1, b"wechat"),
        p::uint(2, 0),
        p::bytes(3, b"voip-2p"),
        p::bytes(4, &[]),
        p::uint(5, 1),
        p::bytes(6, &[]),
        p::uint(7, 0),
    ])?;
    let device = p::message(&[
        p::bytes(1, b"agent-wechat"),
        p::bytes(2, b"native"),
        p::bytes(3, env!("CARGO_PKG_VERSION").as_bytes()),
        p::bytes(4, &[]),
        p::bytes(5, b"agent-wechat"),
        p::uint(
            7,
            std::thread::available_parallelism().map_or(1, usize::from) as u64,
        ),
        p::uint(
            8,
            if video.is_some() && !conference {
                3000
            } else {
                1500
            },
        ),
        p::bytes(9, std::env::consts::ARCH.as_bytes()),
    ])?;
    Ok(VoiceParameters {
        sdk,
        group,
        device,
        engine_capability: offer.engine_advertisement().to_vec(),
        channel_capability: offer.advertised_channel_identity().to_vec(),
        network_type: if video.is_some() { 4 } else { 0 },
        sim_type: if video.is_some() { 65_536 } else { 0 },
        video_length: if video.is_some() {
            if conference {
                640
            } else {
                1920
            }
        } else {
            0
        },
        video_ratio: if video.is_some() {
            if conference {
                2
            } else {
                178
            }
        } else {
            0
        },
        nics: vec![],
        cloud_device_id: b"Ldeviceid".to_vec(),
        app_config_version: 1,
    })
}

/// Extract the server-returned direct-video decoder/encoder capability masks and,
/// when `WX_CALL_VIDEO_TRACE=1`, log them together with the rotation parameter
/// (`field 36`) once per call.
pub(super) fn direct_video_cap_masks(engine: &[u8]) -> (u32, u32) {
    let dec_mask = engine_video_dec_cap_mask(engine);
    let enc_mask = engine_video_enc_mask(engine);
    if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
        eprintln!(
            "{}",
            format_direct_video_cap_trace(engine, dec_mask, enc_mask)
        );
    }
    (dec_mask, enc_mask)
}

fn format_direct_video_cap_trace(engine: &[u8], dec_mask: u32, enc_mask: u32) -> String {
    let rotate_param = fields(engine)
        .ok()
        .and_then(|ef| number(&ef, 36, None).ok())
        .and_then(|v| u32::try_from(v).ok());
    format!(
        "[wechat-call-video] direct cap dec_mask=0x{dec_mask:08x} enc_mask=0x{enc_mask:08x} rotate_param={rotate_param:?}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_direct_video_cap_trace_distinguishes_absent_zero_and_one_rotate_param() {
        // Raw engine capability bytes with field 2 (enc_mask = 0x1d) and field 33 (dec_mask = 0x1c),
        // without field 36, with field 36 = 0, and with field 36 = 1.
        let base = [0x10, 0x1d, 0x88, 0x02, 0x1c];
        let with_zero = [0x10, 0x1d, 0x88, 0x02, 0x1c, 0xa0, 0x02, 0x00];
        let with_one = [0x10, 0x1d, 0x88, 0x02, 0x1c, 0xa0, 0x02, 0x01];

        let none_line = format_direct_video_cap_trace(&base, 0x1c, 0x1d);
        let zero_line = format_direct_video_cap_trace(&with_zero, 0x1c, 0x1d);
        let one_line = format_direct_video_cap_trace(&with_one, 0x1c, 0x1d);

        assert!(none_line.contains("dec_mask=0x0000001c enc_mask=0x0000001d rotate_param=None"));
        assert!(zero_line.contains("rotate_param=Some(0)"));
        assert!(one_line.contains("rotate_param=Some(1)"));
    }
}
