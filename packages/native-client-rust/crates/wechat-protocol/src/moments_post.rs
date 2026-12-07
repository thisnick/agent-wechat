//! Bounded Moments publication (CGI 209) request builders and response decoder.
//!
//! Callers must supply a fresh host-owned platform report (`wc_report`) and a
//! frozen per-intent `client_id` / `created_at`. No function performs network
//! I/O, uploads media, synthesizes missing reports or retries uncertain submits.
use super::{decode_post, ret, MomentPost, MAX_BODY};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

const MAX_POST_CONTENT_BYTES: usize = 16 * 1024;
const MAX_REPORT_BYTES: usize = 64 * 1024;
const MAX_URL_BYTES: usize = 2048;
const MAX_MULTI_SPEC_BYTES: usize = 16 * 1024;
const MAX_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DIMENSION: u32 = 32768;
/// Maximum images accepted in one multi-image Moments post.
pub const MAX_MOMENT_POST_IMAGES: usize = 9;

const MAX_AUDIENCE_USERS: usize = 2000;
const MAX_AUDIENCE_TAGS: usize = 200;
const MAX_WITH_USERS: usize = 200;

/// Explicit publication visibility; never defaults silently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MomentPostVisibility {
    /// Only visible to the publishing account (`Privacy = 1`).
    OnlyMe,
    /// Visible to all friends (`Privacy = 0`).
    Friends,
    /// Visible only to the selected friend usernames and contact label IDs.
    VisibleTo {
        /// Included friend usernames sent in `GroupUser`.
        users: Vec<String>,
        /// Included contact label IDs sent in `GroupContactTagIdList`.
        tag_ids: Vec<u32>,
    },
    /// Hidden from the selected friend usernames and contact label IDs.
    HiddenFrom {
        /// Excluded friend usernames sent in `BlackList`.
        users: Vec<String>,
        /// Excluded contact label IDs sent in `BlackContactTagIdList`.
        tag_ids: Vec<u32>,
    },
}

impl MomentPostVisibility {
    const fn wire_private(&self) -> u32 {
        match self {
            Self::OnlyMe => 1,
            Self::Friends | Self::VisibleTo { .. } | Self::HiddenFrom { .. } => 0,
        }
    }
}

/// Host-verified uploaded image receipt for one Moments post item.
#[derive(Clone)]
pub struct MomentUploadedImage {
    /// CDN URL of the uploaded image.
    pub url: String,
    /// CDN URL of the uploaded thumbnail.
    pub thumb_url: String,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Total image byte size.
    pub total_size: u64,
}

/// Host-verified uploaded video receipt for one Moments post item.
#[derive(Clone)]
pub struct MomentUploadedVideo {
    /// CDN URL of the uploaded video.
    pub url: String,
    /// CDN URL of the video cover thumbnail.
    pub thumb_url: String,
    /// Video MD5 hex digest.
    pub md5: String,
    /// Video width in pixels.
    pub width: u32,
    /// Video height in pixels.
    pub height: u32,
    /// Total video byte size.
    pub total_size: u64,
    /// Video duration in seconds.
    pub duration_seconds: u32,
}

/// Host-supplied video multi-spec experiment configuration.
#[derive(Clone)]
pub struct MomentVideoMultiSpec {
    /// Target quality tier identifier.
    pub quality_level: u32,
    /// Raw multi-spec XML/metadata string.
    pub raw_multi_spec: String,
}

/// Supported Moments post content shapes.
#[derive(Clone)]
pub enum MomentPostPayload {
    /// Text-only post (`contentStyle = 2`).
    PlainText {
        /// Post body text.
        content: String,
    },
    /// Single-image post without caption (`contentStyle = 1`).
    SingleImage {
        /// Uploaded image receipt.
        image: MomentUploadedImage,
    },
    /// Single-image post with caption (`contentStyle = 1`).
    SingleImageText {
        /// Post caption text.
        content: String,
        /// Uploaded image receipt.
        image: MomentUploadedImage,
    },
    /// Ordered 1..=9 uploaded images without caption (`contentStyle = 1`).
    Images {
        /// Ordered uploaded image receipts.
        images: Vec<MomentUploadedImage>,
    },
    /// Ordered 1..=9 uploaded images with caption (`contentStyle = 1`).
    ImagesText {
        /// Post caption text.
        content: String,
        /// Ordered uploaded image receipts.
        images: Vec<MomentUploadedImage>,
    },
    /// Single-video post without caption (`contentStyle = 15`).
    SingleVideo {
        /// Uploaded video receipt.
        video: MomentUploadedVideo,
        /// Optional multi-spec metadata.
        multi_spec: Option<MomentVideoMultiSpec>,
    },
    /// Single-video post with caption (`contentStyle = 15`).
    SingleVideoText {
        /// Post caption text.
        content: String,
        /// Uploaded video receipt.
        video: MomentUploadedVideo,
        /// Optional multi-spec metadata.
        multi_spec: Option<MomentVideoMultiSpec>,
    },
}

/// Location metadata attached to a published Moments post (`<location .../>`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MomentPostLocation {
    /// City display name.
    pub city: String,
    /// Latitude in degrees.
    pub latitude: f32,
    /// Longitude in degrees.
    pub longitude: f32,
    /// Point-of-interest name.
    pub poi_name: String,
    /// Point-of-interest street address.
    pub poi_address: String,
    /// Map zoom/scale hint.
    pub poi_scale: f32,
    /// Point-of-interest info URL.
    pub poi_info_url: String,
    /// Point-of-interest identifier.
    pub poi_classify_id: String,
    /// Point-of-interest category code.
    pub poi_classify_type: i32,
    /// Clickable status code.
    pub poi_clickable_status: i32,
    /// Country display name.
    pub country: String,
    /// Formatted address display name.
    pub poi_address_name: String,
}

/// Frozen per-intent Moments publication input owned by the submitting actor.
#[derive(Clone)]
pub struct MomentPostIntent {
    /// Creation timestamp in seconds.
    pub created_at: u32,
    /// Client-generated deduplication identifier.
    pub client_id: String,
    /// Post audience visibility rule.
    pub visibility: MomentPostVisibility,
    /// Friend usernames notified ("remind who to look") via `WithUserList`.
    pub with_users: Vec<String>,
    /// Optional geographic location / POI displayed on the timeline card.
    pub location: Option<MomentPostLocation>,
    /// Serialized `wc_report` device payload.
    pub wc_report: Vec<u8>,
    /// Content payload for the post.
    pub payload: MomentPostPayload,
}

fn validate_audience_users(users: &[String], own: &str, max: usize) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for user in users {
        ensure!(
            !user.is_empty()
                && user.len() <= 256
                && user != own
                && !user.chars().any(|c| c.is_whitespace() || c.is_control())
                && !user.ends_with("@chatroom")
                && !user.ends_with("@im.chatroom"),
            "Invalid Moments audience username"
        );
        if seen.insert(user.as_str()) {
            out.push(user.clone());
            ensure!(out.len() <= max, "Too many Moments audience usernames");
        }
    }
    Ok(out)
}

fn validate_tag_ids(tag_ids: &[u32]) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for &id in tag_ids {
        ensure!(id != 0, "Invalid Moments audience tag ID");
        if seen.insert(id) {
            out.push(id);
            ensure!(
                out.len() <= MAX_AUDIENCE_TAGS,
                "Too many Moments audience tags"
            );
        }
    }
    Ok(out)
}

fn encode_packed_u32(values: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 2);
    for &value in values {
        out.extend_from_slice(&p::varint(u64::from(value)));
    }
    out
}

/// Build one CGI 209 (`/cgi-bin/micromsg-bin/mmsnspost`) request body.
/// Requires a fresh non-empty `wc_report` and frozen 32-char lowercase hex `client_id`.
pub fn post_request(state: &AccountState, intent: &MomentPostIntent) -> Result<Vec<u8>> {
    crate::ordinary_identity(&state.own_username)?;
    ensure!(intent.created_at != 0, "Missing Moments post timestamp");
    ensure!(
        intent.client_id.len() == 32
            && intent
                .client_id
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "Invalid Moments post client ID"
    );
    ensure!(
        !intent.wc_report.is_empty() && intent.wc_report.len() <= MAX_REPORT_BYTES,
        "Missing or oversized Moments platform report"
    );

    let with_users =
        validate_audience_users(&intent.with_users, &state.own_username, MAX_WITH_USERS)?;
    if matches!(intent.visibility, MomentPostVisibility::OnlyMe) {
        ensure!(
            with_users.is_empty(),
            "OnlyMe Moments post cannot remind other users"
        );
    }
    let (group_users, group_tags, black_users, black_tags) = match &intent.visibility {
        MomentPostVisibility::OnlyMe | MomentPostVisibility::Friends => {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        }
        MomentPostVisibility::VisibleTo { users, tag_ids } => {
            let users = validate_audience_users(users, &state.own_username, MAX_AUDIENCE_USERS)?;
            let tags = validate_tag_ids(tag_ids)?;
            ensure!(
                !users.is_empty() || !tags.is_empty(),
                "VisibleTo Moments post requires at least one contact or tag"
            );
            (users, tags, Vec::new(), Vec::new())
        }
        MomentPostVisibility::HiddenFrom { users, tag_ids } => {
            let users = validate_audience_users(users, &state.own_username, MAX_AUDIENCE_USERS)?;
            let tags = validate_tag_ids(tag_ids)?;
            ensure!(
                !users.is_empty() || !tags.is_empty(),
                "HiddenFrom Moments post requires at least one contact or tag"
            );
            (Vec::new(), Vec::new(), users, tags)
        }
    };

    let xml = build_post_xml(&state.own_username, intent)?;
    let wc_ext = p::message(&[p::bytes(3, &p::buffer(&intent.wc_report))])?;
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;

    let mut fields = vec![
        p::bytes(1, &base),
        p::bytes(2, &p::buffer(xml.as_bytes())),
        p::uint(3, with_users.len() as u64),
    ];
    for user in &with_users {
        fields.push(p::bytes(4, &p::bytes(1, user.as_bytes())));
    }
    fields.extend([
        p::uint(5, u64::from(intent.visibility.wire_private())),
        p::uint(6, 0),
        p::bytes(7, intent.client_id.as_bytes()),
        p::uint(9, 0),
        p::uint(13, black_users.len() as u64),
    ]);
    for user in &black_users {
        fields.push(p::bytes(14, &p::bytes(1, user.as_bytes())));
    }
    fields.push(p::uint(16, group_users.len() as u64));
    for user in &group_users {
        fields.push(p::bytes(17, &p::bytes(1, user.as_bytes())));
    }
    fields.push(p::bytes(28, &p::buffer(&wc_ext)));
    fields.push(p::uint(36, black_tags.len() as u64));
    if !black_tags.is_empty() {
        fields.push(p::bytes(37, &encode_packed_u32(&black_tags)));
    }
    fields.push(p::uint(38, group_tags.len() as u64));
    if !group_tags.is_empty() {
        fields.push(p::bytes(39, &encode_packed_u32(&group_tags)));
    }

    let body = p::message(&fields)?;
    ensure!(body.len() <= MAX_BODY, "Moments post request too large");
    Ok(body)
}

/// Decode one CGI 209 response, requiring explicit `ret == 0` and a returned
/// `SnsObject` whose publisher matches the submitting account.
pub fn decode_post_response(raw: &[u8], own: &str) -> Result<MomentPost> {
    ensure!(raw.len() <= MAX_BODY, "Moments post reply too large");
    crate::ordinary_identity(own)?;
    let fields = p::decode(raw)?;
    ret(&fields)?;
    let post = decode_post(p::data(&fields, 2)?, own)?;
    ensure!(
        post.publisher == own,
        "Moments post reply publisher mismatch"
    );
    Ok(post)
}

fn validate_content(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_POST_CONTENT_BYTES,
        "Invalid Moments post text"
    );
    ensure!(
        text.chars().all(|c| matches!(c, '\t' | '\n' | '\r')
            || (!c.is_control() && c != '\u{FFFE}' && c != '\u{FFFF}')),
        "Invalid XML character in Moments post text"
    );
    Ok(())
}

fn validate_locator(url: &str) -> Result<()> {
    ensure!(
        !url.is_empty() && url.len() <= MAX_URL_BYTES,
        "Invalid Moments media locator length"
    );
    ensure!(
        url.is_ascii()
            && (url.starts_with("http://") || url.starts_with("https://"))
            && !url
                .bytes()
                .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\' || b == b'#'),
        "Invalid Moments media locator syntax"
    );
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split('/').next().unwrap_or("");
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "Invalid Moments media locator authority"
    );
    Ok(())
}

fn validate_dimensions(width: u32, height: u32, total_size: u64) -> Result<()> {
    ensure!(
        (1..=MAX_DIMENSION).contains(&width) && (1..=MAX_DIMENSION).contains(&height),
        "Invalid Moments media dimensions"
    );
    ensure!(
        (1..=MAX_MEDIA_BYTES).contains(&total_size),
        "Invalid Moments media size"
    );
    Ok(())
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(ch),
        }
    }
    out
}

fn standard_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 63) as usize] as char);
        out.push(TABLE[((triple >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn validate_xml_attr(value: &str, max_bytes: usize, label: &str) -> Result<()> {
    ensure!(value.len() <= max_bytes, "{label} exceeds budget");
    ensure!(
        value
            .chars()
            .all(|c| !c.is_control() && c != '\u{FFFE}' && c != '\u{FFFF}'),
        "Invalid XML character in {label}"
    );
    Ok(())
}

fn format_scale(scale: f32) -> String {
    if scale == 0.0 {
        "0".into()
    } else {
        format!("{scale}")
    }
}

/// Six-decimal coordinate from the shortest decimal form of the `f32`, so
/// 39.9042_f32 prints `39.904200` rather than the widened `39.904201`.
fn format_coord(value: f32) -> String {
    let shortest: f64 = value.to_string().parse().unwrap_or(f64::from(value));
    format!("{shortest:.6}")
}

fn location_xml(loc: &MomentPostLocation) -> Result<String> {
    ensure!(
        loc.latitude.is_finite() && (-90.0..=90.0).contains(&loc.latitude),
        "Invalid Moments location latitude"
    );
    ensure!(
        loc.longitude.is_finite() && (-180.0..=180.0).contains(&loc.longitude),
        "Invalid Moments location longitude"
    );
    ensure!(
        loc.poi_scale.is_finite() && loc.poi_scale >= 0.0,
        "Invalid Moments location scale"
    );
    ensure!(
        !loc.city.trim().is_empty() || !loc.poi_name.trim().is_empty(),
        "Moments location requires city or POI name"
    );
    validate_xml_attr(&loc.city, 128, "Moments city")?;
    validate_xml_attr(&loc.poi_name, 256, "Moments POI name")?;
    validate_xml_attr(&loc.poi_address, 512, "Moments POI address")?;
    validate_xml_attr(&loc.poi_info_url, 512, "Moments POI info URL")?;
    validate_xml_attr(&loc.poi_classify_id, 256, "Moments POI classify ID")?;
    validate_xml_attr(&loc.country, 128, "Moments country")?;
    validate_xml_attr(&loc.poi_address_name, 256, "Moments POI address name")?;

    let mut out = String::with_capacity(256);
    out.push_str("<location");
    if !loc.city.is_empty() {
        out.push_str(" city=\"");
        out.push_str(&xml_escape(&loc.city));
        out.push('"');
    }
    out.push_str(&format!(
        " latitude=\"{}\" longitude=\"{}\"",
        format_coord(loc.latitude),
        format_coord(loc.longitude)
    ));
    if !loc.poi_name.is_empty() {
        out.push_str(" poiName=\"");
        out.push_str(&xml_escape(&loc.poi_name));
        out.push('"');
    }
    if !loc.poi_address.is_empty() {
        out.push_str(" poiAddress=\"");
        out.push_str(&xml_escape(&loc.poi_address));
        out.push('"');
    }
    out.push_str(" poiScale=\"");
    out.push_str(&format_scale(loc.poi_scale));
    out.push('"');
    if !loc.poi_info_url.is_empty() {
        out.push_str(" poiInfoUrl=\"");
        out.push_str(&xml_escape(&loc.poi_info_url));
        out.push('"');
    }
    if !loc.poi_classify_id.is_empty() {
        out.push_str(" poiClassifyId=\"");
        out.push_str(&xml_escape(&loc.poi_classify_id));
        out.push('"');
    }
    out.push_str(&format!(
        " poiClassifyType=\"{}\" poiClickableStatus=\"{}\"",
        loc.poi_classify_type, loc.poi_clickable_status
    ));
    if !loc.country.is_empty() {
        out.push_str(" country=\"");
        out.push_str(&xml_escape(&loc.country));
        out.push('"');
    }
    if !loc.poi_address_name.is_empty() {
        out.push_str(" poiAddressName=\"");
        out.push_str(&xml_escape(&loc.poi_address_name));
        out.push('"');
    }
    out.push_str("/>");
    Ok(out)
}

fn build_post_xml(username: &str, intent: &MomentPostIntent) -> Result<String> {
    let (content_desc, content_style, media_xml, experiments_xml) = match &intent.payload {
        MomentPostPayload::PlainText { content } => {
            validate_content(content)?;
            (xml_escape(content), 2u32, String::new(), String::new())
        }
        MomentPostPayload::SingleImage { image } => {
            validate_locator(&image.url)?;
            validate_locator(&image.thumb_url)?;
            validate_dimensions(image.width, image.height, image.total_size)?;
            (String::new(), 1, image_media_xml(image), String::new())
        }
        MomentPostPayload::SingleImageText { content, image } => {
            validate_content(content)?;
            validate_locator(&image.url)?;
            validate_locator(&image.thumb_url)?;
            validate_dimensions(image.width, image.height, image.total_size)?;
            (
                xml_escape(content),
                1,
                image_media_xml(image),
                String::new(),
            )
        }
        MomentPostPayload::Images { images } => {
            let media = images_media_xml(images)?;
            (String::new(), 1, media, String::new())
        }
        MomentPostPayload::ImagesText { content, images } => {
            validate_content(content)?;
            let media = images_media_xml(images)?;
            (xml_escape(content), 1, media, String::new())
        }
        MomentPostPayload::SingleVideo { video, multi_spec } => {
            let (media, exp) = video_media_and_experiments_xml(video, multi_spec.as_ref())?;
            (String::new(), 15, media, exp)
        }
        MomentPostPayload::SingleVideoText {
            content,
            video,
            multi_spec,
        } => {
            validate_content(content)?;
            let (media, exp) = video_media_and_experiments_xml(video, multi_spec.as_ref())?;
            (xml_escape(content), 15, media, exp)
        }
    };

    let location_element = intent
        .location
        .as_ref()
        .map(location_xml)
        .transpose()?
        .unwrap_or_default();

    let mut xml = String::with_capacity(
        512 + content_desc.len() + location_element.len() + media_xml.len() + experiments_xml.len(),
    );
    xml.push_str("<TimelineObject>");
    xml.push_str("<id>0</id>");
    xml.push_str("<username>");
    xml.push_str(&xml_escape(username));
    xml.push_str("</username>");
    xml.push_str("<createTime>");
    xml.push_str(&intent.created_at.to_string());
    xml.push_str("</createTime>");
    xml.push_str("<contentDesc>");
    xml.push_str(&content_desc);
    xml.push_str("</contentDesc>");
    xml.push_str("<contentDescShowType>0</contentDescShowType>");
    xml.push_str("<contentDescScene>0</contentDescScene>");
    xml.push_str("<private>");
    xml.push_str(&intent.visibility.wire_private().to_string());
    xml.push_str("</private>");
    xml.push_str("<sourceUserName/><sourceNickName/><publicPhotoAccountUserName/><publicPhotoAccountNickName/>");
    xml.push_str("<sightFolded>0</sightFolded><showFlag>0</showFlag>");
    xml.push_str(&location_element);
    xml.push_str("<ContentObject>");
    xml.push_str("<contentStyle>");
    xml.push_str(&content_style.to_string());
    xml.push_str("</contentStyle>");
    xml.push_str("<title/><description/>");
    if media_xml.is_empty() {
        xml.push_str("<mediaList/>");
    } else {
        xml.push_str("<mediaList>");
        xml.push_str(&media_xml);
        xml.push_str("</mediaList>");
    }
    xml.push_str(&experiments_xml);
    xml.push_str("</ContentObject></TimelineObject>");
    Ok(xml)
}

fn image_media_xml(image: &MomentUploadedImage) -> String {
    format!(
        "<media><id>0</id><type>2</type><title/><description/><private>0</private><userData/><subType>0</subType><videoSize width=\"{w}\" height=\"{h}\"/><url type=\"1\">{url}</url><thumb type=\"1\">{thumb}</thumb><size width=\"{w}\" height=\"{h}\" totalSize=\"{size}\"/></media>",
        w = image.width,
        h = image.height,
        url = xml_escape(&image.url),
        thumb = xml_escape(&image.thumb_url),
        size = image.total_size,
    )
}

fn images_media_xml(images: &[MomentUploadedImage]) -> Result<String> {
    ensure!(
        !images.is_empty() && images.len() <= MAX_MOMENT_POST_IMAGES,
        "Invalid Moments image count"
    );
    let mut out = String::with_capacity(images.len() * 256);
    for image in images {
        validate_locator(&image.url)?;
        validate_locator(&image.thumb_url)?;
        validate_dimensions(image.width, image.height, image.total_size)?;
        out.push_str(&image_media_xml(image));
    }
    Ok(out)
}

fn video_media_and_experiments_xml(
    video: &MomentUploadedVideo,
    multi_spec: Option<&MomentVideoMultiSpec>,
) -> Result<(String, String)> {
    validate_locator(&video.url)?;
    validate_locator(&video.thumb_url)?;
    validate_dimensions(video.width, video.height, video.total_size)?;
    ensure!(
        video.md5.len() == 32 && video.md5.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Moments video MD5"
    );
    let media = format!(
        "<media><id>0</id><type>6</type><title/><description/><private>0</private><userData/><subType>0</subType><videoSize width=\"{w}\" height=\"{h}\"/><url type=\"1\" md5=\"{md5}\">{url}</url><thumb type=\"1\">{thumb}</thumb><size width=\"{w}\" height=\"{h}\" totalSize=\"{size}\"/><videoDuration>{dur}</videoDuration></media>",
        w = video.width,
        h = video.height,
        md5 = xml_escape(&video.md5),
        url = xml_escape(&video.url),
        thumb = xml_escape(&video.thumb_url),
        size = video.total_size,
        dur = video.duration_seconds,
    );
    let experiments = if let Some(spec) = multi_spec {
        ensure!(
            spec.quality_level > 0
                && !spec.raw_multi_spec.is_empty()
                && spec.raw_multi_spec.len() <= MAX_MULTI_SPEC_BYTES,
            "Invalid Moments video multi-spec config"
        );
        let encoded_spec = standard_base64(spec.raw_multi_spec.as_bytes());
        format!(
            "<snsExperiments><experiment><id>clicfg_sns_video_improve_quality_multi</id><value>{q}</value></experiment><experiment><id>clicfg_sns_video_multi_spec</id><value>{spec}</value></experiment></snsExperiments>",
            q = spec.quality_level,
            spec = encoded_spec,
        )
    } else {
        String::new()
    };
    Ok((media, experiments))
}
