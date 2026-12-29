mod contact_labels_cli;
mod contact_requests_cli;
use anyhow::{bail, Context, Result};
use clap::{Args, FromArgMatches, Parser, Subcommand};
use contact_requests_cli::{ContactPrivacyOptions, ContactRemarkOptions};
use serde_json::{json, Value};
#[cfg(all(unix, test))]
use std::os::unix::fs::MetadataExt;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wechat_core::Core;
mod calls_cli;
mod cli_help;
mod client_actions;
mod media_cli;
use media_cli::private_media_output;
mod article_cli;
mod completions;
mod config;
mod connection;
mod ctrl_c;
mod daemon;
mod doctor;
mod doctor_discovery;
mod downloads_cli;
mod events;
mod favorites_cli;
mod groups_cli;
use groups_cli::GroupCommand;
mod chats_cli;
use chats_cli::ChatCommand;
mod feedback;
mod job_commands;
use job_commands::{MediaJobAction, MediaJobsCommand, OperationAction};
mod login;
mod me_cli;
mod messages_batch_cli;
mod messages_send_args;
mod miniprogram_cli;
mod moments_cli;
mod official_accounts_cli;
mod open_files;
mod outcome;
mod output;
mod parent_watch;
mod port_owner;
mod profile_cli;
mod profile_export;
mod recall_cli;
mod red_packet_commands;
mod reminders_cli;
mod remote;
mod renamed_routes;
mod run_account;
mod run_commands;
mod run_startup;
mod service;
mod settings;
mod stickers_cli;
mod store_cli;
mod transcribe_cli;
mod transfer_commands;
mod translate_cli;
mod unsafe_cli;
mod unsafe_projections_cli;
mod unsafe_pushes_cli;
mod wait;
use messages_send_args::MessageSendArgs;
use outcome::{failure, set_exit};
use output::Output;
use remote::{encode, query, Remote};
use store_cli::{offline, StoreCommand};
use wait::{wait_operation, wait_operation_checked};

#[derive(Parser)]
#[command(
    name = "wx",
    bin_name = "wx",
    version,
    about = "Standalone native WeChat daemon and authenticated client"
)]
struct Cli {
    /// Print machine-readable JSON, including errors and progress.
    #[arg(long, global = true)]
    json: bool,
    /// Read local daemon settings from this TOML file.
    #[arg(long, global = true)]
    server_config: Option<PathBuf>,
    /// Use this local daemon data directory.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Read the API token from a local private file (AGENT_WECHAT_TOKEN_FILE).
    #[arg(long, global = true)]
    token_file: Option<PathBuf>,
    /// Read this invocation's API key from a private stdin pipe.
    #[arg(long, global = true, conflicts_with = "token_file")]
    token_stdin: bool,
    /// Bind the local daemon's HTTP listener to this address.
    #[arg(long, global = true)]
    listen: Option<SocketAddr>,
    /// Additional HTTPS listener for other machines. Requires both TLS files.
    #[arg(long, global = true)]
    network_listen: Option<SocketAddr>,
    /// Read the PEM certificate for the daemon's HTTPS listener.
    #[arg(long, global = true)]
    tls_cert_file: Option<PathBuf>,
    /// Read the private PEM key for the daemon's HTTPS listener.
    #[arg(long, global = true)]
    tls_key_file: Option<PathBuf>,
    /// Additional trusted CA for this client invocation; TLS verification stays enabled.
    #[arg(long, global = true)]
    ca_cert_file: Option<PathBuf>,
    /// Read saved CLI servers and defaults from this file (AGENT_WECHAT_CONFIG).
    #[arg(long = "config", alias = "client-config", global = true)]
    client_config: Option<PathBuf>,
    /// Use this daemon URL for this command (AGENT_WECHAT_URL).
    #[arg(
        long = "server",
        alias = "url",
        conflicts_with = "server_name",
        global = true
    )]
    url: Option<String>,
    /// Use a saved server for this command (AGENT_WECHAT_SERVER).
    #[arg(long, global = true)]
    server_name: Option<String>,
    /// Use this registered stopped local profile for offline reads.
    #[arg(long, global = true)]
    local_profile: Option<String>,
    /// Use an account ID or alias for this command (AGENT_WECHAT_ACCOUNT).
    #[arg(long, global = true)]
    account: Option<String>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Read Saved stickers and prepare local sticker media.
    Stickers {
        #[command(subcommand)]
        command: stickers_cli::StickerCommand,
    },
    /// Read saved Favorites and their tags; add chat messages, remove favorites and change tags.
    Favorites {
        #[command(subcommand)]
        command: favorites_cli::FavoriteCommand,
    },
    /// Show the CLI version, build target and API capabilities.
    Version,
    /// Show the repository link and a pre-filled bug-report URL.
    Feedback {
        /// Open the pre-filled bug-report URL in the default browser (human mode only).
        #[arg(long)]
        open: bool,
    },
    /// Show bundled third-party license notices.
    Licenses,
    /// Generate shell completion scripts for wx.
    Completions {
        /// Shell to generate completions for.
        shell: completions::CompletionShell,
    },
    /// Inspect configuration and manage saved servers.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Run the daemon in the foreground. Use the supplied service unit for background ownership.
    Serve {
        /// Stop gracefully when the process that started this daemon exits, for an app that owns it.
        #[arg(long)]
        exit_with_parent: bool,
    },
    /// Start, restart, inspect, stop or install the local background daemon.
    Daemon {
        #[command(subcommand)]
        command: daemon::DaemonCommand,
    },
    #[command(alias = "profile")]
    /// Register and read stopped local WeChat profiles.
    Profiles {
        #[command(subcommand)]
        command: profile_cli::ProfileCommand,
    },
    /// Show the selected server's health and identity.
    Status,
    /// Observe calls or use this computer's microphone, speakers and camera.
    Calls {
        #[command(subcommand)]
        command: Option<calls_cli::CallsCommand>,
    },
    /// Look up known contact IDs on the selected account.
    #[command(hide = true)]
    LookupContacts {
        /// One or two distinct contact IDs to look up live on WeChat.
        #[arg(required = true, num_args = 1..=2)]
        ids: Vec<String>,
    },
    /// Look up a known group ID on the selected account.
    #[command(hide = true)]
    LookupGroup {
        /// Group ID, ending in @chatroom, to fetch the member roster for.
        room: String,
        /// Roster version to request from WeChat; the reply shows the current version.
        #[arg(long, default_value_t = 0)]
        version: u32,
    },
    #[command(alias = "account")]
    /// Manage accounts and inspect or connect the selected account.
    Accounts {
        #[command(subcommand)]
        command: AccountCommand,
    },
    /// Fetch new messages for the selected account.
    Sync {
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
    /// List transfers still waiting for their receiver.
    Transfers {
        #[command(subcommand)]
        command: transfer_commands::TransfersCommand,
    },
    /// Find chats and change their read state and settings.
    Chats {
        #[command(subcommand)]
        command: ChatCommand,
    },
    /// Inspect, cancel or retry media jobs: file, image, video and voice sends, downloads and sticker work.
    #[command(alias = "jobs")]
    MediaJobs {
        #[command(subcommand)]
        command: MediaJobsCommand,
    },
    /// Inspect or cancel account operations: sign-in, sync, recall, forward, contact and group changes, and media writeback repair.
    #[command(alias = "operations")]
    AccountOperations {
        #[command(subcommand)]
        command: OperationAction,
    },
    /// Sign the selected account in or out of WeChat.
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// List message threads for the selected account.
    #[command(hide = true)]
    Threads {
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Find contacts and refresh their saved information.
    Contacts {
        #[command(subcommand)]
        command: Option<ContactCommand>,
        /// Only list contacts whose name, remark, ID, label, description or name/remark pinyin (full or initials) contains this text.
        #[arg(long)]
        search: Option<String>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Find groups and manage their names, settings and members.
    Groups {
        #[command(subcommand)]
        command: Option<GroupCommand>,
        /// Only list groups whose name, remark, ID or name/remark pinyin (full or initials) contains this text.
        #[arg(long)]
        search: Option<String>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read and edit your account's personal profile, avatar, Moments cover, and QR code.
    Me {
        #[command(subcommand)]
        command: Option<me_cli::MeCommand>,
    },
    /// Look up a Mini Program and download its package.
    #[command(name = "miniprogram")]
    MiniProgram {
        #[command(subcommand)]
        command: miniprogram_cli::MiniProgramCommand,
    },
    /// Read the Moments feed, albums, posts and notices, save their photos and
    /// videos, like or comment on posts, and post and delete your own posts.
    Moments {
        #[command(subcommand)]
        command: moments_cli::MomentsCommand,
    },
    /// List followed Official Accounts, inspect or refresh profiles, and read their article feed.
    #[command(name = "official-accounts")]
    OfficialAccounts {
        #[command(subcommand)]
        command: official_accounts_cli::OfficialAccountsCommand,
    },
    /// Read or send messages and retrieve their attachments.
    Messages {
        #[command(subcommand)]
        command: MessageCommand,
    },
    /// Read account events or watch for new events.
    Events {
        #[command(subcommand)]
        command: Option<EventCommand>,
        /// Start after this event cursor, such as the last one you processed. Without it, a listing shows the most recent events and --watch starts from the newest event.
        #[arg(long)]
        after: Option<String>,
        /// Keep printing new events as they arrive instead of listing once.
        #[arg(long)]
        watch: bool,
    },
    #[command(alias = "access-tokens")]
    /// Create and revoke API tokens for selected accounts.
    Tokens {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Offline operations require exclusive ownership; stop the daemon and official client first.
    Store {
        #[command(subcommand)]
        command: StoreCommand,
    },
    /// UNSUPPORTED: Opt-in unsafe protocol escape hatches (disabled by default; set schemaVersion = 1 and allowUnsafeProtocol = true in ~/.config/agent-wechat/server/config.toml, $XDG_CONFIG_HOME/agent-wechat/server/config.toml, or --server-config / AGENT_WECHAT_SERVER_CONFIG, with dedicated unsafe-* scopes).
    #[command(hide = true)]
    Unsafe {
        #[command(subcommand)]
        command: unsafe_cli::UnsafeCommand,
    },
}
#[derive(Subcommand)]
enum ConfigCommand {
    /// Show the resolved local daemon configuration.
    Show,
    /// Show the resolved client endpoint, token-file path and account.
    Client,
    #[command(alias = "server")]
    /// Register servers and select the default server for this CLI.
    Servers {
        #[command(subcommand)]
        command: ServerCommand,
    },
}
#[derive(Subcommand)]
enum ServerCommand {
    /// Save a server URL and the local path to its API token file.
    Add {
        /// Name to save the server under.
        name: String,
        /// Daemon URL, such as https://wx.example.com.
        #[arg(long)]
        url: String,
        /// File holding this server's API token.
        #[arg(long)]
        token_file: PathBuf,
    },
    /// List saved servers and the current selection.
    List,
    /// Remove a saved server from this CLI's configuration.
    Remove {
        /// Saved server name from wx config servers list.
        name: String,
    },
    #[command(alias = "use")]
    /// Save the server to use for subsequent commands.
    Select {
        /// Saved server name from wx config servers list.
        name: String,
    },
}
#[derive(Subcommand)]
enum AccountCommand {
    /// List accounts on the selected server.
    List,
    /// Create an account slot with an ID or alias.
    Create {
        /// ID for the new account; the daemon picks one if you give only --alias.
        id: Option<String>,
        /// Short name you can use in place of the account ID.
        #[arg(long)]
        alias: Option<String>,
    },
    /// Show one account by ID or alias, or the selected account.
    Get {
        /// Account ID or alias from wx accounts list; omit for the selected account.
        id: Option<String>,
    },
    #[command(alias = "default")]
    /// Save the default account for the selected named server.
    Select {
        /// Account ID or alias from wx accounts list.
        id: String,
    },
    /// Rename an account's alias.
    Alias {
        /// Account ID or current alias from wx accounts list.
        id: String,
        /// New alias for the account.
        alias: String,
    },
    /// Remove a signed-out profile from the hub, retaining its local files.
    Remove {
        /// Account ID from wx accounts list.
        id: String,
        /// Repeat the exact account ID to confirm removal.
        #[arg(long)]
        confirm: String,
    },
    /// Show authentication and connection state for the selected account.
    Status,
    /// Read or update this account's hub-side automatic download policy.
    Settings {
        /// Maximum automatic download size in MiB (0 keeps thumbnails and voice automatic).
        #[arg(long, value_parser = clap::value_parser!(u64).range(0..=512))]
        auto_download_max_mb: Option<u64>,
    },
    /// Show features available to the selected account.
    Capabilities,
    /// Reconnect the selected account using its saved WeChat session.
    Connect {
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
    /// Disconnect the selected account while keeping its saved login.
    Disconnect,
}
#[derive(Subcommand)]
enum ContactCommand {
    /// List saved contacts with optional pagination.
    List {
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
        /// Include all cached people, even non-contacts and unknown relationships.
        #[arg(long)]
        all: bool,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
    },

    /// Discover a person on WeChat by WeChat ID. Phone lookup is unverified.
    Search {
        /// Discovery query, distinct from local contacts find. A WeCom person's ID ends in `@openim`.
        query: String,
        /// Group (`@chatroom`) the WeCom person is a member of, to find them there.
        #[arg(long)]
        group: Option<String>,
    },
    /// List, refresh, create, rename or delete the account's contact labels (tags).
    Labels {
        #[command(subcommand)]
        command: contact_labels_cli::ContactLabelCommand,
    },
    /// Inspect, send, accept or locally delete friend-request conversations.
    Requests {
        #[command(subcommand)]
        command: ContactRequestCommand,
    },
    /// Change a contact's privacy settings, remark, private description or image, labels, star or block; keep omitted settings.
    #[command(group(clap::ArgGroup::new("contact_change").args(["chats_only", "hide_my_posts", "hide_their_posts", "remark", "clear_remark", "description", "clear_description", "remark_image", "clear_remark_image", "labels", "clear_labels", "starred", "blocked"]).required(true).multiple(true)))]
    Set {
        /// Exact existing contact ID.
        id: String,
        #[command(flatten)]
        marks: contact_requests_cli::ContactMarkOptions,
        #[command(flatten)]
        privacy: ContactPrivacyOptions,
        #[command(flatten)]
        remark: ContactRemarkOptions,
        #[command(flatten)]
        notes: contact_requests_cli::ContactNoteOptions,
        #[command(flatten)]
        labels: contact_labels_cli::ContactLabelOptions,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Save your private image for a contact, set with `wx contacts set --remark-image`, to a new file.
    RemarkImage {
        /// Exact existing contact ID.
        id: String,
        /// Save the image to this new file.
        #[arg(long, short)]
        output: PathBuf,
    },
    /// Remove this account's contact relationship while preserving chat history.
    Remove {
        /// Exact existing contact ID, ordinary or WeCom.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },

    #[command(flatten)]
    Catalog(CatalogCommand),
    /// Look up one or two known contact IDs live on WeChat without saving the result.
    Lookup {
        /// One or two distinct contact IDs to look up live on WeChat.
        #[arg(required = true, num_args = 1..=2)]
        ids: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ContactRequestCommand {
    /// List saved request conversations in both directions; history is not server pending proof.
    List {
        /// Filter by incoming or outgoing direction.
        #[arg(long,value_parser=["incoming","outgoing"])]
        direction: Option<String>,
        /// Show only current incoming acceptance candidates.
        #[arg(long)]
        actionable: bool,
        /// Match saved names, peer identities and verification text.
        #[arg(long)]
        search: Option<String>,
        /// Maximum number of rows on this page, from 1 to 200.
        #[arg(long)]
        limit: Option<usize>,
        /// Exact nextCursor from the same query.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Inspect one request, its verification history and current version.
    Get {
        /// Exact request ID from list.
        id: String,
    },
    /// Send one friend request using an opaque result from contacts search.
    /// When any privacy flag is supplied, omitted privacy flags default to false.
    Send {
        /// Exact recipientRef from discovery on this account.
        recipient_ref: String,
        /// Owner-supplied verification greeting.
        #[arg(long)]
        message: String,
        #[command(flatten)]
        privacy: ContactPrivacyOptions,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Accept the exact inspected version of an incoming request.
    /// When any privacy flag is supplied, omitted privacy flags default to false.
    Accept {
        /// Request ID from list/get.
        id: String,
        /// Current version returned by list/get.
        #[arg(long)]
        expected_version: String,
        #[command(flatten)]
        privacy: ContactPrivacyOptions,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Delete local request conversation/history. Does not reject or cancel on WeChat.
    Delete {
        /// Request ID from list/get.
        id: String,
        /// Current version returned by list/get.
        #[arg(long)]
        expected_version: String,
        #[command(flatten)]
        options: SettingOptions,
    },
}

#[derive(Subcommand)]
enum CatalogCommand {
    /// Retrieve a saved avatar or request an avatar refresh.
    Avatar {
        /// ID of the contact whose avatar to retrieve.
        id: String,
        /// Save the avatar to this new file (required unless --refresh).
        #[arg(long)]
        output: Option<PathBuf>,
        /// Ask WeChat for a fresh avatar instead of reading the saved one.
        #[arg(long)]
        refresh: bool,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30)]
        wait: u64,
    },
    /// Show a saved entry by ID.
    Get {
        /// ID of the contact or group, from the matching list command.
        id: String,
    },
    /// Find saved entries matching a name, remark, pinyin or ID; contacts also match label names and description.
    Find {
        /// Text to search for: a name, remark, pinyin (full or initials) or ID.
        query: String,
    },
    /// Refresh one entry from WeChat.
    Refresh {
        /// ID of the contact or group, from the matching list command.
        id: String,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
    /// List, inspect or update a group's members.
    Members {
        #[command(subcommand)]
        command: MemberCommand,
    },
    /// Refresh the catalog from WeChat.
    Sync {
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
}
#[derive(Args)]
struct MutationOptions {
    /// Reuse this key when retrying so the daemon applies the request only once.
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for completion; the work keeps running after the wait ends.
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    wait: u64,
}
/// Options for a change that sets a value. Repeating it leaves the same
/// result, so it takes no idempotency key: run the command again to retry.
#[derive(Args)]
struct SettingOptions {
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for completion; the work keeps running after the wait ends.
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    wait: u64,
}
#[derive(Subcommand)]
enum MemberCommand {
    /// List saved members of a group.
    List {
        /// Group ID from wx groups list.
        id: String,
        /// Only list members whose ID, WeChat ID, nickname, remark or name in this group contains this text; repeat it with --cursor.
        #[arg(long)]
        search: Option<String>,
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show one saved group member.
    Get {
        /// Group ID from wx groups list.
        id: String,
        /// Member's contact ID, from wx groups members list.
        username: String,
    },
    /// Refresh a group's member list from WeChat.
    Refresh {
        /// Group ID from wx groups list.
        id: String,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30, conflicts_with = "detach")]
        wait: u64,
    },
    /// Add one or more contacts to a group.
    Add {
        /// Group ID from wx groups list.
        id: String,
        /// Contact IDs to add; give one or more.
        #[arg(required = true)]
        members: Vec<String>,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Remove one or more members from a group.
    Remove {
        /// Group ID from wx groups list.
        id: String,
        /// Member IDs to remove; give one or more.
        #[arg(required = true)]
        members: Vec<String>,
        #[command(flatten)]
        options: MutationOptions,
    },
}
#[derive(Subcommand)]
enum EventCommand {
    /// Stream new events, optionally saving a resume cursor.
    Watch {
        /// Start after this event cursor, such as the last one you processed. Without it, the watch resumes from --cursor-file or starts from the newest event.
        #[arg(long)]
        after: Option<String>,
        /// Save the last event cursor to this private file and resume from it next time.
        #[arg(long)]
        cursor_file: Option<PathBuf>,
    },
    /// Read events after a cursor, or the most recent events.
    List {
        /// Start after this event cursor, such as the last one you processed. Without it, the most recent events are shown.
        #[arg(long)]
        after: Option<String>,
        /// Return at most this many events.
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Save a consumer's progress through an event cursor.
    Ack {
        /// Name of the consumer whose progress is being saved.
        #[arg(long)]
        consumer: String,
        /// Cursor of the last event this consumer has finished handling.
        #[arg(long)]
        through: String,
    },
}
#[derive(Subcommand)]
enum AuthCommand {
    /// Show the selected account's WeChat login state.
    Status,
    /// Inspect or cancel a WeChat login attempt.
    Attempts {
        #[command(subcommand)]
        command: OperationAction,
    },
    /// Sign in using saved device trust or a phone-approved QR code.
    Login {
        /// Use supported stopped Linux files in place; optional absolute path on the daemon host, not the CLI host. macOS/Windows profiles are unverified.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "")]
        official: Option<String>,
        /// Reuse this key when retrying so the daemon applies the request only once.
        #[arg(long)]
        idempotency_key: Option<String>,
        /// Which sign-in method to use; auto tries saved device trust first, then a QR code.
        #[arg(long,value_parser=["auto","saved-device","qr"],default_value="auto")]
        strategy: String,
        /// Replace an expired, unscanned QR code automatically, or leave it expired.
        #[arg(long,value_parser=["auto","manual"],default_value="auto")]
        qr_refresh: String,
        /// Most times an expired QR code is replaced automatically (0 to 3).
        #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u8).range(0..=3))]
        max_refreshes: u8,
        /// Skip saved device trust and sign in with a QR code.
        #[arg(long, alias = "qr")]
        force_qr: bool,
        /// Never show a QR code; sign in only with saved device trust.
        #[arg(long, alias = "saved-only", conflicts_with = "force_qr")]
        no_qr: bool,
        /// Seconds to allow for the login to finish (30 to 900).
        #[arg(long, alias = "wait", default_value_t = 300)]
        timeout: u64,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Save the login QR code PNG to this path; later refreshes add a -N suffix.
        #[arg(long, alias = "qr-out")]
        qr_output: Option<PathBuf>,
    },
    /// Show a login attempt by ID.
    Operation {
        /// Login attempt ID printed by wx auth login.
        id: String,
    },
    /// Cancel a login attempt by ID.
    Cancel {
        /// Login attempt ID printed by wx auth login.
        id: String,
    },
    /// Show or save the QR code for a login attempt.
    Qr {
        /// Login attempt ID printed by wx auth login.
        id: String,
        /// Save the QR code PNG to this path instead of the default folder.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Disconnect while retaining the saved WeChat login.
    Disconnect,
    /// Sign out locally while retaining saved credentials.
    #[command(hide = true)]
    LogoutLocal,
    /// Sign out of WeChat and disable automatic reconnection.
    Logout {
        /// Sign out on the daemon and keep saved credentials, without contacting WeChat.
        #[arg(long, conflicts_with_all = ["idempotency_key", "detach", "wait"])]
        local: bool,
        /// Reuse this key when retrying so the daemon applies the request only once.
        #[arg(long)]
        idempotency_key: Option<String>,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the work keeps running after the wait ends.
        #[arg(long, default_value_t = 30)]
        wait: u64,
    },
    /// Forget local authentication material while retaining history.
    Forget {
        /// Confirm discarding this account's saved login credentials; history is kept.
        #[arg(long, required = true)]
        yes: bool,
        /// Reuse this key when retrying so the daemon applies the request only once.
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}
#[derive(Subcommand)]
enum MessageCommand {
    /// Recall messages you sent, using their opaque local IDs and exact remote IDs.
    Recall(recall_cli::RecallArgs),
    /// Accept or send back a transfer you received.
    #[command(subcommand)]
    Transfer(transfer_commands::TransferCommand),
    /// Inspect or open an ordinary red packet.
    #[command(subcommand)]
    RedPacket(red_packet_commands::RedPacketCommand),
    /// Stream message events, optionally saving a resume cursor.
    Watch {
        /// Start after this event cursor, such as the last one you processed. Without it, the watch resumes from --cursor-file or starts from the newest event.
        #[arg(long)]
        after: Option<String>,
        /// Save the last event cursor to this private file and resume from it next time.
        #[arg(long)]
        cursor_file: Option<PathBuf>,
    },
    /// Retrieve a message attachment or report its availability.
    Media {
        /// Chat ID the message belongs to, from wx chats list.
        thread: String,
        /// Message ID from wx messages list.
        id: String,
        /// Item ID inside a forwarded chat history, from wx messages get (such as 3 or 3_0). A chat history's attachments belong to its items.
        #[arg(long)]
        item: Option<String>,
        /// Copy to retrieve: images have thumbnail, standard and original; videos normal and original; voice encoded. best picks the best available and full means original.
        #[arg(long,default_value="best",value_parser=["best","thumbnail","standard","original","full","normal","encoded"])]
        quality: String,
        /// Save the attachment to this new file; an existing file is not overwritten.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Use only a copy the daemon has already saved; never start a download.
        #[arg(long)]
        cached_only: bool,
        /// Return as soon as the work is queued instead of waiting for it.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for the download; it keeps running after the wait ends.
        #[arg(long, default_value_t = 20, conflicts_with = "detach")]
        wait: u64,
    },
    /// Inspect or cancel sends, or find a send by its idempotency key.
    Sends {
        #[command(subcommand)]
        command: SendAction,
    },
    /// Inspect, cancel or retry outgoing voice jobs.
    Voice {
        #[command(subcommand)]
        command: MediaJobAction,
    },
    /// List messages in a chat, or search messages across every chat when no chat ID is given.
    List {
        /// Chat ID from wx chats list. Omit to search or list across every chat in the account.
        thread: Option<String>,
        /// Only list messages matching this text; repeat it with --cursor to scan older history.
        #[arg(long)]
        search: Option<String>,
        /// Only list messages from chats of this kind when no chat ID is given: direct, group or system.
        #[arg(long, value_parser = ["direct", "group", "system"], conflicts_with = "thread")]
        kind: Option<String>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Show a message by local ID, optionally qualified by chat.
    Get {
        /// Message ID, or the chat ID when a message ID follows.
        thread_or_id: String,
        /// Message ID from wx messages list, checked to belong to the chat.
        id: Option<String>,
    },
    /// Read 1 to 100 saved messages in one request by local message ID.
    Batch(messages_batch_cli::MessageBatchArgs),
    /// Print the Official Account article a message links to, as Markdown. The daemon fetches the page with the account's web session; only mp.weixin.qq.com links are read.
    Article(article_cli::MessageArticleArgs),
    /// Set, list or remove WeChat reminders about messages. Only this account sees them.
    #[command(subcommand)]
    Reminders(reminders_cli::ReminderCommand),
    /// Translate a message with WeChat's own translation, or remove its translation.
    Translate(translate_cli::TranslateArgs),
    /// Turn a voice note into text with WeChat's own transcription.
    Transcribe(transcribe_cli::TranscribeArgs),
    /// Send text, a URL share, a music card, a contact card, a location pin, an image, a file, a video, a voice note, a Group Note entry or a pat.
    Send(Box<MessageSendArgs>),
    /// Forward one or more stored messages to a chat, individually or combined into a chat-history record.
    Forward {
        /// Destination chat ID from wx chats list.
        #[arg(value_name = "TO_CHAT")]
        destination: String,
        /// One or more opaque local message IDs from wx messages list (up to 100).
        #[arg(required = true, value_name = "MESSAGE_ID")]
        message_ids: Vec<String>,
        /// Optional source chat ID guard; every referenced message must belong to this chat.
        #[arg(long, value_name = "SOURCE_CHAT")]
        from: Option<String>,
        /// Forwarding mode: separate (one by one) or combine (single chat-history record).
        #[arg(long, default_value = "separate", value_parser = ["separate", "combine"])]
        mode: String,
        /// Optional chat-history title override; only valid with --mode combine.
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        /// Optional trailing comment message sent after the forwarded message(s).
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Reuse this key when retrying so the daemon executes the forward only once.
        #[arg(long, value_name = "KEY")]
        idempotency_key: Option<String>,
        /// Return as soon as the forward operation is queued instead of waiting for completion.
        #[arg(long)]
        detach: bool,
        /// Seconds to wait for completion; the operation keeps running after the wait ends.
        #[arg(
            long,
            default_value_t = 30,
            conflicts_with = "detach",
            value_name = "SECONDS"
        )]
        wait: u64,
    },
    /// Download one or more stored messages as a raw file, ZIP archive or extracted directory.
    Download(Box<downloads_cli::DownloadArgs>),
    /// Inspect, save or cancel an ephemeral message download bundle.
    Downloads {
        #[command(subcommand)]
        command: downloads_cli::DownloadsAction,
    },
    /// Show an outgoing send by ID.
    SendStatus {
        /// Send ID printed by wx messages send.
        id: String,
    },
    /// Mark a whole chat read using its current read-state version.
    Read {
        /// Chat ID from wx chats list.
        thread: String,
        /// Read-state version from wx chats get; refused if the chat changed since.
        #[arg(long)]
        expected_version: String,
    },
    /// Fetch new messages for the selected account.
    Sync,
}
#[derive(Subcommand)]
enum SendAction {
    /// Show an outgoing send by ID.
    Get {
        /// Send ID printed by wx messages send.
        id: String,
    },
    /// Request cancellation of an outgoing send.
    Cancel {
        /// Send ID printed by wx messages send.
        id: String,
    },
    /// Find an outgoing send by its original idempotency key.
    Lookup {
        /// Key that was given when the send was submitted.
        #[arg(long)]
        idempotency_key: String,
    },
}
#[derive(Subcommand)]
enum TokenCommand {
    /// List API tokens without revealing their secret values.
    List,
    /// Create an API token with account and permission scopes.
    Create {
        /// Label for the new token.
        name: String,
        /// Account ID the token may use, or * for all accounts; repeat for several.
        #[arg(long, required = true)]
        accounts: Vec<String>,
        /// Permission to grant: read, media, send, read-state, login, admin or calls; repeat.
        #[arg(long, required = true)]
        scopes: Vec<String>,
        /// Expire the token at this Unix time in seconds; it never expires if omitted.
        #[arg(long)]
        expires_at: Option<i64>,
    },
    /// Revoke an API token by ID.
    Revoke {
        /// Token ID from wx tokens list.
        id: String,
    },
}
fn private_input(path: &Path, max: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let f = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || !wechat_platform::private_file(&f)? || m.len() > max {
        bail!("input must be an owner-only bounded regular file");
    }
    let mut bytes = vec![];
    f.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        bail!("input is too large");
    }
    Ok(bytes)
}
pub(crate) fn windows_shell_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw
    }
}
fn ensure_private_user_dir(directory: &Path, label: &str) -> Result<()> {
    if std::fs::symlink_metadata(directory)
        .err()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        wechat_platform::private_dir(directory)?;
    }
    let metadata = std::fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || wechat_platform::is_link(&metadata) {
        bail!("{label} must be owned by this user");
    }
    if !wechat_platform::owned_path(directory)? {
        if cfg!(windows) {
            let display = windows_shell_path(directory);
            bail!(
                "{label} must be owned by this user ({display}); if an earlier elevated run created it, restore ownership with `takeown /F \"{display}\"` or remove it if empty"
            );
        }
        bail!("{label} must be owned by this user");
    }
    wechat_platform::protect_path(directory, true)?;
    Ok(())
}
fn private_output(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = wechat_platform::private_tempfile_in(parent, ".wx-output-")?;
    temp.as_file().write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .map_err(|_| anyhow::anyhow!("output already exists or cannot be installed"))?;
    wechat_platform::sync_dir(parent)?;
    Ok(())
}
#[tokio::main]
async fn main() {
    let _ = wechat_platform::use_current_user_default_owner();
    let arguments = std::env::args_os().collect::<Vec<_>>();
    let json = arguments.iter().any(|s| s == "--json");
    let cli = match cli_help::command()
        .try_get_matches_from(arguments)
        .and_then(|matches| Cli::from_arg_matches(&matches))
    {
        Ok(cli) => cli,
        Err(error) => {
            if error.exit_code() == 0 {
                let _ = error.print();
                return;
            }
            if json {
                eprintln!(
                    "{}",
                    json!({"error":{"code":"invalid_arguments","message":error.to_string(),"retryable":false}})
                );
            } else {
                let _ = error.print();
            }
            std::process::exit(2);
        }
    };
    let is_serve = matches!(cli.command, Command::Serve { .. });
    if let Err(error) = run(cli).await {
        let mut described = outcome::describe(&error);
        if is_serve && !described.next.iter().any(|step| step == "wx daemon doctor") {
            described.next.push("wx daemon doctor".into());
        }
        if json {
            eprintln!("{}", outcome::json_error(&described));
        } else {
            eprintln!("{}", described.message);
            if let Some(hint) = error
                .chain()
                .find_map(|e| e.downcast_ref::<daemon::HintedError>())
            {
                if let Some(line) = &hint.last_log_error {
                    eprintln!("Last log error: {line}");
                }
            }
            if !described.next.is_empty() {
                eprintln!("\nNext:");
                for step in &described.next {
                    eprintln!("  {step}");
                }
            }
            if let Some(hint) = outcome::human_error_hint(&described) {
                if !described.next.is_empty() {
                    eprintln!();
                }
                eprintln!("{hint}");
            }
        }
        std::process::exit(described.exit);
    }
    std::process::exit(outcome::exit());
}
/// Waits for a signal to stop the daemon, or for the process that started it to exit.
async fn stop_requested(parent: Option<parent_watch::ParentWatch>) {
    // A parent that exits during startup is noticed once the daemon is ready,
    // because the watch keeps reporting the exit.
    async fn orphaned(parent: Option<parent_watch::ParentWatch>) {
        let Some(parent) = parent else {
            return std::future::pending().await;
        };
        while !parent.exited() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal registration");
        tokio::select! { _=tokio::signal::ctrl_c()=>{}, _=term.recv()=>{}, _=orphaned(parent)=>{} }
    }
    #[cfg(windows)]
    tokio::select! { _=tokio::signal::ctrl_c()=>{}, _=orphaned(parent)=>{} }
}

async fn run(cli: Cli) -> Result<()> {
    // Record the parent first, while the process that started serve/session is still running.
    let parent = run_startup::parent_watch(&cli.command)?;
    let output = Output::new(cli.json);
    if run_startup::local_calls(&cli).await? || run_startup::local_command(&cli, output)? {
        return Ok(());
    }
    let env = crate::config::Environment::capture();
    let cwd = std::env::current_dir()?;
    if run_startup::is_host_command(&cli.command) {
        return run_startup::host_command(cli, &env, &cwd, output, parent).await;
    }
    let create_settings = run_startup::creates_settings(&cli.command);
    let mut settings =
        settings::File::load(cli.client_config.as_deref(), &env, &cwd, create_settings)?;
    if let Command::Config {
        command: ConfigCommand::Servers { command },
    } = cli.command
    {
        return run_startup::config_servers(command, settings, &cwd, output);
    }
    if let Command::Profiles { command } = cli.command {
        return run_startup::profiles(
            settings,
            cli.url.as_deref(),
            cli.server_name.as_deref(),
            cli.local_profile.as_deref(),
            command,
            output,
        );
    }
    let plan = run_startup::ClientPlan::resolve(&cli, &settings, &env, &cwd)?;
    if matches!(
        cli.command,
        Command::Config {
            command: ConfigCommand::Client
        }
    ) {
        return output.print(&plan.client);
    }
    let mut session = plan.connect(&cli).await?;
    let selected_account_label =
        run_account::select(&cli, &mut session, &mut settings, &env).await?;
    let chat_list = matches!(
        &cli.command,
        Command::Threads { .. }
            | Command::Chats {
                command: ChatCommand::List { .. } | ChatCommand::Find { .. }
            }
    );
    // `wx stickers send` does not keep a local CLI receipt, so a manual rerun
    // with the same `--idempotency-key` after an already-accepted send can be
    // counted again (documented reuse is after an uncertain response, which
    // exits non-zero and is not counted).
    let mut count_send = matches!(
        &cli.command,
        Command::Stickers {
            command: stickers_cli::StickerCommand::Send(_)
        }
    );
    let attached_login = matches!(
        &cli.command,
        Command::Auth {
            command: AuthCommand::Login { detach: false, .. }
        }
    );
    if let Command::Calls { command } = cli.command {
        return run_commands::calls(session, command, cli.json, parent).await;
    }
    let Some(result) = run_commands::dispatch(
        cli.command,
        &session,
        &mut settings,
        output,
        &mut count_send,
    )
    .await?
    else {
        return Ok(());
    };
    if chat_list {
        output.chats(&result)?;
    } else {
        output.print(&result)?;
        if attached_login && !cli.json && result["state"] == "succeeded" {
            let label = selected_account_label
                .as_deref()
                .or(session.r.account.as_deref())
                .unwrap_or("account");
            eprintln!(
                "\n{}",
                connection::login_next_steps(&result, label, session.target.is_loopback())
            );
        }
    }
    if count_send {
        feedback::maybe_record_send_and_emit_notice(&settings.path, &result, cli.json);
    }
    Ok(())
}
async fn stdin_token() -> Result<String> {
    use std::io::IsTerminal;
    use tokio::io::AsyncReadExt;
    if std::io::stdin().is_terminal() {
        bail!("--token-stdin requires a private pipe");
    }
    let mut bytes = Vec::new();
    let mut input = tokio::io::stdin().take(1027);
    tokio::time::timeout(Duration::from_secs(5), input.read_to_end(&mut bytes))
        .await
        .map_err(|_| failure(2, "invalid_api_token", "API token pipe timed out"))?
        .context("cannot read API token pipe")?;
    let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("invalid API token pipe"))?;
    let token = text.trim();
    if text.len() > 1026
        || !(32..=1024).contains(&token.len())
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        bail!("invalid API token pipe");
    }
    Ok(token.into())
}
async fn serve(
    config: crate::config::ServerConfig,
    token_stdin: bool,
    json: bool,
    parent: Option<parent_watch::ParentWatch>,
) -> Result<()> {
    if let Err(error) = open_files::raise_limit() {
        eprintln!("[wx] could not raise the limit on open files: {error}");
    }
    let supplied = if token_stdin {
        if config.token_explicit {
            bail!("--token-stdin cannot be combined with a configured tokenFile");
        }
        Some(stdin_token().await?)
    } else {
        None
    };
    let token = match supplied {
        Some(token) => token,
        None => wechat_api::provision_token(&config.token_file, !config.token_explicit)?,
    };
    let mut options = wechat_hub::Options::new(&config.data_dir)
        .listen(config.listen)
        .token(token)
        .computer_name(config.computer_name)
        .allow_unsafe_protocol(config.allow_unsafe_protocol);
    if let Some(path) = &config.storage_key_file {
        options = options.storage_key_file(path);
    }
    if let Some(path) = &config.profile_format_key_file {
        let key: [u8; 16] = private_input(path, 16)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid profile format key"))?;
        options = options.profile_format_key(key);
    }
    if let Some(seconds) = config.session_renewal_seconds {
        let interval = (seconds > 0).then(|| std::time::Duration::from_secs(seconds));
        options = options.session_renewal(interval);
    }
    if let Some(address) = config.network_listen {
        let certificate = private_input(config.tls_cert_file.as_deref().unwrap(), 64 * 1024)?;
        let key = private_input(config.tls_key_file.as_deref().unwrap(), 64 * 1024)?;
        options = options.network_listener(address, certificate, key);
    }
    let hub = wechat_hub::start(options).await?;
    let listen = hub.address();
    if json {
        eprintln!(
            "{}",
            json!({"state":"ready","listen":listen.to_string(),"serverId":hub.server_id(),"nativeLogin":true})
        );
    } else {
        eprintln!("Daemon ready on {listen} (server ID {}).", hub.server_id());
    }
    tokio::select! { _=stop_requested(parent)=>{}, _=hub.stopped()=>{} }
    hub.shutdown().await
}

async fn bounded_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    use futures_util::StreamExt;
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        bail!("response exceeds bounded size");
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            bail!("response exceeds bounded size");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
