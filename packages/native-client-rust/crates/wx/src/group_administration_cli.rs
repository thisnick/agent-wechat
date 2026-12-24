//! `wx groups admins` and `wx groups join-approval`: what a group's owner manages.
use super::*;

#[derive(Subcommand)]
pub(crate) enum GroupAdminCommand {
    /// Make a member an administrator of the group. Running this again changes nothing.
    Add {
        /// Group ID from wx groups list.
        id: String,
        /// Contact ID of the member, from wx groups members.
        member: String,
    },
    /// Take the administrator role away from a member, who stays in the group.
    Remove {
        /// Group ID from wx groups list.
        id: String,
        /// Contact ID of the administrator, from administratorIds in wx groups get.
        member: String,
    },
}

/// Whether new members need approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum JoinApproval {
    /// New members need approval from the owner or an administrator.
    On,
    /// New members join directly.
    Off,
}

pub(crate) async fn admins(r: &Remote, command: GroupAdminCommand) -> Result<Value> {
    let (method, id, member) = match command {
        GroupAdminCommand::Add { id, member } => (reqwest::Method::PUT, id, member),
        GroupAdminCommand::Remove { id, member } => (reqwest::Method::DELETE, id, member),
    };
    let path = format!("groups/{}/administrators/{}", encode(&id), encode(&member));
    r.request(method, &r.path(&path)?, None, None).await
}

pub(crate) async fn join_approval(r: &Remote, id: &str, approval: JoinApproval) -> Result<Value> {
    let path = r.path(&format!("groups/{}/join-approval", encode(id)))?;
    let body = json!({"required": approval == JoinApproval::On});
    r.request(reqwest::Method::PUT, &path, Some(body), None)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> std::result::Result<GroupCommand, clap::Error> {
        let mut argv = vec!["wx", "groups"];
        argv.extend_from_slice(args);
        match Cli::try_parse_from(argv)?.command {
            Command::Groups {
                command: Some(command),
                ..
            } => Ok(command),
            _ => panic!("group command expected"),
        }
    }

    #[test]
    fn administration_commands_name_their_change_and_take_no_key() {
        assert!(matches!(
            parse(&["admins", "add", "g@chatroom", "peer"]).unwrap(),
            GroupCommand::Admins { command: GroupAdminCommand::Add { member, .. } } if member == "peer"
        ));
        assert!(matches!(
            parse(&["admins", "remove", "g@chatroom", "peer"]).unwrap(),
            GroupCommand::Admins {
                command: GroupAdminCommand::Remove { .. }
            }
        ));
        assert!(matches!(
            parse(&["join-approval", "g@chatroom", "on"]).unwrap(),
            GroupCommand::JoinApproval {
                approval: JoinApproval::On,
                ..
            }
        ));
        assert!(parse(&["join-approval", "g@chatroom"]).is_err());
        let key = [
            "join-approval",
            "g@chatroom",
            "off",
            "--idempotency-key",
            "k",
        ];
        assert!(parse(&key).is_err());
    }
}
