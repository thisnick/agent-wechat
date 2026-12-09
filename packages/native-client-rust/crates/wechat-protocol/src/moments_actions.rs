//! Liking and commenting on a Moments post (CGI 213 `mmsnscomment`), and
//! unliking, deleting a comment or deleting this account's own post (CGI 218
//! `mmsnsobjectop`).
//!
//! The fields each request sets, and their values, follow the official Linux
//! 4.1.13.26 client. Each request is sent once: the official client resends a
//! failed like or comment up to three times, which a caller of this crate
//! should not do with a request the server may have accepted.
use super::object::{Message, SnsObject};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};

/// CGI number of the like and comment request (`mmsnscomment`).
pub const COMMENT_CGI: u16 = 213;
/// Path of the like and comment request.
pub const COMMENT_PATH: &str = "/cgi-bin/micromsg-bin/mmsnscomment";
/// CGI number of the post operation request (`mmsnsobjectop`).
pub const OBJECT_OP_CGI: u16 = 218;
/// Path of the post operation request.
pub const OBJECT_OP_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsobjectop";
/// Longest comment text sent, in bytes.
pub const MAX_COMMENT_BYTES: usize = 64 * 1024;
const MAX_NAME_BYTES: usize = 1024;
/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// What a [`CommentRequest`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    /// Like the post (`SnsAction.Type` 1).
    Like,
    /// Comment on the post or reply to a comment (`SnsAction.Type` 2).
    Comment,
}

/// The comment a reply answers, as the post stores it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ReplyTarget {
    /// Its 32-bit comment ID.
    pub comment_id: i32,
    /// Its 64-bit comment ID.
    pub comment_id2: u64,
    /// Its author.
    pub username: String,
    /// Its author's display name.
    pub nickname: String,
    /// Its entry type.
    pub kind: u32,
    /// Its source.
    pub source: u32,
    /// Its creation time in Unix seconds.
    pub create_time: u32,
}

/// One like or comment (`SnsCommentRequest`, CGI 213).
#[derive(Clone, PartialEq, Eq)]
pub struct CommentRequest {
    /// The post's ID.
    pub id: u64,
    /// The post's author (`SnsDataItem.username`), sent as the action's
    /// `ToUsername` and `ToNickname`, also for a reply.
    pub author: String,
    /// This account's display name, sent as `FromNickname`.
    pub own_nickname: String,
    /// Like or comment.
    pub kind: CommentKind,
    /// The action's creation time in Unix seconds; it is also part of
    /// [`Self::client_id`].
    pub create_time: u32,
    /// Comment text; empty for a like.
    pub content: String,
    /// The comment this one replies to.
    pub reply: Option<ReplyTarget>,
    /// The request's client ID (field 3); see [`comment_client_id`].
    pub client_id: String,
}

/// The client ID the official client gives a like or comment:
/// `sns_comment:<post ID>_<create time>_<sequence>`, with a reply's 32-bit
/// target comment ID appended without a separator. The official client takes
/// the sequence from a counter that starts at zero in each process.
pub fn comment_client_id(id: u64, create_time: u32, sequence: u64, reply: Option<i32>) -> String {
    let mut out = format!("sns_comment:{id}_{create_time}_{sequence}");
    if let Some(comment) = reply {
        out.push_str(&comment.to_string());
    }
    out
}

/// Check a like or comment request as [`comment_request`] does, without
/// building it: a nonzero post ID, ordinary WeChat IDs for `own` (this
/// account) and the author, names, text and client ID within their limits, a
/// like without text or reply target, and a comment with text. A caller that
/// must not start a request it cannot send checks it first.
pub fn check_comment_request(own: &str, request: &CommentRequest) -> Result<()> {
    ensure!(request.id != 0, "Missing Moments object ID");
    crate::ordinary_identity(&request.author)?;
    crate::ordinary_identity(own)?;
    ensure!(
        request.own_nickname.len() <= MAX_NAME_BYTES
            && request.content.len() <= MAX_COMMENT_BYTES
            && request.client_id.starts_with("sns_comment:")
            && request.client_id.len() <= MAX_NAME_BYTES,
        "Invalid Moments comment request"
    );
    match (request.kind, &request.reply) {
        (CommentKind::Like, None) => {
            ensure!(request.content.is_empty(), "A Moments like has no text")
        }
        (CommentKind::Like, Some(_)) => anyhow::bail!("A Moments like cannot reply"),
        (CommentKind::Comment, reply) => {
            ensure!(!request.content.is_empty(), "Missing Moments comment text");
            if let Some(reply) = reply {
                ensure!(
                    reply.username.len() <= MAX_NAME_BYTES
                        && reply.nickname.len() <= MAX_NAME_BYTES,
                    "Invalid Moments reply target"
                );
            }
        }
    }
    Ok(())
}

/// Build a like or comment request. The action sets fields 1 to 8 and 23
/// (`FromUsername` this account, `ToUsername` and `ToNickname` the post's
/// author, `FromNickname`, `Type`, `Source` 0, `CreateTime`, `Content` (sent
/// empty for a like) and content type 0); a reply also sets 9 and 12 (the
/// target's comment IDs) and the group's field 4 (`ReferAction`: the
/// target's author, display name, type and source). `ParentId`, the group's
/// client ID and `ObjectCreateTime` are not set; the client ID goes in the
/// request's field 3.
pub fn comment_request(state: &AccountState, request: &CommentRequest) -> Result<Vec<u8>> {
    check_comment_request(&state.own_username, request)?;
    let reply = match request.kind {
        CommentKind::Like => None,
        CommentKind::Comment => request.reply.as_ref(),
    };
    let kind = match request.kind {
        CommentKind::Like => 1,
        CommentKind::Comment => 2,
    };
    // Quirk of the official request builder: for a reply it writes the target
    // comment's creation time into this action's CreateTime, not into
    // ReferAction's, after setting it to the current time. The client ID keeps
    // the current time.
    let create_time = reply.map_or(request.create_time, |r| r.create_time);
    let mut action = vec![
        p::bytes(1, state.own_username.as_bytes()),
        p::bytes(2, request.author.as_bytes()),
        p::bytes(3, request.own_nickname.as_bytes()),
        // The official client sends the author's WeChat ID as ToNickname too.
        p::bytes(4, request.author.as_bytes()),
        p::uint(5, kind),
        p::uint(6, 0),
        p::uint(7, u64::from(create_time)),
        p::bytes(8, request.content.as_bytes()),
    ];
    if let Some(reply) = reply {
        action.push(p::int32(9, reply.comment_id));
        action.push(p::uint(12, reply.comment_id2));
    }
    action.push(p::uint(23, 0));
    let mut group = vec![p::uint(1, request.id), p::bytes(3, &p::message(&action)?)];
    if let Some(reply) = reply {
        group.push(p::bytes(
            4,
            &p::message(&[
                p::bytes(1, reply.username.as_bytes()),
                p::bytes(3, reply.nickname.as_bytes()),
                p::uint(5, u64::from(reply.kind)),
                p::uint(6, u64::from(reply.source)),
            ])?,
        ));
    }
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &p::message(&group)?),
        p::bytes(3, request.client_id.as_bytes()),
    ])
}

/// Decode a like or comment reply (`SnsCommentResponse`): the post as the
/// server now has it (field 2), or `None` when the reply carries none. A
/// nonzero `BaseResponse` code is a [`ServiceRejected`](crate::ServiceRejected)
/// error, and a reply without a readable `BaseResponse` is raised with the
/// code `moments_reply_invalid`. Once the code is 0 WeChat has accepted the
/// request, so a post that cannot be decoded, or has another ID, gives `None`
/// as well: the caller reads the post again.
pub fn decode_comment(raw: &[u8], id: u64) -> Result<Option<SnsObject>> {
    let m = Message::decode(raw, "SnsCommentResponse").context(REPLY_INVALID)?;
    let code = super::pages::base_code(&m).context(REPLY_INVALID)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)?;
    let Some(object) = m.bytes(2).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    Ok(
        SnsObject::decode_at(object, format!("{}.SnsObject", m.path()))
            .ok()
            .filter(|object| object.id == id),
    )
}

/// One post operation the official client sends with CGI 218.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectOp {
    /// Take this account's like back (`OpType` 5, no `Ext`).
    Unlike,
    /// Delete a comment (`OpType` 4); `Ext` holds a serialized
    /// `SnsObjectOpDeleteComment` with only its 32-bit comment ID.
    DeleteComment {
        /// The comment's 32-bit ID.
        comment_id: i32,
    },
}

/// Build a post operation request (`SnsObjectOpRequest`): `OpCount` 1 and one
/// `SnsObjectOp` with the post's ID, the operation type and, to delete a
/// comment, its `Ext`. `ExtSpamInfo` is not set.
pub fn object_op_request(state: &AccountState, id: u64, op: ObjectOp) -> Result<Vec<u8>> {
    match op {
        ObjectOp::Unlike => op_request(state, id, 5, None),
        ObjectOp::DeleteComment { comment_id } => {
            op_request(state, id, 4, Some(&p::buffer(&p::int32(1, comment_id))))
        }
    }
}

/// Build the request deleting this account's own post: CGI 218
/// (`mmsnsobjectop`) with `OpType` 1 and no `Ext`, encoded as
/// [`object_op_request`] encodes the other operations. The official client
/// sends it once, with no automatic retry; deleting a post that is already
/// gone is harmless. Its reply is read with [`decode_object_op`].
pub fn delete_post_request(state: &AccountState, id: u64) -> Result<Vec<u8>> {
    op_request(state, id, 1, None)
}

/// One `SnsObjectOp` with the post's ID, `OpType` and optional `Ext`, in a
/// request with `OpCount` 1.
fn op_request(state: &AccountState, id: u64, op_type: u64, ext: Option<&[u8]>) -> Result<Vec<u8>> {
    ensure!(id != 0, "Missing Moments object ID");
    let mut fields = vec![p::uint(1, id), p::uint(2, op_type)];
    if let Some(ext) = ext {
        fields.push(p::bytes(3, ext));
    }
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::bytes(3, &p::message(&fields)?),
    ])
}

/// Check a post operation reply (`SnsObjectOpResponse`). As the official
/// client, only its `BaseResponse` code is read: nonzero is a
/// [`ServiceRejected`](crate::ServiceRejected) error. A reply without a
/// readable `BaseResponse` is raised with the code `moments_reply_invalid`.
pub fn decode_object_op(raw: &[u8]) -> Result<()> {
    let m = Message::decode(raw, "SnsObjectOpResponse").context(REPLY_INVALID)?;
    let code = super::pages::base_code(&m).context(REPLY_INVALID)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)
}
