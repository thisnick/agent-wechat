//! Post operations sent with CGI 218 (`mmsnsobjectop`): deleting this
//! account's own post, as the official Linux 4.1.13.26 client sends it.
use super::object::Message;
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};

/// CGI number of the post operation request (`mmsnsobjectop`).
pub const OBJECT_OP_CGI: u16 = 218;
/// Path of the post operation request.
pub const OBJECT_OP_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsobjectop";

/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// One post operation the official client sends with CGI 218.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectOp {
    /// Delete this account's own post (`OpType` 1, no `Ext`). The official
    /// client sends it once, with no automatic retry; deleting a post that is
    /// already gone is harmless.
    Delete,
}

impl ObjectOp {
    fn op_type(self) -> u64 {
        match self {
            Self::Delete => 1,
        }
    }
}

/// Build a post operation request (`SnsObjectOpRequest`): `OpCount` 1 and one
/// `SnsObjectOp` with the post's ID and the operation type. `ExtSpamInfo` is
/// not set.
pub fn object_op_request(state: &AccountState, id: u64, op: ObjectOp) -> Result<Vec<u8>> {
    ensure!(id != 0, "Missing Moments object ID");
    let fields = vec![p::uint(1, id), p::uint(2, op.op_type())];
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
