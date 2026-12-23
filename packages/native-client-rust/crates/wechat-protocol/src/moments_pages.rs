//! Feed, album and single-post requests and their replies.
//!
//! The fields each request sets, and their values, follow the official Linux
//! 4.1.13.26 client. Values that client takes from its own state (cursors,
//! page hashes, session buffers) are inputs here; the caller keeps them.
use super::object::{Message, SnsObject};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};

/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// A post in a page reply that could not be decoded. The rest of the page
/// is still read.
#[derive(Clone, Debug)]
pub struct SkippedObject {
    /// Its position among the reply's posts.
    pub index: usize,
    /// Its ID (field 1), when that much could be read: from its fields when
    /// they parse, otherwise from a leading field 1, which the official
    /// serializer writes first.
    pub id: Option<u64>,
    /// Why, as the decoder's messages: field numbers and limits, never post
    /// content.
    pub error: String,
}

/// CGI number of the feed request (`mmsnstimeline`).
pub const TIMELINE_CGI: u16 = 211;
/// Path of the feed request.
pub const TIMELINE_PATH: &str = "/cgi-bin/micromsg-bin/mmsnstimeline";
/// CGI number of the album request (`mmsnsuserpage`).
pub const USER_PAGE_CGI: u16 = 212;
/// Path of the album request.
pub const USER_PAGE_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsuserpage";
/// CGI number of the single-post request (`mmsnsobjectdetail`).
pub const OBJECT_DETAIL_CGI: u16 = 210;
/// Path of the single-post request.
pub const OBJECT_DETAIL_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsobjectdetail";

/// Most posts accepted in one page reply.
pub const MAX_PAGE_OBJECTS: usize = 512;
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const MAX_HASH_BYTES: usize = 4096;
const MAX_SESSION_BYTES: usize = 64 * 1024;

/// One feed request (`SnsTimeLineRequest`, CGI 211).
#[derive(Clone, Default)]
pub struct TimelineRequest {
    /// Field 3: zero for the first page, otherwise the ID of the oldest post
    /// already read; the reply holds older posts.
    pub max_id: u64,
    /// Field 4.
    pub min_filter_id: u64,
    /// Field 2, sent only with the first page: the first-page hash the
    /// previous first-page reply returned, or empty. The official client keeps
    /// it in memory only.
    pub first_page_md5: String,
    /// Field 5.
    pub last_request_time: u32,
    /// Field 7: the session buffer the previous reply returned, or empty.
    pub session: Vec<u8>,
    /// Field 8: the network type.
    pub network_type: u32,
    /// Field 14: 1 when the user pulls the feed down to refresh, otherwise 0.
    pub pull_type: u32,
    /// Field 15.
    pub min_id_for_get_pre_page: u64,
    /// Field 29: the business-account session buffer, or empty.
    pub weishang_session: Vec<u8>,
}

/// One feed reply (`SnsTimeLineResponse`).
#[derive(Clone, Default)]
pub struct TimelinePage {
    /// Field 2: the first-page hash to send with the next first-page request.
    pub first_page_md5: String,
    /// Field 4: posts, newest first as the server orders them.
    pub objects: Vec<SnsObject>,
    /// Field 6: the server's count of posts unchanged since the hash it was sent.
    pub object_count_for_same_md5: u32,
    /// Field 11: the session buffer to send with the next request, when returned.
    pub session: Option<Vec<u8>>,
    /// Posts in field 4 that could not be decoded and are left out of `objects`.
    pub skipped: Vec<SkippedObject>,
}

/// One album request (`SnsUserPageRequest`, CGI 212).
#[derive(Clone, Default)]
pub struct UserPageRequest {
    /// Field 3: whose album.
    pub username: String,
    /// Field 4: zero for the first page, otherwise the ID of the oldest post
    /// already read.
    pub max_id: u64,
    /// Field 2: the album's first-page hash from the previous first-page reply,
    /// or empty. Sent as given: the official client leaves it empty when it
    /// asks for a later page, and resends it in a `ContinueId` continuation,
    /// which reuses the first request with only `MaxId` changed.
    pub first_page_md5: String,
    /// Field 6.
    pub min_filter_id: u64,
    /// Field 9.
    pub filter_type: u32,
}

/// One album reply (`SnsUserPageResponse`).
#[derive(Clone, Default)]
pub struct UserPage {
    /// Field 2: the album's first-page hash.
    pub first_page_md5: String,
    /// Field 4: posts, newest first as the server orders them.
    pub objects: Vec<SnsObject>,
    /// Field 5: the album's total post count, when returned.
    pub object_total_count: Option<u32>,
    /// Field 10.
    pub limited_id: u64,
    /// Field 11: when nonzero, request the album again with this as `MaxId`
    /// to read on; the official client does so before it shows the page.
    pub continue_id: u64,
    /// Field 12: the server's footer text for the album, such as a
    /// visibility limit. See [`UserPage::notice`].
    pub ret_tips: String,
    /// The reply's `BaseResponse` code: 0, or one the official client
    /// accepts for albums (202, 203, 207, 2001 to 2005).
    pub code: i32,
    /// How the official client classifies this reply.
    pub status: UserPageStatus,
    /// Posts in field 4 that could not be decoded and are left out of `objects`.
    pub skipped: Vec<SkippedObject>,
    /// Field 19: the posts the person pinned, newest first. The official
    /// client reads them only from a first page.
    pub pinned: Vec<SnsObject>,
    /// Field 20: 0 when `pinned` holds every pinned post, otherwise more of
    /// them are read with [`pinned_request`](super::pinned_request).
    pub pinned_next: u64,
    /// Posts in field 19 that could not be decoded and are left out of
    /// `pinned`.
    pub pinned_skipped: Vec<SkippedObject>,
}

/// How the official Linux client classifies an album reply, from its code and
/// whether it holds posts. Every status but [`UserPageStatus::More`] ends the
/// album; the client tells them apart only by the server's footer text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UserPageStatus {
    /// More posts may follow: code 0 with posts, or 2002.
    #[default]
    More,
    /// The album ends: code 0 without posts, 202 or 207.
    End,
    /// The album ends: code 203.
    EndAfter203,
    /// The album ends: codes 2001, 2003, 2004 and 2005, which the server sends
    /// for an album the author limits (inferred from its footer text).
    Limited,
}

impl UserPageStatus {
    /// The status of a reply with this code and post count, or `None` for a
    /// code the official client does not accept for albums.
    pub fn from_code(code: i32, objects: usize) -> Option<Self> {
        Some(match code {
            0 if objects > 0 => Self::More,
            0 | 202 | 207 => Self::End,
            203 => Self::EndAfter203,
            2001 | 2003 | 2004 | 2005 => Self::Limited,
            2002 => Self::More,
            _ => return None,
        })
    }
    /// Whether no more album pages follow.
    pub fn ends(self) -> bool {
        self != Self::More
    }
}

impl UserPage {
    /// The footer text to show at the end of the album: [`Self::ret_tips`]
    /// when the reply ends the album and the server sent one.
    pub fn notice(&self) -> Option<&str> {
        (self.status.ends() && !self.ret_tips.is_empty()).then_some(self.ret_tips.as_str())
    }
    /// Whether stored album posts older than this reply's oldest post (all of
    /// them, for a reply without posts) are dropped: codes 202 and 207.
    pub fn prunes_older(&self) -> bool {
        matches!(self.code, 202 | 207)
    }
}

/// A reply's `BaseResponse` code (field 1, then its field 1).
pub(super) fn base_code(m: &Message) -> Result<i32> {
    let Some(base) = m.child(1, "BaseResponse")? else {
        anyhow::bail!("{} field 1: missing BaseResponse", m.path());
    };
    Ok(base.i32(1))
}

fn check_ret(m: &Message) -> Result<()> {
    crate::ServiceRejected::check(crate::Service::Moments, base_code(m)?)
}

/// Decode the posts of field `number` one by one: a post that cannot be
/// decoded is skipped, with why, and the rest are kept.
pub(super) fn objects(
    m: &Message,
    number: u32,
    name: &str,
) -> Result<(Vec<SnsObject>, Vec<SkippedObject>)> {
    let mut objects = Vec::new();
    let mut skipped = Vec::new();
    let entries = m.entries(number, name, MAX_PAGE_OBJECTS)?;
    for (index, (path, raw)) in entries.into_iter().enumerate() {
        match SnsObject::decode_at(raw, path) {
            Ok(object) => objects.push(object),
            Err(error) => skipped.push(SkippedObject {
                index,
                id: super::object::object_id(raw),
                error: format!("{error:#}"),
            }),
        }
    }
    Ok((objects, skipped))
}

fn hash(m: &Message, number: u32) -> Result<String> {
    let value = m.text(number)?;
    ensure!(value.len() <= MAX_HASH_BYTES, "Moments page hash too large");
    Ok(value)
}

/// Build a feed request. Field 20 (advertising data) is never sent.
pub fn timeline_request(state: &AccountState, request: &TimelineRequest) -> Result<Vec<u8>> {
    ensure!(
        request.first_page_md5.len() <= MAX_HASH_BYTES
            && request.session.len() <= MAX_SESSION_BYTES
            && request.weishang_session.len() <= MAX_SESSION_BYTES,
        "Moments request input too large"
    );
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base)];
    if request.max_id == 0 {
        parts.push(p::bytes(2, request.first_page_md5.as_bytes()));
    }
    parts.extend([
        p::uint(3, request.max_id),
        p::uint(4, request.min_filter_id),
        p::uint(5, u64::from(request.last_request_time)),
        p::uint(6, 0),
        p::bytes(7, &p::buffer(&request.session)),
        p::uint(8, u64::from(request.network_type)),
        p::uint(11, 0),
        p::uint(13, 0),
        p::uint(14, u64::from(request.pull_type)),
        p::uint(15, request.min_id_for_get_pre_page),
        p::uint(16, 0),
        // The official client also sends field 20, advertising request data;
        // ads are out of scope, and whether the server accepts a request
        // without it is still to be confirmed against the live service.
        p::bytes(29, &p::buffer(&request.weishang_session)),
    ]);
    p::message(&parts)
}

/// Decode a feed reply. A nonzero `BaseResponse` code is a
/// [`ServiceRejected`](crate::ServiceRejected) error; a reply that cannot be
/// decoded is raised with the code `moments_reply_invalid`. A post that cannot
/// be decoded is skipped (see [`TimelinePage::skipped`]).
pub fn decode_timeline(raw: &[u8]) -> Result<TimelinePage> {
    let m = reply(raw, "SnsTimeLineResponse")?;
    check_ret(&m)?;
    let page = || -> Result<TimelinePage> {
        let (objects, skipped) = objects(&m, 4, "ObjectList")?;
        Ok(TimelinePage {
            first_page_md5: hash(&m, 2)?,
            objects,
            object_count_for_same_md5: m.u32(6),
            session: m.buffer(11, "Session", MAX_SESSION_BYTES)?,
            skipped,
        })
    };
    page().context(REPLY_INVALID)
}

pub(super) fn reply<'a>(raw: &'a [u8], name: &str) -> Result<Message<'a>> {
    let decode = || -> Result<Message<'a>> {
        ensure!(
            raw.len() <= MAX_REPLY_BYTES,
            "{name}: {} bytes over the {MAX_REPLY_BYTES}-byte limit",
            raw.len()
        );
        let m = Message::decode(raw, name)?;
        base_code(&m)?;
        Ok(m)
    };
    decode().context(REPLY_INVALID)
}

/// Build an album request.
pub fn user_page_request(state: &AccountState, request: &UserPageRequest) -> Result<Vec<u8>> {
    crate::ordinary_identity(&request.username)?;
    ensure!(
        request.first_page_md5.len() <= MAX_HASH_BYTES,
        "Moments request input too large"
    );
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, request.first_page_md5.as_bytes()),
        p::bytes(3, request.username.as_bytes()),
        p::uint(4, request.max_id),
        p::uint(5, 0),
        p::uint(6, request.min_filter_id),
        p::uint(7, 0),
        p::uint(9, u64::from(request.filter_type)),
    ])
}

/// Decode an album reply. The codes the official client accepts for albums
/// give a page with a [`UserPageStatus`]; their posts are read as for code 0.
/// Any other nonzero code is a [`ServiceRejected`](crate::ServiceRejected)
/// error; a reply that cannot be decoded is raised with the code
/// `moments_reply_invalid`. A post that cannot be decoded is skipped (see
/// [`UserPage::skipped`]).
pub fn decode_user_page(raw: &[u8]) -> Result<UserPage> {
    let m = reply(raw, "SnsUserPageResponse")?;
    let code = base_code(&m)?;
    if UserPageStatus::from_code(code, 0).is_none() {
        return Err(crate::ServiceRejected::new(crate::Service::Moments, code).into());
    }
    let page = || -> Result<UserPage> {
        let (pinned, pinned_skipped) = objects(&m, 19, "TopList")?;
        let (objects, skipped) = objects(&m, 4, "ObjectList")?;
        let status = UserPageStatus::from_code(code, objects.len()).unwrap_or_default();
        Ok(UserPage {
            first_page_md5: hash(&m, 2)?,
            objects,
            object_total_count: m.has(5).then(|| m.u32(5)),
            limited_id: m.u64(10),
            continue_id: m.u64(11),
            ret_tips: m.text(12)?,
            code,
            status,
            skipped,
            pinned,
            pinned_next: m.u64(20),
            pinned_skipped,
        })
    };
    page().context(REPLY_INVALID)
}

/// Build a single-post request (`SnsObjectDetailRequest`, CGI 210): field 2
/// the post ID and field 3 (`GroupDetail`) zero.
pub fn object_detail_request(state: &AccountState, id: u64) -> Result<Vec<u8>> {
    ensure!(id != 0, "Missing Moments object ID");
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, id),
        p::uint(3, 0),
    ])
}

/// Decode a single-post reply. `None` when the reply carries no post, or a
/// post without an ID. A reply that cannot be decoded, or whose post cannot
/// be or has another ID, is raised with the code `moments_reply_invalid`.
pub fn decode_object_detail(raw: &[u8], id: u64) -> Result<Option<SnsObject>> {
    let m = reply(raw, "SnsObjectDetailResponse")?;
    check_ret(&m)?;
    let post = || -> Result<Option<SnsObject>> {
        let Some(object) = m.bytes(2).filter(|raw| !raw.is_empty()) else {
            return Ok(None);
        };
        let path = format!("{}.Object", m.path());
        if Message::decode(object, path.as_str())?.u64(1) == 0 {
            return Ok(None);
        }
        let object = SnsObject::decode_at(object, path)?;
        ensure!(object.id == id, "Moments reply target mismatch");
        Ok(Some(object))
    };
    post().context(REPLY_INVALID)
}
