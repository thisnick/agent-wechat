//! What a normal video's playback copy looks like: its size, frame rate and
//! bitrate, whether the source already qualifies, and the conversion of HDR.
//!
//! The numbers come from the official Linux client 4.1.13.29: its built-in
//! `C2CVideoCompressConfig`, and `modiVideoPara` and `wxTranscode` in
//! `libwxtrans.so`.
use super::VideoProbe;

/// The largest frame edge a playback copy can have, for any duration.
pub(super) const MAX_PLAYBACK_EDGE: u64 = 1280;
/// The highest frame rate of a playback copy.
const MAX_FRAME_RATE: f64 = 30.0;
/// `modiVideoPara` shortens the budget of a video longer than this.
const FULL_RATE_SECONDS: f64 = 120.0;
/// A source can report a rate too low to encode anything recognizable.
const MIN_VIDEO_BITRATE: u64 = 100_000;
/// Copied audio above this rate could push the file over the upload cap.
const MAX_COPIED_AUDIO_BITRATE: u64 = 128_000;

pub(super) struct PlaybackLimits {
    pub(super) longest_edge: u64,
    pub(super) video_bitrate: u64,
}

/// 720x1280 at 1600 kbit/s up to 120 seconds, 540x960 at 1200 kbit/s above.
/// The client reads only the larger number of each size, as a longest-edge limit.
pub(super) fn playback_limits(seconds: u32) -> PlaybackLimits {
    if seconds <= 120 {
        PlaybackLimits {
            longest_edge: MAX_PLAYBACK_EDGE,
            video_bitrate: 1_600_000,
        }
    } else {
        PlaybackLimits {
            longest_edge: 960,
            video_bitrate: 1_200_000,
        }
    }
}

/// FFmpeg's `scale` with `modiVideoPara`'s rounding. A frame over the limit
/// gets the limit as its longest edge and a shorter edge rounded to the nearest
/// multiple of 16. Other frames keep their size, with odd edges rounded up to
/// even. FFmpeg applies this after display rotation.
fn playback_scale(longest_edge: u64) -> String {
    let edge = |this: &str, other: &str| {
        format!(
            "if(gt(max(iw,ih),{longest_edge}),\
             if(gte({this},{other}),{longest_edge},\
             max(16,trunc((trunc({this}*{longest_edge}/{other})+8)/16)*16)),\
             ceil({this}/2)*2)"
        )
    };
    format!("scale=w='{}':h='{}'", edge("iw", "ih"), edge("ih", "iw"))
}

/// The width and height [`playback_scale`] gives a source, in either order.
fn playback_size(source: &VideoProbe, longest_edge: u64) -> (u64, u64) {
    let (long, short) = (
        source.width.max(source.height),
        source.width.min(source.height),
    );
    if long > longest_edge {
        let short = (short * longest_edge / long + 8) / 16 * 16;
        (longest_edge, short.max(16))
    } else {
        (long.next_multiple_of(2), short.next_multiple_of(2))
    }
}

pub(super) struct EncodePlan {
    pub(super) filter: String,
    pub(super) video_bitrate: u64,
}

/// The encoder settings for a source that cannot be copied. `budget` is the
/// bitrate that keeps the file under the upload cap.
pub(super) fn encode_plan(
    source: &VideoProbe,
    limits: &PlaybackLimits,
    budget: u64,
    tone_map: bool,
) -> EncodePlan {
    let (frame_rate, video_bitrate) = playback_rates(source, limits);
    let mut filter = String::new();
    // `fps` also repeats frames, so a slower source must not go through it. A
    // source with uneven timing must: FFmpeg before 7 writes MP4 at a constant
    // rate, which can be far above the average. It comes first so the filters
    // after it only see frames that are kept.
    if let Some(frame_rate) = frame_rate {
        filter.push_str(&format!("fps={frame_rate},"));
    }
    filter.push_str(&playback_scale(limits.longest_edge));
    filter.push_str(":out_range=tv");
    if let Some(transfer) = source.hdr_transfer().filter(|_| tone_map) {
        filter.push_str(&sdr_filter(transfer));
    }
    filter.push_str(",setsar=1");
    EncodePlan {
        filter,
        video_bitrate: video_bitrate.min(budget),
    }
}

/// `modiVideoPara`'s frame rate and bitrate. Neither exceeds the source's; both
/// fall for a video over two minutes, and the bitrate also for a small frame.
/// No frame rate means that the source keeps its own.
fn playback_rates(source: &VideoProbe, limits: &PlaybackLimits) -> (Option<f64>, u64) {
    let reduction = if source.duration > FULL_RATE_SECONDS {
        1.0 - (FULL_RATE_SECONDS / source.duration).sqrt()
    } else {
        0.0
    };
    let highest = ((1.0 - reduction / 2.0) * MAX_FRAME_RATE).trunc();
    let frame_rate = highest.min(source.frame_rate);
    let saved = 1.0 - ((MAX_FRAME_RATE - frame_rate) * 0.015 + 1.0) * frame_rate / MAX_FRAME_RATE;
    let (long, short) = playback_size(source, limits.longest_edge);
    let for_size = (long + short) as f64 * limits.video_bitrate as f64 / 1120.0;
    let bitrate = ((1.0 - reduction.min(saved)) * for_size) as u64;
    let bitrate = bitrate
        .min(limits.video_bitrate)
        .min(source.video_bitrate)
        .max(MIN_VIDEO_BITRATE);
    let keeps_rate = source.even_timing && source.frame_rate <= highest + 0.01;
    ((!keeps_rate).then_some(highest), bitrate)
}

/// Whether the source's video can go into the playback copy without encoding.
/// The size, frame rate and bitrate tests are the official client's own test
/// for a video that needs no compression, and `wxTranscode` can copy a stream.
/// The rest keep out streams that a phone might not play, or that need a filter
/// to look right.
pub(super) fn can_copy_video(source: &VideoProbe, limits: &PlaybackLimits, budget: u64) -> bool {
    // The budget already leaves room for encoded audio.
    let extra_audio = if source.audio && source.copy_audio {
        MAX_COPIED_AUDIO_BITRATE - super::AUDIO_BITRATE
    } else {
        0
    };
    source.width.max(source.height) <= limits.longest_edge
        && source.width.is_multiple_of(2)
        && source.height.is_multiple_of(2)
        && source.frame_rate <= MAX_FRAME_RATE + 0.01
        && source.video_bitrate <= limits.video_bitrate
        && source.video_bitrate.saturating_add(extra_audio) <= budget
        && !source.hidden_frames
        && source.codec == "h264"
        && source.plain_h264
}

/// Whether the source's audio can be copied next to a copied video. A trimmed
/// file can hold sound outside its shown range, which encoding leaves out.
pub(super) fn can_copy_audio(audio: &serde_json::Value, duration: f64) -> bool {
    const SAMPLES_PER_PACKET: f64 = 1024.0;
    let number = |key: &str| audio[key].as_str().and_then(|s| s.parse::<u64>().ok());
    let shown = |packets: u64, rate: u64| {
        packets as f64 * SAMPLES_PER_PACKET / rate as f64 <= duration + 0.2
    };
    audio["codec_name"] == "aac"
        && audio["profile"] == "LC"
        && matches!(audio["channels"].as_u64(), Some(1 | 2))
        && number("sample_rate").is_some_and(|rate| (8_000..=48_000).contains(&rate))
        && number("bit_rate").is_some_and(|rate| rate <= MAX_COPIED_AUDIO_BITRATE)
        && number("nb_read_packets")
            .zip(number("sample_rate"))
            .is_some_and(|(packets, rate)| shown(packets, rate))
}

/// H.264 that every phone plays as it is: 8-bit 4:2:0 in limited range, up to
/// level 4.0, progressive, with square pixels and no display rotation.
pub(super) fn is_plain_h264(video: &serde_json::Value) -> bool {
    let unset_or = |key: &str, expected: &[&str]| {
        video[key]
            .as_str()
            .is_none_or(|value| value == "unknown" || expected.contains(&value))
    };
    video["codec_name"] == "h264"
        && video["pix_fmt"] == "yuv420p"
        && matches!(
            video["profile"].as_str(),
            Some("Constrained Baseline" | "Main" | "High")
        )
        && video["level"]
            .as_i64()
            .is_some_and(|l| (9..=40).contains(&l))
        && unset_or("color_range", &["tv"])
        && unset_or("field_order", &["progressive"])
        && unset_or("sample_aspect_ratio", &["1:1", "0:1"])
        && !is_hdr_transfer(video["color_transfer"].as_str().unwrap_or_default())
        && video["side_data_list"].as_array().is_none_or(|list| {
            list.iter()
                .all(|data| data["rotation"].as_f64().unwrap_or_default() == 0.0)
        })
}

pub(super) fn is_hdr_transfer(transfer: &str) -> bool {
    matches!(transfer, "arib-std-b67" | "smpte2084")
}

/// Map HLG or PQ in BT.2020 to 8-bit BT.709. Without this the copy keeps HDR
/// values in 8 bits. The official client has its own `hdr2sdr` filter whose
/// curve is unknown; Mobius leaves everything but the highlights as it was.
fn sdr_filter(transfer: &str) -> String {
    format!(
        ",zscale=tin={transfer}:pin=bt2020:min=bt2020nc:rin=tv:t=linear:npl=100,format=gbrpf32le,\
         zscale=p=bt709,tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(width: u64, height: u64, frame_rate: f64, duration: f64, bitrate: u64) -> VideoProbe {
        VideoProbe {
            duration,
            container_duration: duration,
            frame_rate,
            audio: false,
            width,
            height,
            codec: "h264".into(),
            video_bitrate: bitrate,
            color_transfer: String::new(),
            plain_h264: true,
            copy_audio: true,
            even_timing: true,
            hidden_frames: false,
        }
    }

    fn plan(source: &VideoProbe) -> EncodePlan {
        let limits = playback_limits(source.duration.ceil() as u32);
        encode_plan(source, &limits, u64::MAX, true)
    }

    #[test]
    fn rates_never_exceed_the_source() {
        let slow = plan(&source(1080, 1920, 24.0, 20.0, 450_000));
        assert_eq!(slow.video_bitrate, 450_000);
        assert!(!slow.filter.contains("fps="));
        let fast = plan(&source(1080, 1920, 60.0, 20.0, 9_000_000));
        assert_eq!(fast.video_bitrate, 1_600_000);
        assert!(fast.filter.starts_with("fps=30,scale="));
        let mut uneven = source(1080, 1920, 24.0, 20.0, 9_000_000);
        uneven.even_timing = false;
        assert!(plan(&uneven).filter.starts_with("fps=30,"));
        // A rate the source reports as almost nothing still leaves a picture.
        assert_eq!(
            plan(&source(1080, 1920, 30.0, 20.0, 1)).video_bitrate,
            100_000
        );
    }

    #[test]
    fn small_and_long_videos_get_the_official_rates() {
        // (320 + 240) * 1600 / 1120 kbit/s
        assert_eq!(
            plan(&source(320, 240, 30.0, 20.0, 9_000_000)).video_bitrate,
            800_000
        );
        // Ten minutes: 1 - sqrt(120 / 600) = 0.553, so (1 - 0.276) * 30 = 21.
        let long = plan(&source(1080, 1920, 30.0, 600.0, 9_000_000));
        assert!(long.filter.starts_with("fps=21,"));
        assert_eq!(long.video_bitrate, 1_200_000);
        // Two minutes exactly keep the full rate.
        let edge = plan(&source(1080, 1920, 30.0, 120.0, 9_000_000));
        assert!(!edge.filter.contains("fps="));
    }

    #[test]
    fn only_videos_within_every_limit_are_copied() {
        let limits = playback_limits(20);
        let copied = |source: &VideoProbe| can_copy_video(source, &limits, 2_000_000);
        assert!(copied(&source(720, 1280, 30.0, 20.0, 1_600_000)));
        assert!(!copied(&source(1080, 1920, 30.0, 20.0, 1_600_000)));
        assert!(!copied(&source(720, 1280, 60.0, 20.0, 1_600_000)));
        assert!(!copied(&source(720, 1280, 30.0, 20.0, 1_600_001)));
        assert!(!copied(&source(719, 1280, 30.0, 20.0, 1_600_000)));
        let mut unusual = source(720, 1280, 30.0, 20.0, 1_600_000);
        unusual.plain_h264 = false;
        assert!(!copied(&unusual));
        let mut trimmed = source(720, 1280, 30.0, 20.0, 1_600_000);
        trimmed.hidden_frames = true;
        assert!(!copied(&trimmed));
        assert!(!can_copy_video(
            &source(720, 1280, 30.0, 20.0, 900_000),
            &limits,
            800_000
        ));
    }

    #[test]
    fn unusual_h264_is_not_plain() {
        let plain = serde_json::json!({"codec_name":"h264","pix_fmt":"yuv420p","profile":"High","level":31,"field_order":"progressive","sample_aspect_ratio":"1:1"});
        assert!(is_plain_h264(&plain));
        for (key, value) in [
            ("codec_name", serde_json::json!("hevc")),
            ("pix_fmt", serde_json::json!("yuv420p10le")),
            ("profile", serde_json::json!("High 4:4:4 Predictive")),
            ("level", serde_json::json!(51)),
            ("color_range", serde_json::json!("pc")),
            ("field_order", serde_json::json!("tt")),
            ("sample_aspect_ratio", serde_json::json!("4:3")),
            ("color_transfer", serde_json::json!("arib-std-b67")),
            ("side_data_list", serde_json::json!([{"rotation": -90}])),
        ] {
            let mut video = plain.clone();
            video[key] = value;
            assert!(!is_plain_h264(&video), "{key}");
        }
    }

    #[test]
    fn hdr_is_mapped_only_when_ffmpeg_can() {
        let mut hdr = source(1080, 1920, 30.0, 20.0, 9_000_000);
        hdr.color_transfer = "smpte2084".into();
        let limits = playback_limits(20);
        assert!(encode_plan(&hdr, &limits, u64::MAX, true)
            .filter
            .contains("tin=smpte2084"));
        assert!(!encode_plan(&hdr, &limits, u64::MAX, false)
            .filter
            .contains("tonemap"));
        assert!(!plan(&source(1080, 1920, 30.0, 20.0, 1))
            .filter
            .contains("tonemap"));
    }
}
