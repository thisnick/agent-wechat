//! Editing and removing WeCom (`@openim`) contacts: CGI 806 `openimoplog`, as
//! Linux 4.1.13.26 sends it. One request carries one change: `{1: type, 2:
//! buffer}`, with no BaseRequest. The reply holds only a BaseResponse, read
//! with [`crate::protobuf::base_code`]. Linux sends it once, writes nothing
//! locally and waits for sync: command 400 carries the new remark or flag
//! bits, command 402 the removal.
use super::{openim_username, MAX_LABEL_BYTES};
use crate::{protobuf as p, ContactRpc};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path of the WeCom contact edit request.
pub const OPLOG_CGI: (u16, &str) = (806, "/cgi-bin/micromsg-bin/openimoplog");
/// Longest WeCom remark accepted, in UTF-8 bytes (the ordinary remark limit).
pub const MAX_OPENIM_REMARK_BYTES: usize = 256;

/// One WeCom contact change. Settings are sent as 1 for on and 2 for off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpenImOplog {
    /// Type 1: pin or unpin the chat.
    SetTop {
        /// The `@openim` username.
        username: String,
        /// True to pin, false to unpin.
        on: bool,
    },
    /// Type 2: block or unblock the person.
    SetBlackList {
        /// The `@openim` username.
        username: String,
        /// True to block, false to unblock.
        on: bool,
    },
    /// Type 3: set the remark; an empty remark clears it.
    SetRemark {
        /// The `@openim` username.
        username: String,
        /// The new remark, or empty to clear it.
        remark: String,
    },
    /// Type 4: remove the person from contacts.
    DelContact {
        /// The `@openim` username.
        username: String,
    },
    /// Type 5: mute or unmute the chat.
    SetMute {
        /// The `@openim` username.
        username: String,
        /// True to mute, false to unmute.
        on: bool,
    },
    /// Type 6: star or unstar the person.
    SetStar {
        /// The `@openim` username.
        username: String,
        /// True to star, false to unstar.
        on: bool,
    },
    /// Type 17: fold or unfold the chat.
    SetMsgFold {
        /// The `@openim` username.
        username: String,
        /// True to fold, false to unfold.
        on: bool,
    },
}

impl OpenImOplog {
    /// The request's type number.
    pub fn wire_type(&self) -> u64 {
        match self {
            Self::SetTop { .. } => 1,
            Self::SetBlackList { .. } => 2,
            Self::SetRemark { .. } => 3,
            Self::DelContact { .. } => 4,
            Self::SetMute { .. } => 5,
            Self::SetStar { .. } => 6,
            Self::SetMsgFold { .. } => 17,
        }
    }

    /// The WeCom username the change is for.
    pub fn username(&self) -> &str {
        match self {
            Self::SetTop { username, .. }
            | Self::SetBlackList { username, .. }
            | Self::SetRemark { username, .. }
            | Self::DelContact { username }
            | Self::SetMute { username, .. }
            | Self::SetStar { username, .. }
            | Self::SetMsgFold { username, .. } => username,
        }
    }
}

fn setting(on: bool) -> u64 {
    if on {
        1
    } else {
        2
    }
}

/// The CGI 806 request for one change.
pub fn oplog_request(change: &OpenImOplog) -> Result<ContactRpc> {
    let username = change.username();
    ensure!(
        openim_username(username) && !username.ends_with("@kefu.openim"),
        "invalid_openim_contact_target"
    );
    let mut buffer = vec![p::bytes(1, username.as_bytes())];
    match change {
        OpenImOplog::SetRemark { remark, .. } => {
            ensure!(
                remark.len() <= MAX_OPENIM_REMARK_BYTES.min(MAX_LABEL_BYTES)
                    && !remark.chars().any(char::is_control),
                "invalid_contact_input"
            );
            buffer.push(p::bytes(2, remark.as_bytes()));
        }
        OpenImOplog::DelContact { .. } => {}
        OpenImOplog::SetTop { on, .. }
        | OpenImOplog::SetBlackList { on, .. }
        | OpenImOplog::SetMute { on, .. }
        | OpenImOplog::SetStar { on, .. }
        | OpenImOplog::SetMsgFold { on, .. } => buffer.push(p::uint(2, setting(*on))),
    }
    Ok(ContactRpc {
        cgi: OPLOG_CGI.0,
        path: OPLOG_CGI.1.into(),
        body: p::message(&[
            p::uint(1, change.wire_type()),
            p::bytes(2, &p::message(&buffer)?),
        ])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written from the Linux 4.1.13.26 `OpenIMOplogReq` layout in the
    // static report: {1: type, 2: {1: username, 2: value}}; values made up.
    // "a@openim" is 61 40 6f 70 65 6e 69 6d.
    #[test]
    fn each_change_has_its_type_and_buffer() {
        let user = || "a@openim".to_owned();
        let cases = [
            (
                OpenImOplog::SetTop {
                    username: user(),
                    on: true,
                },
                "0801120c0a0861406f70656e696d1001",
            ),
            (
                OpenImOplog::SetMute {
                    username: user(),
                    on: false,
                },
                "0805120c0a0861406f70656e696d1002",
            ),
            (
                OpenImOplog::SetBlackList {
                    username: user(),
                    on: true,
                },
                "0802120c0a0861406f70656e696d1001",
            ),
            (
                OpenImOplog::SetStar {
                    username: user(),
                    on: true,
                },
                "0806120c0a0861406f70656e696d1001",
            ),
            (
                OpenImOplog::SetMsgFold {
                    username: user(),
                    on: true,
                },
                "0811120c0a0861406f70656e696d1001",
            ),
            (
                OpenImOplog::DelContact { username: user() },
                "0804120a0a0861406f70656e696d",
            ),
            (
                OpenImOplog::SetRemark {
                    username: user(),
                    remark: "Rm".into(),
                },
                "0803120e0a0861406f70656e696d1202526d",
            ),
        ];
        for (change, expected) in cases {
            let rpc = oplog_request(&change).unwrap();
            assert_eq!(
                (rpc.cgi, rpc.path.as_str()),
                (806, "/cgi-bin/micromsg-bin/openimoplog")
            );
            assert_eq!(rpc.body, hex::decode(expected).unwrap(), "{change:?}");
        }
        // An empty remark clears it: field 2 present and empty.
        let clear = OpenImOplog::SetRemark {
            username: user(),
            remark: String::new(),
        };
        assert_eq!(
            oplog_request(&clear).unwrap().body,
            hex::decode("0803120c0a0861406f70656e696d1200").unwrap()
        );
    }

    #[test]
    fn only_wecom_people_and_clean_remarks_are_accepted() {
        assert!(oplog_request(&OpenImOplog::DelContact {
            username: "wxid_a".into()
        })
        .is_err());
        assert!(oplog_request(&OpenImOplog::SetTop {
            username: "d@kefu.openim".into(),
            on: true
        })
        .is_err());
        let control = OpenImOplog::SetRemark {
            username: "a@openim".into(),
            remark: "a\nb".into(),
        };
        assert!(oplog_request(&control).is_err());
        let long = OpenImOplog::SetRemark {
            username: "a@openim".into(),
            remark: "x".repeat(257),
        };
        assert!(oplog_request(&long).is_err());
    }
}
