//! What a normal video's playback copy looks like: its size, frame rate and
//! bitrate, whether the source already qualifies, and the conversion of HDR.
//!
//! The size, frame rate and bitrate limits follow the official Linux client's
//! playback rules.
use super::VideoProbe;
use anyhow::Result;
use std::{
    io::{BufWriter, Write},
    path::Path,
};

/// The largest frame edge a playback copy can have, for any duration.
pub(super) const MAX_PLAYBACK_EDGE: u64 = 1280;
/// The highest frame rate of a playback copy.
const MAX_FRAME_RATE: f64 = 30.0;
/// Videos longer than this lower their target frame rate and bitrate.
const FULL_RATE_SECONDS: f64 = 120.0;
/// A source can report a rate too low to encode anything recognizable.
const MIN_VIDEO_BITRATE: u64 = 100_000;
/// Copied audio above this rate could push the file over the upload cap.
const MAX_COPIED_AUDIO_BITRATE: u64 = 128_000;
/// Grid edge of the fallback 3D LUT when FFmpeg lacks `zscale`.
const HDR_LUT_SIZE: usize = 17;
/// Relative filename of the fallback 3D LUT inside the per-encode temp directory.
pub(super) const HDR_LUT_FILENAME: &str = "hdr2sdr.cube";

/// How HDR video is converted to standard-range BT.709.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToneMap {
    /// No HDR conversion filter is available in this FFmpeg build.
    None,
    /// Floating-point `zscale` + `tonemap=mobius` (preferred when built with zimg).
    Zscale,
    /// Built-in `lut3d` with a generated BT.2100-to-BT.709 Mobius 3D LUT.
    Lut3d,
}

impl ToneMap {
    pub(super) fn is_active(self) -> bool {
        self != Self::None
    }
}

pub(super) struct PlaybackLimits {
    pub(super) longest_edge: u64,
    pub(super) video_bitrate: u64,
}

/// 720x1280 at 1600 kbit/s up to 120 seconds, 540x960 at 1200 kbit/s above.
/// The longer number of each pair acts as a longest-edge limit.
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

/// FFmpeg's `scale` rounding: a frame over the limit gets the limit as its
/// longest edge and a shorter edge rounded to the nearest multiple of 16.
/// Other frames keep their size, with odd edges rounded up to even. FFmpeg
/// applies this after display rotation.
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

fn format_fps(rate: f64) -> String {
    let formatted = format!("{:.6}", rate.max(1e-6));
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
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
    tone_map: ToneMap,
) -> EncodePlan {
    let (frame_rate, video_bitrate) = playback_rates(source, limits);
    let mut filter = String::new();
    // `fps` also repeats frames, so an evenly timed slower source skips it. An
    // unevenly timed source goes through it at its own capped average rate so
    // FFmpeg before 7 writes a steady MP4 without raising a slow clip to 30 fps.
    if let Some(frame_rate) = frame_rate {
        filter.push_str(&format!("fps={},", format_fps(frame_rate)));
    }
    filter.push_str(&playback_scale(limits.longest_edge));
    match (source.hdr_transfer(), tone_map) {
        (Some(transfer), ToneMap::Zscale) => {
            filter.push_str(":out_range=tv");
            filter.push_str(&zscale_sdr_filter(transfer));
        }
        (Some(_), ToneMap::Lut3d) => {
            let in_range = if matches!(source.color_range.as_str(), "pc" | "jpeg") {
                "full"
            } else {
                "tv"
            };
            filter.push_str(&format!(
                ":in_color_matrix=bt2020:in_range={in_range}:out_range=full"
            ));
            filter.push_str(&lut3d_sdr_filter());
        }
        _ => {
            filter.push_str(":out_range=tv,sidedata=mode=delete");
        }
    }
    filter.push_str(",setsar=1");
    EncodePlan {
        filter,
        video_bitrate: video_bitrate.min(budget),
    }
}

/// Target frame rate and bitrate. Neither exceeds the source's; both fall for
/// a video over two minutes, and the bitrate also for a small frame. `None`
/// means the source keeps its own timing without an `fps` filter.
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
    ((!keeps_rate).then_some(frame_rate), bitrate)
}

/// Whether the source's video can go into the playback copy without encoding.
/// Size, frame rate and bitrate must fit the playback limits and upload budget,
/// and the stream must be plain SDR H.264 that phones play without filtering.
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

/// Whether a stream side-data entry is harmless when stream-copying H.264.
/// Rejects rotations, flipped/sheared display matrices, and HDR/Dolby Vision
/// or stereo/spherical side data so those streams are encoded cleanly instead.
fn is_plain_side_data(data: &serde_json::Value) -> bool {
    if data["rotation"].as_f64().unwrap_or_default() != 0.0 {
        return false;
    }
    match data["side_data_type"].as_str() {
        Some("CPB properties") => true,
        Some("Display Matrix") => data["displaymatrix"]
            .as_str()
            .is_some_and(is_identity_display_matrix),
        _ => false,
    }
}

/// FFprobe prints a 3x3 display matrix as three `0000000i: a b c` rows. Accept
/// only uniform positive scaling with no rotation, flip/mirror, shear or
/// projective transform.
fn is_identity_display_matrix(text: &str) -> bool {
    let mut rows = Vec::new();
    for line in text.lines() {
        let Some((_, values)) = line.split_once(':') else {
            continue;
        };
        let nums: Vec<i64> = values
            .split_whitespace()
            .filter_map(|token| token.parse::<i64>().ok())
            .collect();
        if nums.len() == 3 {
            rows.push(nums);
        }
    }
    rows.len() == 3
        && rows[0][0] > 0
        && rows[0][0] == rows[1][1]
        && rows[0][1] == 0
        && rows[1][0] == 0
        && rows[0][2] == 0
        && rows[1][2] == 0
        && rows[2][2] > 0
}

/// H.264 that every phone plays as it is: 8-bit 4:2:0 in limited range, up to
/// level 4.0, progressive, with square pixels and no display transform or HDR
/// side data.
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
        && video["side_data_list"]
            .as_array()
            .is_none_or(|list| list.iter().all(is_plain_side_data))
}

pub(super) fn is_hdr_transfer(transfer: &str) -> bool {
    matches!(transfer, "arib-std-b67" | "smpte2084")
}

/// Map HLG or PQ in BT.2020 to 8-bit limited-range BT.709 using `zscale` and
/// `tonemap=mobius`. Setting output primaries/matrix/range explicitly avoids
/// zimg `code 3074` failures when a source omits frame-level primaries, and
/// `setparams` ensures FFmpeg 8+ keeps the BT.709 tags on the encoded stream.
fn zscale_sdr_filter(transfer: &str) -> String {
    format!(
        ",zscale=tin={transfer}:pin=bt2020:min=bt2020nc:rin=tv:t=linear:p=bt709:m=gbr:r=full:npl=100,\
         format=gbrpf32le,tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:p=bt709:r=tv,\
         format=yuv420p,sidedata=mode=delete,\
         setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv"
    )
}

/// Fallback HDR-to-SDR conversion using FFmpeg's built-in `lut3d` filter when
/// `zscale` (libzimg) is unavailable. Expects [`HDR_LUT_FILENAME`] in cwd.
fn lut3d_sdr_filter() -> String {
    format!(
        ",format=rgb48le,lut3d=file={HDR_LUT_FILENAME}:interp=tetrahedral,\
         scale=in_range=full:out_color_matrix=bt709:out_range=tv,format=yuv420p,\
         sidedata=mode=delete,\
         setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv"
    )
}

/// Write a 17x17x17 Iridas `.cube` 3D LUT converting BT.2020 HLG or PQ RGB to
/// tone-mapped BT.709 SDR RGB (BT.2100 EOTF -> BT.2087 matrix -> Mobius -> BT.709).
pub(super) fn write_hdr_lut(path: &Path, transfer: &str) -> Result<()> {
    let file = wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "TITLE \"hdr2sdr\"")?;
    writeln!(writer, "LUT_3D_SIZE {HDR_LUT_SIZE}")?;
    let peak = if transfer == "arib-std-b67" {
        10.0
    } else {
        100.0
    };
    let last = (HDR_LUT_SIZE - 1) as f64;
    for bi in 0..HDR_LUT_SIZE {
        let bv = bi as f64 / last;
        for gi in 0..HDR_LUT_SIZE {
            let gv = gi as f64 / last;
            for ri in 0..HDR_LUT_SIZE {
                let rv = ri as f64 / last;
                let (r, g, b) = if transfer == "arib-std-b67" {
                    hlg_eotf_rgb(rv, gv, bv)
                } else {
                    (pq_eotf(rv), pq_eotf(gv), pq_eotf(bv))
                };
                // ITU-R BT.2087 linear BT.2020 -> BT.709 matrix.
                let mut r7 = (1.6604910 * r - 0.5876411 * g - 0.0728499 * b).max(0.0);
                let mut g7 = (-0.1245505 * r + 1.1328999 * g - 0.0083494 * b).max(0.0);
                let mut b7 = (-0.0181508 * r - 0.1005789 * g + 1.1187297 * b).max(0.0);
                let signal = r7.max(g7).max(b7);
                if signal > 1e-6 {
                    let scale = mobius_tonemap(signal, 0.3, peak) / signal;
                    r7 *= scale;
                    g7 *= scale;
                    b7 *= scale;
                }
                writeln!(
                    writer,
                    "{:.6} {:.6} {:.6}",
                    bt709_oetf(r7),
                    bt709_oetf(g7),
                    bt709_oetf(b7)
                )?;
            }
        }
    }
    writer.flush()?;
    Ok(())
}

fn hlg_oetf_inv(e: f64) -> f64 {
    const A: f64 = 0.17883277;
    const B: f64 = 0.28466892;
    const C: f64 = 0.55991073;
    if e <= 0.5 {
        e * e / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

fn hlg_eotf_rgb(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (rl, gl, bl) = (hlg_oetf_inv(r), hlg_oetf_inv(g), hlg_oetf_inv(b));
    let ys = 0.2627 * rl + 0.6780 * gl + 0.0593 * bl;
    let gain = if ys > 0.0 { ys.powf(0.2) * 10.0 } else { 0.0 };
    (rl * gain, gl * gain, bl * gain)
}

fn pq_eotf(e: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 32.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 128.0;
    const C3: f64 = 2392.0 / 128.0;
    if e <= 0.0 {
        return 0.0;
    }
    let p = e.powf(1.0 / M2);
    ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1) * 100.0
}

fn mobius_tonemap(x: f64, j: f64, peak: f64) -> f64 {
    if x <= j {
        return x;
    }
    let a = -j * j * (peak - 1.0) / (j * j - 2.0 * j + peak);
    let b = (j * j - 2.0 * j * peak + peak) / (peak - 1.0).max(1e-6);
    (b * b + 2.0 * b * j + j * j) / (b - a) * (x + a) / (x + b)
}

fn bt709_oetf(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v < 0.018 {
        4.5 * v
    } else {
        1.099 * v.powf(0.45) - 0.099
    }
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
            audio_packets: None,
            width,
            height,
            codec: "h264".into(),
            video_bitrate: bitrate,
            color_range: String::new(),
            color_transfer: String::new(),
            plain_h264: true,
            copy_audio: true,
            even_timing: true,
            hidden_frames: false,
        }
    }

    fn plan(source: &VideoProbe) -> EncodePlan {
        let limits = playback_limits(source.duration.ceil() as u32);
        encode_plan(source, &limits, u64::MAX, ToneMap::Zscale)
    }

    #[test]
    fn rates_never_exceed_the_source() {
        let slow = plan(&source(1080, 1920, 24.0, 20.0, 450_000));
        assert_eq!(slow.video_bitrate, 450_000);
        assert!(!slow.filter.contains("fps="));
        let fast = plan(&source(1080, 1920, 60.0, 20.0, 9_000_000));
        assert_eq!(fast.video_bitrate, 1_600_000);
        assert!(fast.filter.starts_with("fps=30,scale="));
        let mut uneven_slow = source(1080, 1920, 24.0, 20.0, 9_000_000);
        uneven_slow.even_timing = false;
        assert!(plan(&uneven_slow).filter.starts_with("fps=24,"));
        let mut uneven_very_slow = source(1080, 1920, 12.5, 600.0, 9_000_000);
        uneven_very_slow.even_timing = false;
        assert!(plan(&uneven_very_slow).filter.starts_with("fps=12.5,"));
        let mut uneven_fast = source(1080, 1920, 45.0, 20.0, 9_000_000);
        uneven_fast.even_timing = false;
        assert!(plan(&uneven_fast).filter.starts_with("fps=30,"));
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
        let mut with_cpb = plain.clone();
        with_cpb["side_data_list"] = serde_json::json!([
            {"side_data_type": "CPB properties"},
            {"side_data_type": "Display Matrix", "rotation": 0, "displaymatrix": "00000000: 65536 0 0\n00000001: 0 65536 0\n00000002: 0 0 1073741824\n"}
        ]);
        assert!(is_plain_h264(&with_cpb));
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
            (
                "side_data_list",
                serde_json::json!([{"side_data_type": "Display Matrix", "rotation": 0, "displaymatrix": "00000000: -65536 0 0\n00000001: 0 65536 0\n00000002: 0 0 1073741824\n"}]),
            ),
            (
                "side_data_list",
                serde_json::json!([{"side_data_type": "Display Matrix", "rotation": 0}]),
            ),
            (
                "side_data_list",
                serde_json::json!([{"side_data_type": "Display Matrix", "rotation": 0, "displaymatrix": "00000000: 65536 0 0\n00000001: 0 32768 0\n00000002: 0 0 1073741824\n"}]),
            ),
            (
                "side_data_list",
                serde_json::json!([{"side_data_type": "DOVI configuration record"}]),
            ),
        ] {
            let mut video = plain.clone();
            video[key] = value;
            assert!(!is_plain_h264(&video), "{key}");
        }
    }

    #[test]
    fn hdr_selects_zscale_lut3d_or_none() {
        let mut hdr = source(1080, 1920, 30.0, 20.0, 9_000_000);
        hdr.color_transfer = "smpte2084".into();
        let limits = playback_limits(20);
        let zscale = encode_plan(&hdr, &limits, u64::MAX, ToneMap::Zscale).filter;
        assert!(zscale.contains("tin=smpte2084"));
        assert!(zscale.contains("p=bt709:m=gbr:r=full"));
        assert!(zscale.contains("setparams=color_primaries=bt709"));
        let lut = encode_plan(&hdr, &limits, u64::MAX, ToneMap::Lut3d).filter;
        assert!(lut.contains("lut3d=file=hdr2sdr.cube"));
        assert!(lut.contains("setparams=color_primaries=bt709"));
        let none = encode_plan(&hdr, &limits, u64::MAX, ToneMap::None).filter;
        assert!(!none.contains("tonemap"));
        assert!(!none.contains("lut3d"));
        assert!(!plan(&source(1080, 1920, 30.0, 20.0, 1))
            .filter
            .contains("tonemap"));
    }
}
