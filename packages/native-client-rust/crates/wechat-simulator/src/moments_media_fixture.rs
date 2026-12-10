//! Synthetic Moments media bytes and `<TimelineObject>` builders for the local
//! simulator. Generates deterministic PNG illustrations and serves the bundled
//! sample MP4 without external network access.
use crate::contract::{MomentSeedLocation, MomentSeedMedia, MomentSeedShare};
use anyhow::{bail, ensure, Result};
use std::io::Cursor;

pub(super) const URL_PREFIX: &str = "agentwechat-simulator://moments/";
pub(super) const CHANNELS_COVER_URL_PREFIX: &str = "https://finder.simulator.invalid/moments/";
pub(super) const CHANNELS_FAV_COVER_URL_PREFIX: &str = "https://channels.simulator.invalid/";

/// Seed metadata for a rich synthetic post.
pub(crate) struct SeedPost<'a> {
    pub(crate) location: Option<&'a MomentSeedLocation>,
    pub(crate) media: &'a [MomentSeedMedia],
    pub(crate) share: Option<&'a MomentSeedShare>,
    pub(crate) content_style: Option<u32>,
}

impl SeedPost<'_> {
    pub(super) fn is_plain_text(&self) -> bool {
        self.location.is_none()
            && self.media.is_empty()
            && self.share.is_none()
            && self.content_style.is_none()
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn safe_art(art: &str) -> &str {
    let trimmed = art.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        trimmed
    } else {
        "sunset"
    }
}

fn media_xml(id: u64, index: usize, item: &MomentSeedMedia) -> Result<String> {
    let art = safe_art(&item.art);
    let media_id = format!("{id}_{index}");
    match item.kind.as_str() {
        "image" => {
            let w = item.width.unwrap_or(640);
            let h = item.height.unwrap_or(400);
            let thumb = format!("{URL_PREFIX}img/{art}/thumb");
            let full = format!("{URL_PREFIX}img/{art}/full");
            Ok(format!(
                "<media><id>{media_id}</id><type>2</type>\
                 <thumb type=\"1\">{thumb}</thumb><url type=\"1\">{full}</url>\
                 <size width=\"{w}\" height=\"{h}\" totalSize=\"16384\"/></media>"
            ))
        }
        "video" => {
            let w = item.width.unwrap_or(640);
            let h = item.height.unwrap_or(360);
            let duration = item.duration_seconds.unwrap_or(21);
            let thumb = format!("{URL_PREFIX}img/{art}/thumb");
            let video = format!("{URL_PREFIX}video/{art}");
            Ok(format!(
                "<media><id>{media_id}</id><type>6</type>\
                 <thumb type=\"1\">{thumb}</thumb><url type=\"1\">{video}</url>\
                 <size width=\"{w}\" height=\"{h}\" totalSize=\"32768\"/>\
                 <videoDuration>{duration}</videoDuration></media>"
            ))
        }
        _ => bail!("invalid_moment_media_kind"),
    }
}

fn cover_media_xml(id: u64, art: &str) -> String {
    let art = safe_art(art);
    let thumb = format!("{URL_PREFIX}img/{art}/thumb");
    format!(
        "<mediaList><media><id>{id}_0</id><type>2</type>\
         <thumb type=\"1\">{thumb}</thumb>\
         <size width=\"640\" height=\"360\" totalSize=\"12288\"/></media></mediaList>"
    )
}

fn location_xml(loc: &MomentSeedLocation) -> String {
    let mut attrs = String::new();
    if let Some(city) = loc.city.as_deref().filter(|v| !v.is_empty()) {
        attrs.push_str(&format!(" city=\"{}\"", escape(city)));
    }
    if let Some(name) = loc.name.as_deref().filter(|v| !v.is_empty()) {
        attrs.push_str(&format!(" poiName=\"{}\"", escape(name)));
    }
    if let Some(addr) = loc.address.as_deref().filter(|v| !v.is_empty()) {
        attrs.push_str(&format!(" poiAddress=\"{}\"", escape(addr)));
    }
    if attrs.is_empty() {
        String::new()
    } else {
        format!("<location{attrs}/>")
    }
}

/// Build the `<TimelineObject>` XML for a seeded Moments post.
pub(super) fn build_timeline_xml(
    id: u64,
    author: &str,
    created: u32,
    text: &str,
    seed: &SeedPost<'_>,
) -> Result<String> {
    let loc = seed.location.map(location_xml).unwrap_or_default();
    let mut timeline_extra = String::new();
    let content_inner = if let Some(share) = seed.share {
        build_share_content(id, share, &mut timeline_extra)?
    } else if let Some(style) = seed.content_style {
        format!("<contentStyle>{style}</contentStyle>")
    } else if !seed.media.is_empty() {
        let is_video = seed.media.len() == 1 && seed.media[0].kind == "video";
        let style = if is_video { 15 } else { 1 };
        let mut items = String::new();
        for (idx, item) in seed.media.iter().enumerate() {
            items.push_str(&media_xml(id, idx, item)?);
        }
        format!("<contentStyle>{style}</contentStyle><mediaList>{items}</mediaList>")
    } else {
        "<contentStyle>2</contentStyle>".to_owned()
    };

    Ok(format!(
        "<TimelineObject><id>{id}</id><username>{}</username><createTime>{created}</createTime>\
         <contentDesc>{}</contentDesc>{loc}<ContentObject>{content_inner}</ContentObject>\
         {timeline_extra}</TimelineObject>",
        escape(author),
        escape(text),
    ))
}

fn build_channels_share(id: u64, title: &str, source: &str, share: &MomentSeedShare) -> String {
    let playable = share.playable.unwrap_or(true);
    let feed_type = if playable { 4 } else { 2 };
    let media_type = if playable { 4 } else { 2 };
    let art = safe_art(share.cover_art.as_deref().unwrap_or("autumn"));
    let cover_url = format!("{CHANNELS_COVER_URL_PREFIX}cover/{art}.jpg");
    let w = share.width.unwrap_or(1080);
    let h = share.height.unwrap_or(1920);
    let duration = share
        .duration_seconds
        .unwrap_or(if playable { 96 } else { 0 });
    let duration_xml = if duration > 0 {
        format!("<videoPlayDuration>{duration}</videoPlayDuration>")
    } else {
        String::new()
    };
    let nonce = format!("{id}_0_38_12_4");
    format!(
        "<contentStyle>28</contentStyle><finderFeed>\
         <objectId>{id}</objectId><objectNonceId>{nonce}</objectNonceId>\
         <feedType>{feed_type}</feedType><nickname>{}</nickname><desc>{title}</desc>\
         <mediaCount>1</mediaCount><mediaList><media>\
         <mediaType>{media_type}</mediaType><coverUrl>{cover_url}</coverUrl>\
         <width>{w}</width><height>{h}</height>{duration_xml}\
         </media></mediaList></finderFeed>",
        escape(source)
    )
}

fn build_channels_live_share(title: &str, source: &str, share: &MomentSeedShare) -> String {
    let live_id = share.item_id.as_deref().unwrap_or("9001");
    let live_status = match share.live_status.as_deref() {
        None => "1",
        Some("") => "",
        Some("live") => "1",
        Some("ended") => "2",
        Some(other) => other,
    };
    let status_xml = if live_status.is_empty() {
        String::new()
    } else {
        format!("<liveStatus>{}</liveStatus>", escape(live_status))
    };
    let cover_xml = share
        .cover_art
        .as_deref()
        .map(|art| {
            let art = safe_art(art);
            format!("<coverUrl>{CHANNELS_COVER_URL_PREFIX}cover/{art}.jpg</coverUrl>")
        })
        .unwrap_or_default();
    format!(
        "<contentStyle>34</contentStyle><finderLive>\
         <finderLiveID>{}</finderLiveID>{cover_xml}<nickname>{}</nickname>\
         <desc>{title}</desc>{status_xml}</finderLive>",
        escape(live_id),
        escape(source)
    )
}

fn build_share_content(
    id: u64,
    share: &MomentSeedShare,
    timeline_extra: &mut String,
) -> Result<String> {
    let title = escape(&share.title);
    let source = share.source.as_deref().unwrap_or("");
    let subtitle = share.subtitle.as_deref().unwrap_or("");
    let url = share.url.as_deref().unwrap_or("");
    let cover = share
        .cover_art
        .as_deref()
        .map(|art| cover_media_xml(id, art))
        .unwrap_or_default();
    match share.kind.as_str() {
        "article" | "link" => {
            if !source.is_empty() {
                timeline_extra.push_str(&format!(
                    "<sourceNickName>{}</sourceNickName>",
                    escape(source)
                ));
            }
            let default_url = if share.kind == "article" {
                "https://mp.weixin.qq.com/s?__biz=sim&mid=1&idx=1&sn=article1"
            } else {
                "https://example.invalid/article"
            };
            let link_url = if url.is_empty() { default_url } else { url };
            Ok(format!(
                "<contentStyle>3</contentStyle><title>{title}</title>\
                 <description>{}</description><contentUrl>{}</contentUrl>{cover}",
                escape(subtitle),
                escape(link_url)
            ))
        }
        "channels" => Ok(build_channels_share(id, &title, source, share)),
        "channels_live" => Ok(build_channels_live_share(&title, source, share)),
        "music" => {
            let album = share.album.as_deref().unwrap_or("");
            if !source.is_empty() {
                timeline_extra.push_str(&format!(
                    "<appInfo><appName>{}</appName></appInfo>",
                    escape(source)
                ));
            }
            timeline_extra.push_str(&format!(
                "<musicInfo><title>{title}</title><singer>{}</singer></musicInfo>",
                escape(subtitle)
            ));
            let music_url = if url.is_empty() {
                "https://music.invalid/track/1"
            } else {
                url
            };
            let share_item = if album.is_empty() {
                String::new()
            } else {
                format!(
                    "<musicShareItem><mvAlbumName>{}</mvAlbumName></musicShareItem>",
                    escape(album)
                )
            };
            Ok(format!(
                "<contentStyle>4</contentStyle><title>{title}</title>\
                 <contentUrl>{}</contentUrl>{share_item}{cover}",
                escape(music_url)
            ))
        }
        "ting_listen" => {
            let item_id = share.item_id.as_deref().unwrap_or("ting_1");
            Ok(format!(
                "<contentStyle>47</contentStyle><title>{title}</title>\
                 <description>{}</description>\
                 <tingListenItem><listenId>{}</listenId></tingListenItem>{cover}",
                escape(subtitle),
                escape(item_id)
            ))
        }
        "ting_category" => {
            let item_id = share.item_id.as_deref().unwrap_or("ting_cat_1");
            Ok(format!(
                "<contentStyle>48</contentStyle><title>{title}</title>\
                 <description>{}</description>\
                 <tingCategoryItem><categoryId>{}</categoryId></tingCategoryItem>{cover}",
                escape(subtitle),
                escape(item_id)
            ))
        }
        "mini_program" => {
            let app_id = share.app_id.as_deref().unwrap_or("gh_sim_app@app");
            timeline_extra.push_str(&format!(
                "<weappInfo><appUserName>{}</appUserName></weappInfo>",
                escape(app_id)
            ));
            Ok(format!(
                "<contentStyle>30</contentStyle><title>{title}</title>\
                 <description>{}</description>{cover}",
                escape(subtitle)
            ))
        }
        "lite_app" => {
            let app_id = share.app_id.as_deref().unwrap_or("wx_sim_lite");
            if !source.is_empty() {
                timeline_extra.push_str(&format!(
                    "<appInfo><appName>{}</appName></appInfo>",
                    escape(source)
                ));
            }
            timeline_extra.push_str(&format!(
                "<liteApp><appId>{}</appId></liteApp>",
                escape(app_id)
            ));
            Ok(format!(
                "<contentStyle>41</contentStyle><title>{title}</title>\
                 <description>{}</description>{cover}",
                escape(subtitle)
            ))
        }
        "note" => Ok(format!(
            "<contentStyle>26</contentStyle><title>{title}</title>\
             <description>{}</description>\
             <noteinfo><noteauthor>{}</noteauthor></noteinfo>{cover}",
            escape(subtitle),
            escape(source)
        )),
        _ => bail!("invalid_moment_share_kind"),
    }
}

/// Render synthetic bytes for a simulator Moments media or Channels cover URL.
pub(super) fn media_bytes(url: &str, thumb: bool, video: bool) -> Result<Vec<u8>> {
    if let Some(rest) = url.strip_prefix(CHANNELS_COVER_URL_PREFIX) {
        let parts: Vec<&str> = rest.split('/').collect();
        ensure!(
            parts.len() == 2 && parts[0] == "cover" && thumb && !video,
            "moment_media_unavailable"
        );
        let art = parts[1].strip_suffix(".jpg").unwrap_or(parts[1]);
        return render_jpeg(art, 320, 200);
    }
    if let Some(rest) = url.strip_prefix(CHANNELS_FAV_COVER_URL_PREFIX) {
        ensure!(
            !rest.is_empty() && !rest.contains('/') && thumb && !video,
            "moment_media_unavailable"
        );
        let art = rest.strip_suffix(".jpg").unwrap_or(rest);
        return render_jpeg(art, 320, 200);
    }
    let rest = url
        .strip_prefix(URL_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("moment_media_unavailable"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    ensure!(parts.len() >= 2, "moment_media_unavailable");
    match parts[0] {
        "video" if video && !thumb => Ok(include_bytes!("../fixtures/sample.mp4").to_vec()),
        "img" => {
            let art = parts[1];
            let (width, height) = if thumb { (320, 200) } else { (640, 400) };
            render_png(art, width, height)
        }
        _ => bail!("moment_media_unavailable"),
    }
}

fn lerp(a: u8, b: u8, t: f32) -> u8 {
    let t = t.clamp(0.0, 1.0);
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

fn paint_image(art: &str, width: u32, height: u32) -> image::RgbImage {
    let wf = width as f32;
    let hf = height as f32;
    image::RgbImage::from_fn(width, height, |x, y| {
        let u = x as f32 / wf;
        let v = y as f32 / hf;
        let rgb = match art {
            "forest" => paint_forest(u, v),
            "coffee" => paint_coffee(u, v),
            "bench" => paint_bench(u, v),
            "harbor" => paint_harbor(u, v),
            "editorial" => paint_editorial(u, v),
            "autumn" => paint_autumn(u, v),
            "live" => paint_live(u, v),
            _ => paint_sunset(u, v),
        };
        image::Rgb(rgb)
    })
}

pub(in crate::engine) fn render_png(art: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    let img = paint_image(art, width, height);
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

pub(in crate::engine) fn render_jpeg(art: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    let img = paint_image(art, width, height);
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg)?;
    Ok(out.into_inner())
}

fn paint_sunset(u: f32, v: f32) -> [u8; 3] {
    let horizon = 0.56;
    // Left and right coastal headlands.
    let left_hill = 0.58 + 0.14 * ((u - 0.14) * 3.8).sin().max(-0.2) + (u - 0.18).max(0.0) * 1.1;
    let right_hill = 0.60 + (0.76 - u).max(0.0) * 1.3;
    if (u < 0.42 && v > left_hill) || (u > 0.62 && v > right_hill) {
        return [38, 49, 58];
    }
    if v < horizon {
        let sky = if v < 0.34 {
            lerp_rgb([66, 75, 98], [164, 130, 125], v / 0.34)
        } else {
            lerp_rgb(
                [164, 130, 125],
                [244, 185, 130],
                (v - 0.34) / (horizon - 0.34),
            )
        };
        // Sun disk.
        let dx = (u - 0.68) * 1.6;
        let dy = v - 0.46;
        if dx * dx + dy * dy < 0.008 {
            return [254, 245, 224];
        }
        sky
    } else {
        let water = lerp_rgb(
            [150, 146, 146],
            [42, 57, 72],
            (v - horizon) / (1.0 - horizon),
        );
        let in_shimmer =
            (u - 0.68).abs() < 0.09 && ((v - horizon) * 28.0).fract() < 0.22 && v < 0.84;
        if in_shimmer {
            lerp_rgb(water, [242, 208, 175], 0.55)
        } else {
            water
        }
    }
}

fn paint_forest(u: f32, v: f32) -> [u8; 3] {
    // Trail in bottom center.
    if v > 0.64 {
        let half = 0.04 + (v - 0.64) * 0.48;
        if (u - 0.5).abs() < half {
            return lerp_rgb([176, 157, 133], [148, 129, 106], (v - 0.64) / 0.36);
        }
        return [67, 89, 74];
    }
    // Dark foreground trunks.
    if (u > 0.08 && u < 0.14) || (u > 0.86 && u < 0.94) {
        return [48, 44, 38];
    }
    // Midground misty trunks.
    for cx in [0.28f32, 0.43, 0.61, 0.74] {
        if (u - cx).abs() < 0.025 {
            return lerp_rgb([125, 146, 134], [156, 174, 162], v);
        }
    }
    lerp_rgb([189, 206, 195], [134, 158, 143], v)
}

fn paint_coffee(u: f32, v: f32) -> [u8; 3] {
    if v < 0.48 {
        // Warm sunlit wall with diagonal beam.
        let beam = if u - v * 0.5 > 0.18 && u - v * 0.5 < 0.58 {
            16
        } else {
            0
        };
        return [
            (236u16 + beam).min(255) as u8,
            (225u16 + beam).min(255) as u8,
            (211u16 + beam).min(255) as u8,
        ];
    }
    // Cup silhouette.
    if u > 0.34 && u < 0.56 && v > 0.36 && v < 0.70 {
        if v < 0.42 {
            return [109, 69, 44];
        }
        return [249, 246, 242];
    }
    // Pastry.
    let px = (u - 0.70) * 1.4;
    let py = (v - 0.62) * 2.4;
    if px * px + py * py < 0.022 {
        return [186, 114, 58];
    }
    lerp_rgb([203, 173, 140], [180, 146, 113], (v - 0.48) / 0.52)
}

fn paint_bench(u: f32, v: f32) -> [u8; 3] {
    // Bench slats.
    if u > 0.25 && u < 0.75 && ((v > 0.55 && v < 0.60) || (v > 0.63 && v < 0.68)) {
        return [142, 74, 48];
    }
    if v > 0.68 && ((u - 0.34).abs() < 0.02 || (u - 0.66).abs() < 0.02) && v < 0.86 {
        return [96, 50, 34];
    }
    // Autumn canopy blobs.
    for (cx, cy, r, color) in [
        (0.24f32, 0.28f32, 0.24f32, [196u8, 108, 45]),
        (0.55, 0.22, 0.26, [186, 128, 52]),
        (0.80, 0.32, 0.22, [160, 78, 42]),
    ] {
        let d = (u - cx).hypot((v - cy) * 0.8);
        if d < r {
            return color;
        }
    }
    if v > 0.78 {
        return [90, 92, 96];
    }
    lerp_rgb([125, 100, 82], [96, 82, 76], v)
}

fn paint_harbor(u: f32, v: f32) -> [u8; 3] {
    let horizon = 0.64;
    if v >= horizon {
        return lerp_rgb([56, 62, 86], [28, 34, 52], (v - horizon) / (1.0 - horizon));
    }
    // Skyline towers on left & right.
    let tower = (u > 0.12 && u < 0.16 && v > 0.46)
        || (u > 0.18 && u < 0.24 && v > 0.36)
        || (u > 0.26 && u < 0.31 && v > 0.42)
        || (u > 0.72 && u < 0.78 && v > 0.40)
        || (u > 0.80 && u < 0.86 && v > 0.48);
    if tower {
        return [30, 34, 48];
    }
    // Bridge arch in center.
    let arch_y = 0.52 + ((u - 0.52) * 2.8).powi(2) * 0.25;
    if u > 0.34 && u < 0.70 && (v - arch_y).abs() < 0.015 {
        return [34, 38, 54];
    }
    lerp_rgb([35, 42, 68], [180, 125, 118], v / horizon)
}

fn paint_editorial(u: f32, v: f32) -> [u8; 3] {
    let bg = [234, 224, 211];
    // Three soft vertical capsules.
    for (cx, color) in [
        (0.24f32, [215u8, 179, 157]),
        (0.50, [196, 191, 181]),
        (0.76, [215, 179, 157]),
    ] {
        let dx = (u - cx).abs();
        let dy = (v - 0.5).abs();
        if dx < 0.11 && dy < 0.32 {
            if cx == 0.50 {
                let d = (u - 0.5).hypot((v - 0.5) * 0.625);
                if d < 0.055 {
                    return [250, 248, 244];
                }
                if d < 0.10 {
                    return [189, 87, 33];
                }
            }
            return color;
        }
    }
    bg
}

fn paint_autumn(u: f32, v: f32) -> [u8; 3] {
    if v > 0.72 {
        return [122, 118, 112];
    }
    // Red torii / pavilion beam in center.
    if u > 0.34 && u < 0.66 && v > 0.50 && v < 0.56 {
        return [146, 52, 34];
    }
    if v > 0.56 && ((u - 0.42).abs() < 0.018 || (u - 0.58).abs() < 0.018) {
        return [128, 44, 28];
    }
    // Foliage domes.
    for (cx, cy, r, color) in [
        (0.18f32, 0.26f32, 0.25f32, [194u8, 92, 42]),
        (0.50, 0.22, 0.28, [214, 146, 52]),
        (0.84, 0.26, 0.25, [176, 82, 38]),
    ] {
        if (u - cx).hypot((v - cy) * 0.78) < r {
            return color;
        }
    }
    lerp_rgb([234, 214, 186], [210, 182, 150], v)
}

fn paint_live(u: f32, v: f32) -> [u8; 3] {
    let head = (u - 0.5).hypot((v - 0.38) * 0.625);
    let body = (u - 0.5).hypot((v - 0.85) * 0.625);
    if head < 0.12 || body < 0.26 {
        return [216, 150, 114];
    }
    lerp_rgb([62, 36, 26], [34, 20, 16], v)
}
