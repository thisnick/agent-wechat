//! `wx store`: work on the local store while no daemon runs.
use super::*;

#[derive(Subcommand)]
pub(crate) enum StoreCommand {
    /// List accounts in the local daemon store.
    List,
    /// Create an offline account slot.
    Create {
        /// ID for the new offline account slot.
        id: String,
    },
    /// Attach a supported stopped official profile in place.
    Attach {
        /// Stopped official profile home or account folder to use in place.
        #[arg(long)]
        path: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        source_stopped: bool,
    },
    /// Copy a supported stopped profile into the local store.
    Import {
        /// Stopped official profile home or account folder to copy into the store.
        #[arg(long)]
        source: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        source_stopped: bool,
    },
    /// Copy an owned stopped profile to a new destination.
    Export {
        /// New folder to copy the profile into; its parent must exist but it must not.
        #[arg(long)]
        destination: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        source_stopped: bool,
        /// Copy even when saved changes have not reached the official files; gaps are reported.
        #[arg(long)]
        allow_incomplete: bool,
    },
    /// Show the selected account's sidecar size, largest record families and the unfinished work retention keeps whole.
    Usage,
    /// Register a verified key file for the selected account.
    BindKeys {
        /// Private key file for this profile, such as one from wx profiles keys export.
        #[arg(long)]
        keys_file: PathBuf,
    },
    /// Derive profile keys from an authorized password file.
    DeriveKeys {
        /// Stopped account folder, the one containing db_storage, to derive keys for.
        #[arg(long)]
        profile: PathBuf,
        /// Private file holding the account password as exactly 32 raw bytes.
        #[arg(long)]
        password_file: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        source_stopped: bool,
    },
    /// Restore saved credentials from an authorized local file.
    RestoreCredentials {
        /// Private file with the saved login state to restore.
        #[arg(long)]
        file: PathBuf,
        /// Private file with the raw sync cursor to restore along with the login state.
        #[arg(long)]
        cursor_file: Option<PathBuf>,
    },
    /// Enable supported official-profile writes for a stopped client.
    EnableWrites {
        /// WeChat username of the account; it must match the logged-in account.
        #[arg(long)]
        own_username: String,
        /// Official profile's MMKV identity store file, inside the selected profile.
        #[arg(long)]
        mmkv_store: PathBuf,
        /// Private file holding the 16-byte MMKV format key.
        #[arg(long)]
        format_key_file: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        official_client_stopped: bool,
    },
    /// Bind an account to supported stopped profile identity files.
    BindIdentity {
        /// Official profile's MMKV identity store file, inside the selected profile.
        #[arg(long)]
        mmkv_store: PathBuf,
        /// Private file holding the 16-byte MMKV format key.
        #[arg(long)]
        format_key_file: PathBuf,
        /// Confirm the official client is stopped; wx cannot check this for you.
        #[arg(long, required = true)]
        official_client_stopped: bool,
    },
    /// Inspect the selected account's official database schemas.
    Schema,
    /// Replay saved local profile writes without sending or downloading.
    RecoverProjection,
}

pub(crate) fn offline(
    config: crate::config::ServerConfig,
    account: String,
    command: StoreCommand,
    output: Output,
) -> Result<()> {
    match &command {
        StoreCommand::Attach { path, .. } => {
            wechat_store::validate_source_placement(&config.data_dir, path)?
        }
        StoreCommand::Import { source, .. } => {
            wechat_store::validate_source_placement(&config.data_dir, source)?
        }
        _ => {}
    }
    if account.is_empty() && !matches!(&command, StoreCommand::List | StoreCommand::Create { .. }) {
        bail!("--account is required");
    }
    let initialize = matches!(
        &command,
        StoreCommand::Attach { .. } | StoreCommand::Import { .. } | StoreCommand::Create { .. }
    );
    let store = Arc::new(if initialize {
        wechat_store::Store::open(&config.data_dir)?
    } else {
        wechat_store::Store::open_existing(&config.data_dir)?
    });
    let account = if !account.is_empty() && !initialize {
        store.resolve_account(&account)?
    } else {
        account
    };
    match command {
        StoreCommand::List => output.print(&store.accounts()?),
        StoreCommand::Create { id } => output.print(&store.create_account(&id)?),
        StoreCommand::Attach {
            path,
            source_stopped,
        } => output.print(&store.attach(&account, &path, source_stopped)?),
        StoreCommand::Import {
            source,
            source_stopped,
        } => output.print(&store.import(&account, &source, source_stopped)?),
        StoreCommand::Export {
            destination,
            source_stopped,
            allow_incomplete,
        } => {
            let projection = profile_export::ProjectionState::read(&store, &account)?;
            projection.require_copy_permission(allow_incomplete)?;
            let manifest = store.export(
                &account,
                &destination,
                source_stopped,
                profile_export::require_finished_rewrites,
            )?;
            output.print(&projection.receipt(manifest.entries.len())?)
        }
        StoreCommand::Usage => output.print(&store.storage_usage(&account)?),
        StoreCommand::BindKeys { keys_file } => {
            wechat_profile::KeyFile::load(&keys_file)?;
            store.set_keys_file(&account, &keys_file)?;
            output.print(&json!({"state":"bound"}))
        }
        StoreCommand::DeriveKeys {
            profile,
            password_file,
            source_stopped: _,
        } => {
            let input = private_input(&password_file, 32)?;
            let password: [u8; 32] = input
                .try_into()
                .map_err(|_| anyhow::anyhow!("password file must contain exactly 32 raw bytes"))?;
            let _lease = wechat_store::profile_lease(&profile)?;
            let location = wechat_profile::ProfileLocation::new(profile)?;
            let keys = wechat_profile::keys_from_password(
                location,
                &password,
                wechat_profile::ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )?;
            let path = config
                .data_dir
                .join("accounts")
                .join(&account)
                .join("agent/profile-keys.json");
            keys.write_new(&path)?;
            store.set_keys_file(&account, &path)?;
            output.print(&json!({"state":"derived","keysFile":path}))
        }
        StoreCommand::RestoreCredentials { file, cursor_file } => {
            let core = Core::new(store, config.storage_key_file.as_deref())?;
            core.restore_credentials(&account, &private_input(&file, 1024 * 1024)?)?;
            if let Some(cursor_file) = cursor_file {
                core.restore_cursor(&account, &private_input(&cursor_file, 65536)?)?;
            }
            output.print(
                &json!({"state":"restored","authentication":"saved_unvalidated","connection":"disconnected"}),
            )
        }
        StoreCommand::EnableWrites {
            own_username,
            mmkv_store,
            format_key_file,
            official_client_stopped: _,
        } => {
            let core = Core::new(store, config.storage_key_file.as_deref())?;
            core.enable_profile_writes(
                &account,
                &own_username,
                &mmkv_store,
                &private_input(&format_key_file, 16)?,
            )?;
            output.print(&json!({"state":"enabled","coverage":"verified_existing_schema_families"}))
        }
        StoreCommand::BindIdentity {
            mmkv_store,
            format_key_file,
            official_client_stopped: _,
        } => {
            let core = Core::new(store, config.storage_key_file.as_deref())?;
            core.bind_profile_identity(
                &account,
                &mmkv_store,
                &private_input(&format_key_file, 16)?,
            )?;
            output.print(&json!({"state":"identity_bound","officialWritesEnabled":false}))
        }
        StoreCommand::RecoverProjection => {
            let core = Core::new(store, config.storage_key_file.as_deref())?;
            output.print(&core.recover_projection(&account)?)
        }
        StoreCommand::Schema => {
            let core = Core::new(store, config.storage_key_file.as_deref())?;
            output.print(&core.profile_schema(&account)?)
        }
    }
}
