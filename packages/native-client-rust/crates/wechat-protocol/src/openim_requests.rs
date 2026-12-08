//! Adding and accepting WeCom contacts as Linux 4.1.13.26 does. WeCom requests
//! never use CGI 137 (`verifyuser`):
//!
//! 1. CGI 667 `addopenimcontact` with the person's anti-spam ticket adds them
//!    directly when WeChat allows it.
//! 2. Only when 667 returns [`VERIFICATION_REQUIRED`], CGI 243
//!    `sendopenimverifyrequest` sends the greeting.
//! 3. CGI 853 `verifyopenimcontact` accepts an incoming WeCom request.
//!
//! None of the three has a BaseRequest. Decode 243 and 853 replies with
//! [`crate::decode_contact_request`].
use super::MAX_TICKET_BYTES;
use crate::{protobuf as p, ContactRpc, Service, ServiceRejected};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path of the direct add.
pub const ADD_CGI: (u16, &str) = (667, "/cgi-bin/micromsg-bin/addopenimcontact");
/// CGI and path of the verification request with a greeting.
pub const VERIFY_CGI: (u16, &str) = (243, "/cgi-bin/micromsg-bin/sendopenimverifyrequest");
/// CGI and path of accepting an incoming WeCom request.
pub const ACCEPT_CGI: (u16, &str) = (853, "/cgi-bin/micromsg-bin/verifyopenimcontact");
/// The 667 code that asks for a verification request (CGI 243) instead.
pub const VERIFICATION_REQUIRED: i32 = -44;
/// The privacy flag for "Hide Their Moments", the only privacy option Linux
/// offers for WeCom contacts; 0 leaves it off.
pub const HIDE_THEIR_POSTS_FLAG: u64 = 2;

const MAX_GREETING_BYTES: usize = 4096;

fn target(username: &str, ticket: &str) -> Result<()> {
    ensure!(
        super::openim_username(username)
            && !ticket.is_empty()
            && ticket.len() <= MAX_TICKET_BYTES
            && !ticket.contains('\0'),
        "invalid_openim_contact_target"
    );
    Ok(())
}

fn privacy(hide_their_posts: bool) -> u64 {
    if hide_their_posts {
        HIDE_THEIR_POSTS_FLAG
    } else {
        0
    }
}

/// The CGI 667 request: the WeCom username and its anti-spam ticket.
pub fn add_request(username: &str, ticket: &str) -> Result<ContactRpc> {
    target(username, ticket)?;
    Ok(ContactRpc {
        cgi: ADD_CGI.0,
        path: ADD_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, username.as_bytes()),
            p::bytes(2, ticket.as_bytes()),
        ])?,
    })
}

/// The CGI 243 request: username, greeting, ticket and privacy flag.
pub fn verify_request(
    username: &str,
    greeting: &str,
    ticket: &str,
    hide_their_posts: bool,
) -> Result<ContactRpc> {
    target(username, ticket)?;
    ensure!(
        greeting.len() <= MAX_GREETING_BYTES && !greeting.chars().any(char::is_control),
        "invalid_contact_input"
    );
    Ok(ContactRpc {
        cgi: VERIFY_CGI.0,
        path: VERIFY_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, username.as_bytes()),
            p::bytes(2, greeting.as_bytes()),
            p::bytes(3, ticket.as_bytes()),
            p::uint(4, privacy(hide_their_posts)),
        ])?,
    })
}

/// The CGI 853 request: username, the incoming request's ticket and privacy flag.
pub fn accept_request(username: &str, ticket: &str, hide_their_posts: bool) -> Result<ContactRpc> {
    target(username, ticket)?;
    Ok(ContactRpc {
        cgi: ACCEPT_CGI.0,
        path: ACCEPT_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, username.as_bytes()),
            p::bytes(2, ticket.as_bytes()),
            p::uint(3, privacy(hide_their_posts)),
        ])?,
    })
}

/// What an accepted CGI 667 reply means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenImAddOutcome {
    /// Code 0: WeChat added the person; sync delivers the saved contact.
    Added,
    /// Code [`VERIFICATION_REQUIRED`]: send a verification request (CGI 243).
    VerificationRequired,
}

/// Decode a CGI 667 reply. Codes other than 0 and [`VERIFICATION_REQUIRED`]
/// are a [`ServiceRejected`].
pub fn decode_add(raw: &[u8]) -> Result<OpenImAddOutcome> {
    let code = p::base_code(&p::decode(raw)?)?;
    if code == VERIFICATION_REQUIRED {
        return Ok(OpenImAddOutcome::VerificationRequired);
    }
    ServiceRejected::check(Service::Contact, code)?;
    Ok(OpenImAddOutcome::Added)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written from the Linux 4.1.13.26 `AddOpenIMContactReq`,
    // `SendOpenIMVerifyRequestReq` and `VerifyOpenIMContactReq` schemas in the
    // static report; values are made up.
    const USER_HEX: &str = "0a0861406f70656e696d"; // 1: "a@openim"

    #[test]
    fn add_sends_the_username_and_ticket() {
        let rpc = add_request("a@openim", "t").unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (667, "/cgi-bin/micromsg-bin/addopenimcontact")
        );
        assert_eq!(rpc.body, hex::decode(format!("{USER_HEX}120174")).unwrap());
        assert!(add_request("a@openim", "").is_err());
        assert!(add_request("wxid_a", "t").is_err());
    }

    #[test]
    fn verify_and_accept_carry_greeting_ticket_and_privacy_flag() {
        let rpc = verify_request("a@openim", "hi", "t", true).unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (243, "/cgi-bin/micromsg-bin/sendopenimverifyrequest")
        );
        assert_eq!(
            rpc.body,
            hex::decode(
                format!("{USER_HEX}12026869" /* 2: "hi" */)
                + "1a0174" /* 3: "t" */
                + "2002" /* 4: 2 */
            )
            .unwrap()
        );
        let rpc = accept_request("a@openim", "t", false).unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (853, "/cgi-bin/micromsg-bin/verifyopenimcontact")
        );
        assert_eq!(
            rpc.body,
            hex::decode(format!("{USER_HEX}1201741800")).unwrap()
        );
        assert!(verify_request("a@openim", "bad\u{7}", "t", false).is_err());
    }

    #[test]
    fn add_replies_tell_added_from_verification_required() {
        let reply =
            |code: &str| hex::decode(format!("0a{:02x}08{code}", code.len() / 2 + 1)).unwrap();
        assert_eq!(decode_add(&reply("00")).unwrap(), OpenImAddOutcome::Added);
        assert_eq!(
            decode_add(&reply("d4ffffffffffffffff01")).unwrap(),
            OpenImAddOutcome::VerificationRequired
        );
        let rejected = decode_add(&reply("b4ffffffffffffffff01")).unwrap_err();
        assert_eq!(ServiceRejected::find(&rejected).unwrap().code, -76);
    }
}
