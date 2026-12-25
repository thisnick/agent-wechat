//! Pinning this account's own post to the top of its album (CGI 11969
//! `mmsnsstickyontop`) and reading the posts a person pinned (CGI 7678
//! `mmsnstoplist`). An album's first page also carries them, see
//! [`decode_user_page_pinned`].
//!
//! The fields each request sets follow the official Linux 4.1.13.26 client.
use super::object::{Message, SnsObject};
use super::pages::{base_code, objects, reply, SkippedObject};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};

/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// CGI number of the pin request (`mmsnsstickyontop`).
pub const PIN_CGI: u16 = 11969;
/// Path of the pin request.
pub const PIN_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsstickyontop";

/// Build a request that pins this account's own post to the top of its
/// album, or takes the pin away: field 2 the post's ID and field 3 the
/// operation, 1 to pin and 2 to unpin. Its reply is read with
/// [`decode_pin`].
pub fn pin_request(state: &AccountState, id: u64, pinned: bool) -> Result<Vec<u8>> {
    ensure!(id != 0, "Missing Moments object ID");
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, id),
        p::uint(3, if pinned { 1 } else { 2 }),
    ])
}

/// Check a pin reply (`SnsStickyOnTopResponse`): only its `BaseResponse` code
/// is read, and nonzero is a [`ServiceRejected`](crate::ServiceRejected)
/// error. The reply carries no post. A reply without a readable
/// `BaseResponse` is raised with the code `moments_reply_invalid`.
pub fn decode_pin(raw: &[u8]) -> Result<()> {
    let m = Message::decode(raw, "SnsStickyOnTopResponse").context(REPLY_INVALID)?;
    let code = base_code(&m).context(REPLY_INVALID)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)
}

/// CGI number of the pinned-posts request (`mmsnstoplist`).
pub const PINNED_CGI: u16 = 7678;
/// Path of the pinned-posts request.
pub const PINNED_PATH: &str = "/cgi-bin/micromsg-bin/mmsnstoplist";

/// A person's pinned posts, from one pinned-posts reply (`SnsTopListResponse`)
/// or from an album reply ([`decode_user_page_pinned`]).
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct PinnedPage {
    /// Field 2: the person's pinned posts, newest first as the server orders
    /// them.
    pub objects: Vec<SnsObject>,
    /// Field 3: when nonzero, this page goes on: request again with this as
    /// the cursor.
    pub continue_id: u64,
    /// Field 4: the cursor of the next page, or 0 after the last one.
    pub next: u64,
    /// Posts in field 2 that could not be decoded and are left out of
    /// `objects`.
    pub skipped: Vec<SkippedObject>,
}

/// Build a request for the posts `username` pinned: field 2 whose, and
/// field 3 the cursor, 0 for the first page.
pub fn pinned_request(state: &AccountState, username: &str, cursor: u64) -> Result<Vec<u8>> {
    crate::ordinary_identity(username)?;
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, username.as_bytes()),
        p::uint(3, cursor),
    ])
}

/// Decode a pinned-posts reply. A nonzero `BaseResponse` code is a
/// [`ServiceRejected`](crate::ServiceRejected) error; a reply that cannot be
/// decoded is raised with the code `moments_reply_invalid`. A post that
/// cannot be decoded is skipped (see [`PinnedPage::skipped`]).
pub fn decode_pinned(raw: &[u8]) -> Result<PinnedPage> {
    let m = reply(raw, "SnsTopListResponse")?;
    crate::ServiceRejected::check(crate::Service::Moments, base_code(&m)?)?;
    let (objects, skipped) = objects(&m, 2, "TopList").context(REPLY_INVALID)?;
    Ok(PinnedPage {
        objects,
        continue_id: m.u64(3),
        next: m.u64(4),
        skipped,
    })
}

/// Decode the pinned posts of an album reply, which
/// [`decode_user_page`](super::decode_user_page) leaves out: the posts of field
/// 19, and in field 20 the cursor to read more of them with
/// [`pinned_request`], 0 when these are all. The official client reads them
/// only from an album's first page. Codes are refused as
/// [`decode_user_page`](super::decode_user_page) refuses them.
pub fn decode_user_page_pinned(raw: &[u8]) -> Result<PinnedPage> {
    let m = super::pages::reply(raw, "SnsUserPageResponse")?;
    let code = base_code(&m)?;
    if super::UserPageStatus::from_code(code, 0).is_none() {
        return Err(crate::ServiceRejected::new(crate::Service::Moments, code).into());
    }
    let (objects, skipped) = super::pages::objects(&m, 19, "TopList").context(REPLY_INVALID)?;
    Ok(PinnedPage {
        objects,
        continue_id: 0,
        next: m.u64(20),
        skipped,
    })
}
