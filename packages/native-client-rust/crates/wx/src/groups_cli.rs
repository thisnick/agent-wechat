//! `wx groups` subcommands: saved groups and members, live lookups and group
//! changes.
use super::*;

#[path = "group_administration_cli.rs"]
mod administration;
pub(crate) use administration::{admins, join_approval, GroupAdminCommand, JoinApproval};
#[path = "group_pins_cli.rs"]
mod pins;
pub(crate) use pins::{pins, GroupPinCommand};

#[derive(Subcommand)]
pub(crate) enum GroupCommand {
    /// List saved entries with optional pagination.
    List {
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
    },

    #[command(flatten)]
    Catalog(CatalogCommand),
    /// Fetch the member roster for a known group ID live from WeChat without saving it.
    Lookup {
        /// Group ID, ending in @chatroom, to fetch the member roster for.
        room: String,
        /// Roster version to request from WeChat; the reply shows the current version.
        #[arg(long, default_value_t = 0)]
        version: u32,
    },
    /// Create a group with two to forty initial members.
    Create {
        /// Contact IDs of the initial members, from wx contacts list; two to forty.
        #[arg(required = true, num_args = 2..=40)]
        members: Vec<String>,
        /// Shared name for the new group.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Change a group's shared name.
    Rename {
        /// Group ID from wx groups list.
        id: String,
        /// New shared name for the group.
        name: String,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Set or clear your private name for a group, which only this account sees.
    Remark {
        /// Group ID from wx groups list.
        id: String,
        /// Your private name for the group; outer spaces are removed.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        remark: Option<String>,
        /// Clear your private name for this group.
        #[arg(long)]
        clear: bool,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Publish a text-only group announcement. WeChat lets only the owner and administrators publish.
    Announce {
        /// Group ID from wx groups list.
        id: String,
        /// Announcement text, at most 2000 characters; outer spaces and line breaks are removed.
        text: String,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Save a joined group's invite QR code, fetched live from WeChat. It is valid for about 7 days.
    QrCode {
        /// Group ID from wx groups list.
        id: String,
        /// Save the image (usually PNG) to this new file.
        #[arg(long)]
        output: PathBuf,
    },
    /// Add or remove a group's administrators. WeChat normally lets only the owner do this.
    Admins {
        #[command(subcommand)]
        command: GroupAdminCommand,
    },
    /// Set whether new members of a group need approval. wx groups get shows it as joinApproval.
    JoinApproval {
        /// Group ID from wx groups list.
        id: String,
        /// On to require approval, off to let new members join directly.
        #[arg(value_enum)]
        approval: JoinApproval,
    },
    /// List, add or remove the messages pinned at the top of a group for every member.
    Pins {
        #[command(subcommand)]
        command: GroupPinCommand,
    },
    /// List a group under Contacts → Groups in WeChat. Membership is unchanged.
    SaveToContacts {
        /// Group ID from wx groups list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Stop listing a group under Contacts → Groups. You stay a member of the group.
    RemoveFromContacts {
        /// Group ID from wx groups list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Leave a group while retaining local history.
    Leave {
        /// Group ID from wx groups list.
        id: String,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Change your display name in a group.
    MyName {
        /// Group ID from wx groups list.
        id: String,
        /// Your new display name in this group.
        display_name: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Clear a group's announcement when permitted.
    ClearAnnouncement {
        /// Group ID from wx groups list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
}
