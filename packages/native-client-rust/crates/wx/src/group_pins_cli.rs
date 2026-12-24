//! `wx groups pins`: the messages pinned at the top of a group.
use super::*;

#[derive(Subcommand)]
pub(crate) enum GroupPinCommand {
    /// List the messages pinned in a joined group, read live from WeChat.
    List {
        /// Group ID from wx groups list.
        id: String,
    },
    /// Pin a message for every member of the group. A message that is already pinned is returned
    /// as it is, so running this again is safe. A group holds five pins.
    Add {
        /// Group ID from wx groups list.
        id: String,
        /// ID of a saved message in the group, from wx messages list.
        message_id: String,
        /// When the group already has five pins, replace the earliest one instead of refusing.
        #[arg(long)]
        replace_earliest: bool,
    },
    /// Remove a pin for every member of the group. A pin that is already gone is reported as
    /// `group_pin_not_found`.
    Remove {
        /// Group ID from wx groups list.
        id: String,
        /// Pin ID from wx groups pins list.
        pin_id: u32,
    },
}

pub(crate) async fn pins(r: &Remote, command: GroupPinCommand) -> Result<Value> {
    let (method, path, body) = match command {
        GroupPinCommand::List { id } => (
            reqwest::Method::GET,
            format!("groups/{}/pins", encode(&id)),
            None,
        ),
        GroupPinCommand::Add {
            id,
            message_id,
            replace_earliest,
        } => (
            reqwest::Method::POST,
            format!("groups/{}/pins", encode(&id)),
            Some(json!({"messageId":message_id,"replaceEarliest":replace_earliest})),
        ),
        GroupPinCommand::Remove { id, pin_id } => (
            reqwest::Method::DELETE,
            format!("groups/{}/pins/{pin_id}", encode(&id)),
            None,
        ),
    };
    r.request(method, &r.path(&path)?, body, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> std::result::Result<GroupPinCommand, clap::Error> {
        let mut argv = vec!["wx", "groups", "pins"];
        argv.extend_from_slice(args);
        match Cli::try_parse_from(argv)?.command {
            Command::Groups {
                command: Some(GroupCommand::Pins { command }),
                ..
            } => Ok(command),
            _ => panic!("group pins command expected"),
        }
    }

    #[test]
    fn pin_commands_take_a_group_and_no_idempotency_key() {
        assert!(matches!(
            parse(&["list", "g@chatroom"]).unwrap(),
            GroupPinCommand::List { id } if id == "g@chatroom"
        ));
        assert!(matches!(
            parse(&["add", "g@chatroom", "msg_1"]).unwrap(),
            GroupPinCommand::Add { message_id, replace_earliest: false, .. } if message_id == "msg_1"
        ));
        assert!(matches!(
            parse(&["add", "g@chatroom", "msg_1", "--replace-earliest"]).unwrap(),
            GroupPinCommand::Add {
                replace_earliest: true,
                ..
            }
        ));
        assert!(matches!(
            parse(&["remove", "g@chatroom", "4"]).unwrap(),
            GroupPinCommand::Remove { pin_id: 4, .. }
        ));
        assert!(parse(&["remove", "g@chatroom", "msg_1"]).is_err());
        assert!(parse(&["add", "g@chatroom", "msg_1", "--idempotency-key", "k"]).is_err());
        assert!(parse(&["list"]).is_err());
    }
}
