//! Timeline reads and single, account-scoped Moments actions.
//! IDs remain decimal strings at application boundaries. No function retries a write.
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

const MAX_BODY: usize = 1024 * 1024;
const MAX_OBJECTS: usize = 512;

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;

#[path = "moments_crypto.rs"]
mod moments_crypto;

pub use crate::media::large_cdn_config::{decode_sns_normal_cdn_config, SnsNormalCdnRoute};

#[path = "moments_media.rs"]
mod media;
pub use media::{
    media_url, MomentCommentEmoji, MomentCommentImage, MomentMedia, MomentMediaSource, MomentShare,
};

#[path = "moments_sync.rs"]
mod sync;
pub use sync::{
    decode_moments_sync, merge_moments_sync_key, moments_sync_request,
    moments_sync_request_with_mode, MomentsSyncAction, MomentsSyncActionGroup, MomentsSyncBatch,
    MomentsSyncCommand, MomentsSyncWireMode, MOMENTS_SYNC_SELECTOR,
};

#[path = "moments_post.rs"]
mod post;
pub use post::{
    decode_post_response, post_request, MomentPostIntent, MomentPostLocation, MomentPostPayload,
    MomentPostVisibility, MomentUploadedImage, MomentUploadedVideo, MomentVideoMultiSpec,
    MAX_MOMENT_POST_IMAGES,
};

#[path = "moments_report.rs"]
mod report;
pub use report::{
    build_moment_platform_report, encode_moment_platform_report_body,
    encode_moment_platform_report_wrapper, MomentPlatformReportInput, MomentPlatformReportKey,
};

#[path = "moments_upload.rs"]
mod upload;
pub use upload::{
    encode_sns_kv, sns_declared_upload_bytes, sns_rsa_wrap, sns_upload_header_selector,
    upload_sns_media_async, SnsCdnFileMode, SnsCdnHeader, SnsCdnKvBody, SnsCdnKvEntry,
    SnsCdnRsaPublicKey, SnsCdnUploadKey, SnsCdnUploadResponse, SnsUploadError, SnsUploadReceipt,
    SnsUploadRequest, SNS_CDN_AES_BLOCK_BYTES, SNS_CDN_CHUNK_BYTES, SNS_CDN_HEADER_BYTES,
};

/// Account-owned continuation data. Do not log or reuse across accounts.
#[derive(Clone, Default)]
pub struct TimelineCursor {
    /// Zero for a first page; otherwise a retained timeline boundary.
    pub max_id: u64,
    /// Second local-cache boundary; zero when no older cached window exists.
    pub filter_id: u64,
    /// First-page hash supplied by the same account's last successful read.
    pub md5: String,
    /// Inner timeline continuation bytes.
    pub session: Vec<u8>,
    /// Inner secondary continuation bytes.
    pub secondary_session: Vec<u8>,
}

/// Explicit inputs for an ordinary first page or refresh, scoped by the host to
/// the same account/device generation as its BaseRequest. No defaults or I/O.
/// Empty caches are a caller decision, not evidence of server acceptance.
pub struct TimelineFirstPageInput<'a> {
    /// Same-account first-page hash; never computed or loaded by this encoder.
    pub cached_first_page_md5: &'a str,
    /// Inner timeline continuation bytes, not a serialized buffer wrapper.
    pub timeline_session_data: &'a [u8],
    /// Complete host-owned UTF-8 advertising profile JSON. The encoder preserves
    /// it verbatim; the host must validate JSON and platform feature eligibility.
    pub ad_request_data_json: &'a str,
    /// Inner secondary continuation bytes; independent of the timeline buffer.
    pub weishang_session_data: &'a [u8],
}

/// A displayed person, not a contact authorization.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentPerson {
    /// Account identifier.
    pub username: String,
    /// Server display name, with identifier fallback in the UI.
    pub nickname: String,
}
/// A comment under one specific post.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentComment {
    /// Signed, full-width deletion identifier; absent IDs are not deletable.
    pub id: Option<i32>,
    /// Author identifier.
    pub username: String,
    /// Author display name.
    pub nickname: String,
    /// Plain comment text.
    pub content: String,
    /// Seconds reported in the comment.
    pub created_at: u32,
    /// Target author username when this comment is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_username: Option<String>,
    /// Target comment ID when this comment is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_comment_id: Option<i32>,
    /// Images attached to this comment (`SnsCommentInfo` field 21).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MomentCommentImage>,
    /// Stickers/emojis attached to this comment (`SnsCommentInfo` field 15).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emojis: Vec<MomentCommentEmoji>,
}
/// Display location parsed from `<TimelineObject><location .../></TimelineObject>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MomentLocation {
    /// City name (when supplied).
    pub city: String,
    /// Point-of-interest or venue name (when supplied).
    pub poi_name: String,
    /// Optional street/detailed address.
    pub poi_address: String,
    /// Finite latitude when valid in `-90.0..=90.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    /// Finite longitude when valid in `-180.0..=180.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
}

/// One authenticated timeline object. This does not authenticate its source.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentPost {
    /// Complete unsigned object ID in decimal, never a JSON floating-point number.
    pub id: String,
    /// Publisher of this exact object.
    pub publisher: String,
    /// Server nickname.
    pub nickname: String,
    /// Object creation seconds.
    pub created_at: u32,
    /// Plain description extracted from bounded XML.
    pub content: String,
    /// Optional location parsed from bounded `<location>` XML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<MomentLocation>,
    /// Number of advertised media items; media URLs are not fetched by this codec.
    pub media_count: usize,
    /// Display metadata only; media locators stay inside the account host.
    pub media: Vec<MomentMedia>,
    /// Bounded XML layout diagnostic, without element text or attributes.
    pub media_issue: Option<String>,
    /// Optional sharing card; its cover is not the shared content itself.
    pub share: Option<MomentShare>,
    /// Like state when supplied by the supported scalar profile.
    pub liked: Option<bool>,
    /// Reported like count.
    pub like_count: Option<u32>,
    /// Reported comment count.
    pub comment_count: Option<u32>,
    /// Returned like entries, which may be a partial list.
    pub likes: Vec<MomentPerson>,
    /// Returned comments. The host must restrict deletion to its own author.
    pub comments: Vec<MomentComment>,
    /// Non-zero when the server reports this object deleted (`SnsObject` field 25).
    #[serde(default)]
    pub delete_flag: u32,
    /// Exact source object for readback/version checks; never expose to the UI.
    #[serde(skip)]
    pub raw: Vec<u8>,
}
/// Next-page state for `mmsnsuserpage`; owned by the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserPageCursor {
    /// Server-supplied `firstPageMd5` token.
    pub md5: String,
    /// Lowest post ID seen so far (`maxId` for next page).
    pub max_id: u64,
}
/// Verified-return-code user album (`mmsnsuserpage`) response.
pub struct MomentsUserPage {
    /// Decoded posts in wire order.
    pub posts: Vec<MomentPost>,
    /// Cursor for fetching the next page.
    pub cursor: UserPageCursor,
    /// Total post count reported by the server, when available.
    pub total_count: Option<u32>,
    /// Optional server tip/status message (e.g. visibility notice).
    pub ret_tips: Option<String>,
    /// Continuation post ID hint, when supplied.
    pub continue_id: Option<u64>,
    /// True when the page content matched the supplied `md5`.
    pub unchanged: bool,
    /// Non-error terminal/visibility codes (e.g. 203, 207, 2001..2005) indicating no further pages.
    pub reached_end: bool,
    /// True when the server returned a privacy/visibility restriction code (2001, 2003, 2004, 2005).
    pub visibility_restricted: bool,
}
/// Verified-return-code timeline response, before host cache policy.
pub struct MomentsPage {
    /// Decoded objects in wire order.
    pub posts: Vec<MomentPost>,
    /// Next read components. No automatic next request is submitted.
    pub cursor: TimelineCursor,
    /// Positive first-page unchanged-cache indication, not end of feed.
    pub unchanged: bool,
}

fn scalar32(fields: &[p::Field], n: u32) -> Result<Option<u32>> {
    match p::optional(fields, n)? {
        Some(p::Value::Varint(v)) => Ok(Some(u32::try_from(*v)?)),
        None => Ok(None),
        _ => anyhow::bail!("Invalid Moments scalar"),
    }
}
fn text(fields: &[p::Field], n: u32, limit: usize) -> Result<String> {
    let bytes = p::optional_data(fields, n)?.unwrap_or_default();
    ensure!(bytes.len() <= limit, "Moments text too large");
    Ok(std::str::from_utf8(bytes)?.to_owned())
}
fn buffer(bytes: &[u8]) -> Result<Vec<u8>> {
    let fields = p::decode(bytes)?;
    let data = p::data(&fields, 2)?;
    ensure!(
        p::scalar(&fields, 1)? == data.len() as u64,
        "Moments buffer length mismatch"
    );
    Ok(data.to_vec())
}
fn optional_buffer(fields: &[p::Field], n: u32) -> Result<Option<Vec<u8>>> {
    p::optional_data(fields, n)?.map(buffer).transpose()
}
fn ret(fields: &[p::Field]) -> Result<()> {
    let base = p::decode(p::data(fields, 1)?)?;
    let code = i32::try_from(p::scalar(&base, 1)? as i64)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)
}
/// Encode only an ordinary first page/refresh with both cursors fixed to zero.
/// The nonempty BaseRequest is structurally checked, not authenticated here.
/// This is an offline wire builder, not proof of iOS/server compatibility.
pub fn timeline_first_page_request(
    base_request: &[u8],
    input: &TimelineFirstPageInput<'_>,
) -> Result<Vec<u8>> {
    encode_timeline_request(base_request, input, 0, 0)
}

fn encode_timeline_request(
    base_request: &[u8],
    input: &TimelineFirstPageInput<'_>,
    max_id: u64,
    filter_id: u64,
) -> Result<Vec<u8>> {
    ensure!(!base_request.is_empty(), "Missing Moments BaseRequest");
    ensure!(
        input.cached_first_page_md5.len() <= 4096,
        "Moments hash too large"
    );
    ensure!(
        !input.ad_request_data_json.trim().is_empty()
            && input.ad_request_data_json.len() <= 64 * 1024,
        "Invalid Moments feature profile"
    );
    // Budget before decoding/cloning payloads. Wire wrappers add overhead, so the
    // completed body is checked separately as well. This is a local limit.
    let size = [
        input.cached_first_page_md5.as_bytes(),
        input.timeline_session_data,
        input.ad_request_data_json.as_bytes(),
        input.weishang_session_data,
    ]
    .iter()
    .try_fold(base_request.len(), |size, bytes| {
        size.checked_add(bytes.len())
    })
    .ok_or_else(|| anyhow::anyhow!("Moments request size overflow"))?;
    ensure!(size <= MAX_BODY, "Moments request input too large");
    p::decode(base_request)?;
    let body = p::message(&[
        p::bytes(1, base_request),
        p::bytes(2, input.cached_first_page_md5.as_bytes()),
        p::uint(3, max_id),
        p::uint(4, filter_id),
        p::uint(5, 0),
        p::uint(6, 0),
        p::bytes(7, &p::buffer(input.timeline_session_data)),
        p::uint(8, 1),
        p::uint(11, 0),
        p::uint(13, 0),
        p::uint(14, 0),
        p::uint(15, 0),
        p::uint(16, 0),
        p::bytes(20, &p::buffer(input.ad_request_data_json.as_bytes())),
        p::bytes(29, &p::buffer(input.weishang_session_data)),
    ])?;
    ensure!(body.len() <= MAX_BODY, "Moments encoded request too large");
    Ok(body)
}

/// Build an account actor's ordinary first/next-page body. The supplied JSON
/// receives structural validation, not validation of platform feature gates.
pub fn timeline_request(
    state: &AccountState,
    cursor: &TimelineCursor,
    ad_json: &str,
) -> Result<Vec<u8>> {
    ensure!(
        ad_json.len() <= 64 * 1024,
        "Invalid Moments feature profile"
    );
    let json: serde_json::Value = serde_json::from_str(ad_json)?;
    ensure!(
        json.is_object() && json.get("snsAdRequestDataType").and_then(|v| v.as_u64()) == Some(1),
        "Invalid Moments feature profile"
    );
    ensure!(
        cursor.max_id != 0 || cursor.filter_id == 0,
        "Invalid Moments first-page boundary"
    );
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    let input = TimelineFirstPageInput {
        cached_first_page_md5: if cursor.max_id == 0 { &cursor.md5 } else { "" },
        timeline_session_data: &cursor.session,
        ad_request_data_json: ad_json,
        weishang_session_data: &cursor.secondary_session,
    };
    if cursor.max_id == 0 {
        timeline_first_page_request(&base, &input)
    } else {
        encode_timeline_request(&base, &input, cursor.max_id, cursor.filter_id)
    }
}
/// Decode one successful timeline page. Empty objects do not by themselves prove EOF.
pub fn decode_timeline(raw: &[u8], prior: &TimelineCursor, own: &str) -> Result<MomentsPage> {
    ensure!(raw.len() <= MAX_BODY, "Moments page too large");
    let fields = p::decode(raw)?;
    ret(&fields)?;
    let objects: Vec<_> = fields.iter().filter(|f| f.number == 4).collect();
    ensure!(objects.len() <= MAX_OBJECTS, "Too many Moments objects");
    ensure!(
        scalar32(&fields, 3)? == Some(objects.len() as u32),
        "Moments object count mismatch"
    );
    let mut posts = Vec::new();
    for object in objects {
        let p::Value::Bytes(bytes) = &object.value else {
            anyhow::bail!("Invalid Moments object");
        };
        posts.push(decode_post(bytes, own)?);
    }
    let md5 = text(&fields, 2, 4096)?;
    let unchanged = prior.max_id == 0
        && posts.is_empty()
        && !prior.md5.is_empty()
        && md5 == prior.md5
        && scalar32(&fields, 6)?.unwrap_or(0) != 0;
    let mut cursor = prior.clone();
    if prior.max_id == 0 {
        cursor.md5 = md5;
    }
    if let Some(v) = optional_buffer(&fields, 11)? {
        cursor.session = v;
    }
    if let Some(v) = optional_buffer(&fields, 25)? {
        cursor.secondary_session = v;
    }
    if let Some(post) = posts.last() {
        cursor.max_id = post.id.parse()?;
        cursor.filter_id = 0;
    }
    Ok(MomentsPage {
        posts,
        cursor,
        unchanged,
    })
}
/// Build an account actor's `mmsnsuserpage` (CGI 212) request for self or a contact.
pub fn user_page_request(
    state: &AccountState,
    username: &str,
    cursor: &UserPageCursor,
) -> Result<Vec<u8>> {
    crate::ordinary_identity(username)?;
    ensure!(cursor.md5.len() <= 4096, "Moments hash too large");
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    let first_page_md5 = if cursor.max_id == 0 {
        cursor.md5.as_bytes()
    } else {
        b""
    };
    let pull_type = 0u64;
    let body = p::message(&[
        p::bytes(1, &base),
        p::bytes(2, first_page_md5),
        p::bytes(3, username.as_bytes()),
        p::uint(4, cursor.max_id),
        p::uint(5, 0),
        p::uint(6, 0),
        p::uint(7, 0),
        p::uint(8, 0),
        p::uint(9, pull_type),
    ])?;
    ensure!(
        body.len() <= MAX_BODY,
        "Moments user page request too large"
    );
    Ok(body)
}
/// Decode one `mmsnsuserpage` response.
pub fn decode_user_page(raw: &[u8], prior: &UserPageCursor, own: &str) -> Result<MomentsUserPage> {
    ensure!(raw.len() <= MAX_BODY, "Moments user page too large");
    let fields = p::decode(raw)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    let code = i32::try_from(p::scalar(&base, 1)? as i64)?;
    let visibility_restricted = matches!(code, 2001 | 2003 | 2004 | 2005);
    let reached_end = matches!(code, 202 | 203 | 207) || visibility_restricted;
    if !reached_end {
        crate::ServiceRejected::check(crate::Service::Moments, code)?;
    }
    let objects: Vec<_> = fields.iter().filter(|f| f.number == 4).collect();
    ensure!(objects.len() <= MAX_OBJECTS, "Too many Moments objects");
    if let Some(declared) = scalar32(&fields, 3)? {
        ensure!(
            declared == objects.len() as u32,
            "Moments user page object count mismatch"
        );
    }
    let mut regular_posts = Vec::with_capacity(objects.len());
    for object in objects {
        let p::Value::Bytes(bytes) = &object.value else {
            anyhow::bail!("Invalid Moments object");
        };
        regular_posts.push(decode_post(bytes, own)?);
    }
    let top_objects: Vec<_> = fields.iter().filter(|f| f.number == 19).collect();
    ensure!(
        top_objects.len() <= MAX_OBJECTS,
        "Too many pinned Moments objects"
    );
    let mut posts = Vec::with_capacity(top_objects.len() + regular_posts.len());
    if prior.max_id == 0 && !top_objects.is_empty() {
        let mut seen_ids = std::collections::HashSet::with_capacity(regular_posts.len());
        for post in &regular_posts {
            seen_ids.insert(post.id.clone());
        }
        for object in top_objects {
            let p::Value::Bytes(bytes) = &object.value else {
                anyhow::bail!("Invalid pinned Moments object");
            };
            let post = decode_post(bytes, own)?;
            if seen_ids.insert(post.id.clone()) {
                posts.push(post);
            }
        }
    }
    let last_regular_id = regular_posts.last().map(|p| p.id.clone());
    posts.extend(regular_posts);
    let md5 = text(&fields, 2, 4096)?;
    let total_count = scalar32(&fields, 5)?;
    let primary_continue_id = match p::optional(&fields, 11)? {
        Some(p::Value::Varint(v)) => Some(*v),
        None => None,
        _ => anyhow::bail!("Invalid Moments continue ID"),
    };
    let secondary_continue_id = match p::optional(&fields, 20)? {
        Some(p::Value::Varint(v)) => Some(*v),
        None => None,
        _ => anyhow::bail!("Invalid Moments secondary continue ID"),
    };
    let continue_id = primary_continue_id
        .filter(|&v| v != 0)
        .or_else(|| secondary_continue_id.filter(|&v| v != 0))
        .or(primary_continue_id);
    let ret_tips = p::optional_data(&fields, 12)?
        .map(|b| {
            ensure!(b.len() <= 1024, "Moments tips too large");
            Ok(std::str::from_utf8(b)?.to_owned())
        })
        .transpose()?
        .filter(|s| !s.is_empty());
    let unchanged =
        prior.max_id == 0 && posts.is_empty() && !prior.md5.is_empty() && md5 == prior.md5;
    let mut cursor = prior.clone();
    if prior.max_id == 0 {
        cursor.md5 = md5;
    }
    if let Some(id) = last_regular_id {
        cursor.max_id = id.parse()?;
    } else if let Some(cid) = continue_id.filter(|&v| v != 0) {
        cursor.max_id = cid;
    }
    Ok(MomentsUserPage {
        posts,
        cursor,
        total_count,
        ret_tips,
        continue_id,
        unchanged,
        reached_end,
        visibility_restricted,
    })
}
fn parse_location_element(doc: &roxmltree::Document<'_>) -> Option<MomentLocation> {
    let node = doc
        .descendants()
        .find(|n| n.is_element() && n.has_tag_name("location"))?;
    let clean = |attr: &str, max_bytes: usize| -> Option<String> {
        let raw = node.attribute(attr).unwrap_or("").trim();
        if raw.len() > max_bytes || raw.chars().any(|c| c.is_control()) {
            return None;
        }
        Some(raw.to_owned())
    };
    let city = clean("city", 128)?;
    let poi_name = clean("poiName", 256)?;
    if city.is_empty() && poi_name.is_empty() {
        return None;
    }
    let poi_address = clean("poiAddress", 512).unwrap_or_default();
    let latitude = node
        .attribute("latitude")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && (-90.0..=90.0).contains(v));
    let longitude = node
        .attribute("longitude")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v));
    Some(MomentLocation {
        city,
        poi_name,
        poi_address,
        latitude,
        longitude,
    })
}

/// Decode a post, including bounded plain text and separately typed comments.
pub fn decode_post(raw: &[u8], own: &str) -> Result<MomentPost> {
    ensure!(raw.len() <= MAX_BODY, "Moments object too large");
    let fields = p::decode(raw)?;
    let id = p::scalar(&fields, 1)?;
    ensure!(id != 0, "Missing Moments object ID");
    let publisher = text(&fields, 2, 256)?;
    crate::ordinary_identity(&publisher)?;
    let nickname = text(&fields, 3, 1024)?;
    let mut content = String::new();
    let mut location = None;
    let mut media_count = 0;
    let mut media = Vec::new();
    let mut media_issue = None;
    let mut share = None;
    if let Some(xml) = optional_buffer(&fields, 5)? {
        ensure!(xml.len() <= 256 * 1024, "Moments description too large");
        if !xml.is_empty() {
            let doc = roxmltree::Document::parse(std::str::from_utf8(&xml)?)?;
            if let Some(author) = doc
                .descendants()
                .find(|n| n.has_tag_name("username"))
                .and_then(|n| n.text())
            {
                ensure!(author == publisher, "Moments publisher mismatch");
            }
            content = doc
                .descendants()
                .find(|n| n.has_tag_name("contentDesc"))
                .and_then(|n| n.text())
                .unwrap_or("")
                .to_owned();
            ensure!(content.len() <= 64 * 1024, "Moments description too large");
            location = parse_location_element(&doc);
            media_count = doc
                .descendants()
                .filter(|n| n.has_tag_name("media"))
                .count()
                .min(128);
            media = media::parse(&doc);
            share = media::share(&doc);
            if media_count > 0 && media.is_empty() {
                media_issue = Some(media::layout(&doc));
            }
        }
    }
    let mut comments = Vec::new();
    let mut likes = Vec::new();
    for field in fields.iter().filter(|f| f.number == 9 || f.number == 12) {
        ensure!(
            comments.len() + likes.len() < 4096,
            "Too many Moments interactions"
        );
        let p::Value::Bytes(bytes) = &field.value else {
            anyhow::bail!("Invalid Moments interaction");
        };
        let item = p::decode(bytes)?;
        let username = text(&item, 1, 256)?;
        crate::ordinary_identity(&username)?;
        let nickname = text(&item, 2, 1024)?;
        if field.number == 9 {
            likes.push(MomentPerson { username, nickname });
            continue;
        }
        if scalar32(&item, 13)?.unwrap_or(0) != 0 {
            continue;
        }
        let id = match p::optional(&item, 7)? {
            Some(p::Value::Varint(v)) => Some(i32::try_from(*v as i64)?).filter(|v| *v != 0),
            None => None,
            _ => anyhow::bail!("Invalid Moments comment ID"),
        };
        let reply_comment_id = match p::optional(&item, 8)? {
            Some(p::Value::Varint(v)) => Some(i32::try_from(*v as i64)?).filter(|v| *v != 0),
            None => None,
            _ => anyhow::bail!("Invalid Moments reply comment ID"),
        };
        let reply_username = {
            let raw = text(&item, 9, 256)?;
            if raw.is_empty() {
                None
            } else {
                Some(raw)
            }
        };
        let mut emojis = Vec::new();
        for (idx, ef) in item.iter().filter(|f| f.number == 15).take(16).enumerate() {
            if let p::Value::Bytes(eb) = &ef.value {
                if let Ok(parsed) = media::parse_comment_emoji(idx as u32, eb) {
                    emojis.push(parsed);
                }
            }
        }
        let mut images = Vec::new();
        for (idx, imf) in item.iter().filter(|f| f.number == 21).take(16).enumerate() {
            if let p::Value::Bytes(imb) = &imf.value {
                if let Ok(parsed) = media::parse_comment_image(idx as u32, imb) {
                    images.push(parsed);
                }
            }
        }
        comments.push(MomentComment {
            id,
            username,
            nickname,
            content: text(&item, 5, 16 * 1024)?,
            created_at: scalar32(&item, 6)?.unwrap_or(0),
            reply_username,
            reply_comment_id,
            images,
            emojis,
        });
    }
    let supplied_liked = scalar32(&fields, 6)?.map(|value| value != 0);
    let own_in_list = likes.iter().any(|v| v.username == own);
    let liked = match (supplied_liked, own_in_list) {
        // Conflicting snapshots must not authorize a toggle.
        (Some(false), true) => None,
        (None, true) => Some(true),
        (flag, _) => flag,
    };
    Ok(MomentPost {
        id: id.to_string(),
        publisher,
        nickname,
        created_at: scalar32(&fields, 4)?.unwrap_or(0),
        content,
        location,
        media_count,
        media,
        media_issue,
        share,
        liked,
        like_count: scalar32(&fields, 7)?,
        comment_count: scalar32(&fields, 10)?,
        likes,
        comments,
        delete_flag: scalar32(&fields, 25)?.unwrap_or(0),
        raw: raw.to_vec(),
    })
}
/// Build a read of one object; no mutation.
pub fn detail_request(state: &AccountState, id: u64) -> Result<Vec<u8>> {
    ensure!(id != 0, "Missing Moments object ID");
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, id),
        p::uint(3, 0),
    ])
}
/// Decode an object reply, returning `Ok(None)` when the server returns `Ret == 0`
/// with an absent, empty, or zero-ID object (indicating the post was deleted).
pub fn decode_detail_or_deleted(raw: &[u8], id: u64, own: &str) -> Result<Option<MomentPost>> {
    ensure!(raw.len() <= MAX_BODY, "Moments detail too large");
    let fields = p::decode(raw)?;
    ret(&fields)?;
    let Some(object_bytes) = p::optional_data(&fields, 2)? else {
        return Ok(None);
    };
    if object_bytes.is_empty() {
        return Ok(None);
    }
    let obj_fields = p::decode(object_bytes)?;
    let obj_id = match p::optional(&obj_fields, 1)? {
        Some(p::Value::Varint(v)) => *v,
        _ => 0,
    };
    if obj_id == 0 {
        return Ok(None);
    }
    let create_time = scalar32(&obj_fields, 4)?.unwrap_or(0);
    let publisher = p::optional_data(&obj_fields, 2)?.unwrap_or_default();
    if create_time == 0 && publisher.is_empty() {
        return Ok(None);
    }
    let post = decode_post(object_bytes, own)?;
    ensure!(post.id == id.to_string(), "Moments reply target mismatch");
    Ok(Some(post))
}
/// Decode an object reply and require the complete intended target ID.
pub fn decode_detail(raw: &[u8], id: u64, own: &str) -> Result<MomentPost> {
    decode_detail_or_deleted(raw, id, own)?
        .ok_or_else(|| anyhow::anyhow!("Moments object deleted or missing"))
}
/// Target comment metadata when replying to an existing comment.
pub struct MomentReplyTarget<'a> {
    /// Target comment author username.
    pub username: &'a str,
    /// Target comment author display name.
    pub display_name: &'a str,
    /// Target signed comment ID.
    pub comment_id: i32,
}
/// Frozen action data owned by the submitting account actor.
pub struct MomentAction<'a> {
    /// Full post ID.
    pub object_id: u64,
    /// Publisher obtained from that exact post.
    pub publisher: &'a str,
    /// Authenticated sender display name, not an arbitrary contact remark.
    pub own_display_name: &'a str,
    /// Empty for like; nonempty ordinary text for comment.
    pub content: &'a str,
    /// Exactly 1 (like) or 2 (ordinary comment).
    pub action_type: u32,
    /// Frozen creation seconds.
    pub created_at: u32,
    /// Reserved preincrement sequence; not a promise of server deduplication.
    pub sequence: u64,
    /// Optional reply target (only valid when `action_type == 2`).
    pub reply_to: Option<MomentReplyTarget<'a>>,
}
/// Build a single like, plain comment, or reply to an existing comment.
pub fn action_request(state: &AccountState, action: &MomentAction<'_>) -> Result<Vec<u8>> {
    ensure!(
        action.object_id != 0 && action.created_at != 0,
        "Missing Moments action identity"
    );
    crate::ordinary_identity(action.publisher)?;
    crate::ordinary_identity(&state.own_username)?;
    ensure!(
        !action.own_display_name.is_empty() && action.own_display_name.len() <= 1024,
        "Missing Moments sender display name"
    );
    ensure!(
        (action.action_type == 1 && action.content.is_empty() && action.reply_to.is_none())
            || (action.action_type == 2
                && !action.content.trim().is_empty()
                && action.content.len() <= 2000),
        "Invalid Moments action"
    );
    let mut actor_fields = vec![
        p::bytes(1, state.own_username.as_bytes()),
        p::bytes(
            2,
            action
                .reply_to
                .as_ref()
                .map_or(action.publisher, |r| r.username)
                .as_bytes(),
        ),
        p::bytes(3, action.own_display_name.as_bytes()),
        p::bytes(
            4,
            action
                .reply_to
                .as_ref()
                .map_or(action.publisher, |r| r.display_name)
                .as_bytes(),
        ),
        p::uint(5, action.action_type as u64),
        p::uint(6, 0),
        p::uint(7, action.created_at as u64),
        p::bytes(8, action.content.as_bytes()),
    ];
    let mut group_fields = vec![p::uint(1, action.object_id)];
    if let Some(reply) = &action.reply_to {
        crate::ordinary_identity(reply.username)?;
        ensure!(
            !reply.display_name.is_empty() && reply.display_name.len() <= 1024,
            "Missing Moments reply target display name"
        );
        ensure!(reply.comment_id != 0, "Missing Moments reply comment ID");
        actor_fields.push(p::int32(9, reply.comment_id));
        actor_fields.push(p::int32(23, 0));
        let actor = p::message(&actor_fields)?;
        let refer_actor = p::message(&[
            p::bytes(1, state.own_username.as_bytes()),
            p::bytes(3, action.own_display_name.as_bytes()),
            p::uint(5, 2),
            p::uint(6, 0),
        ])?;
        group_fields.push(p::bytes(3, &actor));
        group_fields.push(p::bytes(4, &refer_actor));
    } else {
        actor_fields.push(p::int32(23, 0));
        let actor = p::message(&actor_fields)?;
        group_fields.push(p::bytes(3, &actor));
    }
    let group = p::message(&group_fields)?;
    let client = format!(
        "sns_comment:{}_{}_{}",
        action.object_id, action.created_at, action.sequence
    );
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &group),
        p::bytes(3, client.as_bytes()),
    ])
}
/// Build deletion of one explicitly selected own post, not an unlike or a
/// comment deletion. The caller must obtain the selected object through an
/// authenticated fresh read and recheck user confirmation/account scope before
/// submission. Raw identity and displayed identity must agree; cached display
/// names or mutable UI flags do not establish ownership. This function does no I/O.
pub fn delete_own_post_request(state: &AccountState, selected: &MomentPost) -> Result<Vec<u8>> {
    crate::ordinary_identity(&state.own_username)?;
    let original = decode_post(&selected.raw, &state.own_username)?;
    ensure!(
        original.id == selected.id
            && original.publisher == selected.publisher
            && original.publisher == state.own_username,
        "Moments post is not owned by this account"
    );
    let id = original.id.parse::<u64>()?;
    let operation = p::message(&[p::uint(1, id), p::uint(2, 1)])?;
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::bytes(3, &operation),
    ])
}

/// Build unlike (None) or delete-own-comment (Some signed ID), never a truncated u64.
pub fn operation_request(state: &AccountState, id: u64, comment: Option<i32>) -> Result<Vec<u8>> {
    ensure!(
        id != 0 && comment != Some(0),
        "Missing Moments operation identity"
    );
    let mut op = vec![
        p::uint(1, id),
        p::uint(2, if comment.is_some() { 4 } else { 5 }),
    ];
    if let Some(comment) = comment {
        op.push(p::bytes(3, &p::buffer(&p::int32(1, comment))));
    }
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::bytes(3, &p::message(&op)?),
    ])
}
/// Verify a one-operation response, including valid explicit zero-result acknowledgements.
pub fn decode_operation(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_BODY, "Moments operation reply too large");
    let fields = p::decode(raw)?;
    ret(&fields)?;
    let declared =
        scalar32(&fields, 2)?.ok_or_else(|| anyhow::anyhow!("Missing Moments result count"))?;
    let mut values = Vec::new();
    for f in fields.iter().filter(|f| f.number == 3) {
        match &f.value {
            p::Value::Varint(v) => values.push(i32::try_from(*v as i64)?),
            p::Value::Bytes(bytes) => {
                let mut at = 0;
                while at < bytes.len() {
                    ensure!(values.len() < 64, "Too many Moments results");
                    values.push(i32::try_from(p::read_varint(bytes, &mut at)? as i64)?);
                }
            }
            _ => anyhow::bail!("Invalid Moments result"),
        }
    }
    ensure!(
        declared as usize == values.len() && values.len() <= 1 && values.iter().all(|v| *v == 0),
        "Moments operation rejected"
    );
    Ok(())
}
