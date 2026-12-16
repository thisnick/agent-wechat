use clap::Subcommand;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(crate) enum AccountCommand {
    /// Save the current account's large avatar to a new private file (admin).
    Avatar {
        /// New backup file. Existing files are never overwritten.
        #[arg(long)]
        output: PathBuf,
    },
    /// Prepare a private JPEG locally for inspection, without changing an account.
    PrepareAvatar {
        file: PathBuf,
        #[arg(long)]
        output: PathBuf,
        /// For non-square inputs choose pad, center, top, bottom, left, right or X,Y,SIZE.
        #[arg(long)]
        fit: Option<String>,
        #[arg(long, default_value_t = 2560)]
        edge: u32,
        #[arg(long, default_value_t = 8192)]
        max_kib: u32,
    },
    /// Update the signed-in account's profile picture (admin).
    SetAvatar {
        /// Private input file. Eligible square JPEGs and still PNGs include original metadata.
        file: PathBuf,
        /// For non-square inputs choose pad, center, top, bottom, left, right or X,Y,SIZE.
        #[arg(long)]
        fit: Option<String>,
        /// Reduce upload time by fitting a JPEG within 256 KiB.
        #[arg(long)]
        fast: bool,
        /// Repeat the selected account ID to confirm a real profile change.
        #[arg(long)]
        confirm: String,
    },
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
