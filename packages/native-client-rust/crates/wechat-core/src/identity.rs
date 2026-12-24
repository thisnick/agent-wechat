//! An existing operating profile determines the permitted native account.
use super::*;
use crate::profile::ProfileRecords;
use std::{io::Read, path::Path};
use wechat_error::codes;

// Keep the typed cause: only a failed key proof is a password mismatch. A
// snapshot, filesystem, engine or schema error must not be reported as one.
pub(super) fn password_admission_error(error: wechat_profile::ProfileError) -> anyhow::Error {
    use wechat_profile::ProfileError;
    let code = match &error {
        ProfileError::KeyMismatch(_) => "account_database_password_mismatch",
        ProfileError::KeyUnavailable(_) | ProfileError::KeysMissing => "profile_keys_unavailable",
        ProfileError::DatabaseOpen(_) | ProfileError::Database => "profile_database_unavailable",
        ProfileError::SourceChanged => "profile_changed_during_login",
        ProfileError::ResourceLimit => "profile_resource_limit",
        ProfileError::SqlcipherUnavailable => "profile_cipher_unavailable",
        ProfileError::Io(_) => "profile_io_failed",
        _ => "profile_unavailable",
    };
    anyhow::Error::new(error).context(code)
}

/// What a caller already read in the same check, so `check_state_profile_with`
/// doesn't read it again.
#[derive(Default, Clone, Copy)]
pub(super) struct AlreadyRead<'a> {
    pub(super) records: Option<&'a ProfileRecords>,
    /// The sealed `account-state` the checked state was opened from.
    pub(super) stored_state: Option<&'a [u8]>,
    /// An identity read through this binding.
    pub(super) identity: Option<(&'a IdentityBinding, &'a wechat_profile::ProfileIdentity)>,
}

fn same_binding(a: &IdentityBinding, b: &IdentityBinding) -> bool {
    a.relative == b.relative && a.format_key == b.format_key
}

impl Core {
    /// Opens a sealed `account-state` read from the store.
    fn open_account_state(&self, account: &str, sealed: &[u8]) -> Result<AccountState> {
        let plain = self.vault.open_record(account, "account-state", sealed)?;
        let state: AccountState = serde_json::from_slice(&plain)
            .map_err(|_| anyhow::anyhow!("invalid protected account state"))?;
        self.upstream.validate_state(&state)?;
        Ok(state)
    }
    /// The sealed saved login.
    fn sealed_account_state(&self, account: &str) -> Result<Vec<u8>> {
        let sealed = self.store.runtime(account, "account-state")?;
        sealed.context(codes::AUTH_REQUIRED)
    }
    pub(super) fn state_unfenced(&self, account: &str) -> Result<AccountState> {
        self.open_account_state(account, &self.sealed_account_state(account)?)
    }
    /// The saved login, checked against the profile. The check reuses the
    /// sealed state read here instead of reading it again.
    pub(super) fn checked_saved_state(&self, account: &str) -> Result<AccountState> {
        let sealed = self.sealed_account_state(account)?;
        let state = self.open_account_state(account, &sealed)?;
        let already = AlreadyRead {
            stored_state: Some(&sealed),
            ..AlreadyRead::default()
        };
        self.check_state_profile_with(account, &state, already)?;
        Ok(state)
    }
    pub fn account_state(&self, account: &str) -> Result<AccountState> {
        if self.store.runtime(account, "logged-out")?.is_some() {
            bail!(codes::AUTH_REQUIRED);
        }
        if let Some(state) = self.native_account_snapshot(account)? {
            self.check_state_profile(account, &state)?;
            return Ok(state);
        }
        self.checked_saved_state(account)
    }
    pub(super) fn verify_profile_identity(
        &self,
        account: &str,
        binding: &IdentityBinding,
    ) -> Result<()> {
        let records = self.profile_records(account)?;
        let identity = Self::read_identity_with(&records, binding)?;
        // As before, a missing or unreadable saved login skips the comparison.
        let Some(sealed) = self.store.runtime(account, "account-state").ok().flatten() else {
            return Ok(());
        };
        let Ok(state) = self.open_account_state(account, &sealed) else {
            return Ok(());
        };
        if identity.username != state.own_username || identity.uin != state.uin {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let already = AlreadyRead {
            records: Some(&records),
            stored_state: Some(&sealed),
            identity: Some((binding, &identity)),
        };
        self.check_state_profile_with(account, &state, already)
    }
    /// What a write to the account's profile needs. Refused once the account
    /// signed out: the sign-out answers when no write is running, and the
    /// profile may then go to another program. What WeChat already accepted
    /// stays recorded and is saved after the next sign-in.
    pub(crate) fn write_options(
        &self,
        account: &str,
        intent: &str,
    ) -> Result<wechat_profile::WriteOptions> {
        let binding = self
            .store
            .runtime_while_signed_in(account, "profile-write-binding")?;
        self.write_options_with(account, intent, binding)
    }
    /// [`Self::write_options`] also for a signed-out account. Only for the
    /// recovery a user asks for, which finishes a half-written file.
    pub(crate) fn repair_options(
        &self,
        account: &str,
        intent: &str,
    ) -> Result<wechat_profile::WriteOptions> {
        let binding = self.store.runtime(account, "profile-write-binding")?;
        self.write_options_with(account, intent, binding)
    }
    fn write_options_with(
        &self,
        account: &str,
        intent: &str,
        encrypted: Option<Vec<u8>>,
    ) -> Result<wechat_profile::WriteOptions> {
        let encrypted = encrypted.context(codes::PROFILE_WRITES_NOT_ENABLED)?;
        let binding: IdentityBinding = serde_json::from_slice(&self.vault.open_record(
            account,
            "profile-write-binding",
            &encrypted,
        )?)?;
        self.verify_profile_identity(account, &binding)?;
        Ok(wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: intent.into(),
        })
    }
    /// Local history keeps its account identity after network logout or forgetting.
    pub(crate) fn profile_identity(
        &self,
        account: &str,
    ) -> Result<wechat_profile::ProfileIdentity> {
        let binding = self
            .identity_binding(account)?
            .context(codes::PROFILE_IDENTITY_UNAVAILABLE)?;
        self.read_bound_identity(account, &binding)
    }
    pub(crate) fn profile_username(&self, account: &str) -> Result<Option<String>> {
        if let Some(binding) = self.identity_binding(account)? {
            return Ok(Some(self.read_bound_identity(account, &binding)?.username));
        }
        Ok(self
            .state_unfenced(account)
            .ok()
            .map(|state| state.own_username.clone()))
    }
    pub(super) fn populated_profile(&self, account: &str) -> Result<bool> {
        Ok(
            std::fs::read_dir(self.store.account(account)?.profile_path)?
                .next()
                .transpose()?
                .is_some(),
        )
    }
    pub(super) fn identity_binding(&self, account: &str) -> Result<Option<IdentityBinding>> {
        for purpose in ["profile-identity-binding", "profile-write-binding"] {
            if let Some(encrypted) = self.store.runtime(account, purpose)? {
                return Ok(Some(serde_json::from_slice(
                    &self.vault.open_record(account, purpose, &encrypted)?,
                )?));
            }
        }
        Ok(None)
    }
    pub(super) fn read_bound_identity(
        &self,
        account: &str,
        binding: &IdentityBinding,
    ) -> Result<wechat_profile::ProfileIdentity> {
        Self::read_identity_with(&self.profile_records(account)?, binding)
    }
    pub(super) fn read_identity_with(
        records: &ProfileRecords,
        binding: &IdentityBinding,
    ) -> Result<wechat_profile::ProfileIdentity> {
        let root = &records.root;
        let path = root.join(&binding.relative);
        if Path::new(&binding.relative).is_absolute() || std::fs::canonicalize(&path)? != path {
            bail!("invalid profile identity path");
        }
        let read = |p: &Path, max: u64| -> Result<Vec<u8>> {
            if !p.starts_with(root) || std::fs::canonicalize(p)? != p {
                bail!("invalid profile identity path");
            }
            let f = wechat_platform::OpenOptions::new()
                .read(true)
                .custom_flags(wechat_platform::NOFOLLOW)
                .open(p)?;
            if !f.metadata()?.is_file() || f.metadata()?.len() > max {
                bail!("invalid profile identity file");
            }
            let mut bytes = Vec::new();
            f.take(max + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > max {
                bail!("invalid profile identity file");
            }
            Ok(bytes)
        };
        let metadata = path.with_file_name(format!(
            "{}.crc",
            path.file_name()
                .context("invalid identity filename")?
                .to_string_lossy()
        ));
        let identity = wechat_profile::read_mmkv_identity(
            &read(&path, 4 * 1024 * 1024 + 4)?,
            &read(&metadata, 4096)?,
            &binding.format_key,
        )?;
        // The directory alone is never identity proof. It must agree with the
        // independently decoded MMKV account, and later the authenticated keys.
        if let Some(keys) = &records.keys {
            let keys = wechat_profile::KeyFile::load(keys)?;
            let expected =
                wechat_profile::official_account_directory(&identity.username, identity.uin)?;
            if keys.account_binding != expected && keys.account_binding != identity.username {
                bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
            }
        }
        Ok(identity)
    }
    pub fn bind_profile_identity(
        &self,
        account: &str,
        mmkv_store: &Path,
        format_key: &[u8],
    ) -> Result<()> {
        if format_key.len() != 16 {
            bail!("invalid profile format key");
        }
        let root = self.store.account(account)?.profile_path;
        let path = std::fs::canonicalize(mmkv_store)?;
        let relative = path
            .strip_prefix(&root)
            .context("identity source must be inside the selected official profile")?
            .to_str()
            .context("identity path must be UTF-8")?;
        let binding = IdentityBinding {
            relative: relative.into(),
            format_key: format_key.to_vec(),
        };
        let identity = self.read_bound_identity(account, &binding)?;
        if let Ok(state) = self.state_unfenced(account) {
            if identity.username != state.own_username || identity.uin != state.uin {
                bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
            }
        }
        self.store.put_runtime(
            account,
            "profile-identity-binding",
            &self.vault.seal(
                account,
                "profile-identity-binding",
                &serde_json::to_vec(&binding)?,
            )?,
        )?;
        self.hydrate_bound_image_key(account, &identity)?;
        self.password_proofs
            .lock()
            .map_err(|_| anyhow::anyhow!("identity proof unavailable"))?
            .remove(account);
        Ok(())
    }
    pub(super) fn hydrate_bound_image_key(
        &self,
        account: &str,
        identity: &wechat_profile::ProfileIdentity,
    ) -> Result<()> {
        let Some(path) = self.store.keys_file(account)? else {
            return Ok(());
        };
        let mut keys = wechat_profile::KeyFile::load(path)?;
        if keys.image_dat.is_none() {
            keys.image_dat = Some(wechat_profile::ImageDatKey::derive(
                identity.uin,
                &identity.username,
            )?);
            let target = self
                .store
                .root
                .join("accounts")
                .join(account)
                .join("agent")
                .join(format!(
                    "profile-keys-derived-{}.json",
                    uuid::Uuid::new_v4()
                ));
            keys.write_new(&target)?;
            self.store.set_keys_file(account, &target)?;
        }
        Ok(())
    }
    pub(super) fn require_profile_identity(&self, account: &str) -> Result<()> {
        match self.identity_binding(account)? {
            Some(binding) => {
                self.read_bound_identity(account, &binding)?;
                Ok(())
            }
            None if !self.populated_profile(account)? => Ok(()),
            None => bail!(codes::PROFILE_IDENTITY_UNAVAILABLE),
        }
    }
    pub(super) fn check_state_profile(&self, account: &str, state: &AccountState) -> Result<()> {
        self.check_state_profile_with(account, state, AlreadyRead::default())
    }
    /// Checks `state` against the profile, reading each store record once
    /// and not again what `already` holds.
    pub(super) fn check_state_profile_with(
        &self,
        account: &str,
        state: &AccountState,
        already: AlreadyRead<'_>,
    ) -> Result<()> {
        let Some(binding) = self.identity_binding(account)? else {
            if self.populated_profile(account)? {
                bail!(codes::PROFILE_IDENTITY_UNAVAILABLE);
            }
            return Ok(());
        };
        let read_records;
        let records = match already.records {
            Some(records) => records,
            None => {
                read_records = self.profile_records(account)?;
                &read_records
            }
        };
        let read_identity;
        let identity = match already.identity {
            Some((read_with, identity)) if same_binding(read_with, &binding) => identity,
            _ => {
                read_identity = Self::read_identity_with(records, &binding)?;
                &read_identity
            }
        };
        if identity.username != state.own_username || identity.uin != state.uin {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        if identity.request_device_id()? != state.device.device_id {
            bail!(codes::ACCOUNT_DEVICE_MISMATCH);
        }
        if !state.database_password.is_empty() {
            let read_state;
            let stored = match already.stored_state {
                Some(stored) => Some(stored),
                None => {
                    read_state = self.store.runtime(account, "account-state")?;
                    read_state.as_deref()
                }
            };
            // A stock-client handoff may add empty subsystem/ordinal databases.
            // Extend only an already accepted matching password generation; an
            // imported, unvalidated credential does not authorize cache repair.
            let mut saved_keys = false;
            if let Some(cipher) = stored {
                let accepted = format!("{:x}", Sha256::digest(cipher));
                if self
                    .store
                    .runtime(account, "saved-login-accepted-state-generation")?
                    .as_deref()
                    == Some(accepted.as_bytes())
                {
                    let known = self.open_account_state(account, cipher)?;
                    if known.uin == state.uin
                        && known.own_username == state.own_username
                        && known.device.device_id == state.device.device_id
                        && known.database_password == state.database_password
                    {
                        saved_keys =
                            self.prepare_selected_profile_keys(account, state, identity, records)?;
                    }
                }
            }
            // Preparing the keys may have saved a new key file.
            let reread_records;
            let records = if saved_keys {
                reread_records = self.profile_records(account)?;
                &reread_records
            } else {
                records
            };
            let (location, keys) = Self::profile_location_with(records)?;
            let key_path = records.keys.as_ref().context(codes::PROFILE_KEYS_MISSING)?;
            let stamp = password_proof_stamp(
                &state.database_password,
                key_path,
                &location.root().join("db_storage"),
            )?;
            if self
                .password_proofs
                .lock()
                .map_err(|_| anyhow::anyhow!("identity proof unavailable"))?
                .get(account)
                != Some(&stamp)
            {
                if !self.verified_template(account, &stamp) {
                    wechat_profile::verify_profile_password(
                        &location,
                        &keys,
                        &state.database_password,
                    )
                    .map_err(password_admission_error)?;
                }
                self.password_proofs
                    .lock()
                    .map_err(|_| anyhow::anyhow!("identity proof unavailable"))?
                    .insert(account.into(), stamp);
            }
        }
        Ok(())
    }
    /// True when `stamp` is the password proof of the template profile a test
    /// fixture copied into `account` on this Core: the template was verified
    /// when it was created (see `test_profile_template`). Another Core opened
    /// on the same files has no such proof. Always false outside tests.
    pub(super) fn verified_template(&self, account: &str, stamp: &str) -> bool {
        #[cfg(test)]
        {
            self.template_proofs
                .lock()
                .is_ok_and(|proofs| proofs.get(account).is_some_and(|proof| proof == stamp))
        }
        #[cfg(not(test))]
        {
            let _ = (account, stamp);
            false
        }
    }
}

/// What one password check covers: the database password, the bytes of the
/// key file at `key_path`, and the path and 16-byte header (the salt) of each
/// database under `storage`. A later identity check that computes the same
/// stamp does not verify the password again.
pub(super) fn password_proof_stamp(
    password: &[u8],
    key_path: &Path,
    storage: &Path,
) -> Result<String> {
    let mut stamp = Sha256::new();
    stamp.update(password);
    let mut key_file = std::fs::File::open(key_path)?;
    let mut encoded = Vec::new();
    key_file
        .by_ref()
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut encoded)?;
    if encoded.len() > 4 * 1024 * 1024 {
        bail!("invalid keys file");
    }
    stamp.update(&encoded);
    use zeroize::Zeroize;
    encoded.zeroize();
    let mut actual = Vec::new();
    database_files(storage, storage, &mut actual, 0)?;
    actual.sort();
    for relative in &actual {
        let path = storage.join(relative);
        if std::fs::canonicalize(&path)? != path {
            bail!("invalid database path");
        }
        let mut header = [0; 16];
        std::fs::File::open(path)?.read_exact(&mut header)?;
        stamp.update(relative.as_bytes());
        stamp.update(header);
    }
    Ok(format!("{:x}", stamp.finalize()))
}

pub(super) fn database_files(
    root: &Path,
    path: &Path,
    output: &mut Vec<String>,
    depth: usize,
) -> Result<()> {
    if depth > 16 || output.len() > 4096 {
        bail!("invalid database inventory");
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_symlink() {
            bail!("invalid database path");
        }
        if kind.is_dir() {
            database_files(root, &path, output, depth + 1)?;
        } else if kind.is_file() && path.extension().is_some_and(|v| v == "db") {
            output.push(
                path.strip_prefix(root)?
                    .to_str()
                    .context("invalid database path")?
                    .to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
