//! Moments interactions: likes, comments, comment deletion, unlike (CGI 213
//! `mmsnscomment`), and post/comment/like operations (CGI 218 `mmsnsobjectop`).
use super::{decode_object_detail, SnsObject};
use crate::{protobuf as p, AccountState, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};

/// CGI number of the comment/like action request (`mmsnscomment`).
pub const COMMENT_CGI: u16 = 213;
/// Path of the comment/like action request.
pub const COMMENT_PATH: &str = "/cgi-bin/micromsg-bin/mmsnscomment";
/// CGI number of the object operation request (`mmsnsobjectop`).
pub const OBJECT_OP_CGI: u16 = 218;
/// Path of the object operation request.
pub const OBJECT_OP_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsobjectop";

const MAX_BODY: usize = 1024 * 1024;
const MAX_DISPLAY_NAME_BYTES: usize = 1024;
const MAX_COMMENT_BYTES: usize = 2000;

/// Reply target when commenting in reply to an existing Moments comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentReplyTarget<'a> {
    /// Account identifier of the comment author being replied to.
    pub username: &'a str,
    /// Display name of the comment author being replied to.
    pub display_name: &'a str,
    /// Signed 32-bit comment identifier from the post's comment list.
    pub comment_id: i32,
}

/// Borrowed input for building one like, comment, or reply action (`mmsnscomment`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentAction<'a> {
    /// Post identifier (`SnsObject.id`).
    pub object_id: u64,
    /// Post author identifier.
    pub publisher: &'a str,
    /// Current account display name shown on the like or comment.
    pub own_display_name: &'a str,
    /// Action kind: `1` for like, `2` for comment or reply.
    pub action_type: u32,
    /// Comment text; must be empty for likes and non-empty for comments.
    pub content: &'a str,
    /// Unix timestamp in seconds for the action.
    pub created_at: u32,
    /// Caller-supplied sequence number to disambiguate client IDs.
    pub sequence: u64,
    /// Optional reply target (valid only when `action_type == 2`).
    pub reply_to: Option<MomentReplyTarget<'a>>,
}

/// Owned reply target for [`MomentActionRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentReplyTargetOwned {
    /// Account identifier of the comment author being replied to.
    pub username: String,
    /// Display name of the comment author being replied to.
    pub display_name: String,
    /// Signed 32-bit comment identifier from the post's comment list.
    pub comment_id: i32,
}

/// Owned input for [`NativeClient::moments_action`](crate::NativeClient::moments_action).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentActionRequest {
    /// Post identifier (`SnsObject.id`).
    pub object_id: u64,
    /// Post author identifier.
    pub publisher: String,
    /// Current account display name shown on the like or comment.
    pub own_display_name: String,
    /// Action kind: `1` for like, `2` for comment or reply.
    pub action_type: u32,
    /// Comment text; must be empty for likes and non-empty for comments.
    pub content: String,
    /// Unix timestamp in seconds for the action.
    pub created_at: u32,
    /// Caller-supplied sequence number to disambiguate client IDs.
    pub sequence: u64,
    /// Optional reply target (valid only when `action_type == 2`).
    pub reply_to: Option<MomentReplyTargetOwned>,
}

impl MomentActionRequest {
    /// Borrow this owned request as a [`MomentAction`].
    pub fn as_action(&self) -> MomentAction<'_> {
        MomentAction {
            object_id: self.object_id,
            publisher: &self.publisher,
            own_display_name: &self.own_display_name,
            action_type: self.action_type,
            content: &self.content,
            created_at: self.created_at,
            sequence: self.sequence,
            reply_to: self.reply_to.as_ref().map(|r| MomentReplyTarget {
                username: &r.username,
                display_name: &r.display_name,
                comment_id: r.comment_id,
            }),
        }
    }
}

/// Build a single like, plain comment, or reply to an existing comment (`mmsnscomment`).
pub fn action_request(state: &AccountState, action: &MomentAction<'_>) -> Result<Vec<u8>> {
    ensure!(
        action.object_id != 0 && action.created_at != 0,
        "Missing Moments action identity"
    );
    crate::ordinary_identity(action.publisher)?;
    crate::ordinary_identity(&state.own_username)?;
    ensure!(
        !action.own_display_name.is_empty()
            && action.own_display_name.len() <= MAX_DISPLAY_NAME_BYTES,
        "Missing Moments sender display name"
    );
    ensure!(
        (action.action_type == 1 && action.content.is_empty() && action.reply_to.is_none())
            || (action.action_type == 2
                && !action.content.trim().is_empty()
                && action.content.len() <= MAX_COMMENT_BYTES),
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
            !reply.display_name.is_empty() && reply.display_name.len() <= MAX_DISPLAY_NAME_BYTES,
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

/// Decode a `mmsnscomment` response (`SnsCommentResponse`), which carries
/// `BaseResponse` (field 1) and the updated `SnsObject` (field 2).
pub fn decode_comment_response(raw: &[u8], id: u64) -> Result<Option<SnsObject>> {
    decode_object_detail(raw, id)
}

/// Build deletion of one explicitly selected own post (`mmsnsobjectop` type 1).
///
/// The caller must supply the post obtained from an authenticated read so its
/// ownership matches `state.own_username`.
pub fn delete_own_post_request(state: &AccountState, selected: &SnsObject) -> Result<Vec<u8>> {
    crate::ordinary_identity(&state.own_username)?;
    ensure!(
        selected.id != 0 && selected.username == state.own_username,
        "Moments post is not owned by this account"
    );
    let operation = p::message(&[p::uint(1, selected.id), p::uint(2, 1)])?;
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::bytes(3, &operation),
    ])
}

/// Build an unlike (`comment: None`, type 5) or delete-own-comment (`comment: Some(id)`, type 4)
/// request (`mmsnsobjectop`).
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

/// Verify an `mmsnsobjectop` response, including valid zero-result acknowledgements.
pub fn decode_operation(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_BODY, "Moments operation reply too large");
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    ServiceRejected::check(Service::Moments, code)?;
    let declared = match p::optional(&fields, 2)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        Some(_) => bail!("Invalid Moments result count"),
        None => bail!("Missing Moments result count"),
    };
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
            _ => bail!("Invalid Moments result"),
        }
    }
    ensure!(
        declared as usize == values.len() && values.len() <= 1,
        "Moments operation rejected"
    );
    if let Some(&op_code) = values.iter().find(|&&v| v != 0) {
        return Err(ServiceRejected::new(Service::Moments, op_code).into());
    }
    Ok(())
}
