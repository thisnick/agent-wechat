//! Managed profiles for test fixtures, created once and copied into each test.
//!
//! Creating a managed profile derives a page key for each of its databases
//! from the account's database password, 256,000 PBKDF2 rounds each, so one
//! profile costs over a second. nextest runs every test in its own process,
//! so the key reuse in `wechat-profile` starts empty in each one.
//!
//! [`Core::test_managed_profile`] registers its profile with
//! `ensure_managed_profile_with`, exactly as a new profile is registered, but
//! hands it a step that copies a template instead of creating the home. The
//! first fixture that needs a template for its inputs creates it the real way
//! in a private directory under the system temporary directory, verifies its
//! password and records the password proof an identity check computes. A
//! lock file per template keeps parallel test processes from creating it
//! twice, and an atomic rename publishes it only when complete. Every fixture
//! copies the template's files into its own account, so no state is shared
//! between tests, and keeps the template's proof for that account on its own
//! Core: that Core's first identity check of the copy finds the proof instead
//! of deriving every key again (see `Core::verified_template`). Another
//! Core opened on the same files, as in a restart, runs the full check.
//!
//! Templates are found by a digest of this test executable (its path, size and
//! modification time, so a rebuild never reuses an older layout), then by the
//! account ID and every input of the profile. When no private, owned template
//! directory is available, the fixture creates the profile the real way.
//! Tests of profile creation itself call `ensure_managed_profile`, which
//! always creates the profile.
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, UNIX_EPOCH},
};
use wechat_profile::{KeyFile, OfficialHomeBootstrap, ProfileLocation, SavedLoginProjection};

/// How many test builds keep their templates, the running one included.
const KEPT_BUILDS: usize = 3;

impl Core {
    /// Test accounts that need a managed official profile accepting writes.
    /// The profile is a copy of a template created once per test build and
    /// account ID, so the copies of one template share its database salts and
    /// keys. Tests of creation call `ensure_managed_profile`.
    pub(crate) fn test_managed_profile(
        &self,
        account: &str,
        state: &wechat_protocol::AccountState,
    ) -> Result<()> {
        self.copied_managed_profile(account, state)?;
        Ok(())
    }

    /// `test_managed_profile`, returning `ensure_managed_profile`'s report.
    fn copied_managed_profile(
        &self,
        account: &str,
        state: &wechat_protocol::AccountState,
    ) -> Result<Value> {
        self.configure_profile_format_key(&[9; 16])?;
        self.install_login_state(account, state, None)?;
        let copy = |home: &Path,
                    input: &OfficialHomeBootstrap,
                    password: &[u8],
                    format_key: &[u8],
                    saved_login: &SavedLoginProjection<'_>| {
            self.copy_template(account, home, input, password, format_key, saved_login)
        };
        self.ensure_managed_profile_with(account, state, &copy)
    }

    /// Copy the account's template into the empty `home`, creating the
    /// template the real way first if this build has none yet, and keep its
    /// password proof for this Core's identity checks of the account. Without
    /// a private template directory, create the home the real way.
    fn copy_template(
        &self,
        account: &str,
        home: &Path,
        input: &OfficialHomeBootstrap,
        password: &[u8],
        format_key: &[u8],
        saved_login: &SavedLoginProjection<'_>,
    ) -> Result<(ProfileLocation, KeyFile, Value)> {
        let Some(build) = build_directory() else {
            return super::bootstrap::initialize_managed_home(
                home,
                input,
                password,
                format_key,
                saved_login,
            );
        };
        if fs::read_dir(home)?.next().is_some() {
            bail!("a managed home is copied only into an empty directory");
        }
        // Held shared until the copy is done, so that no other build prunes
        // this build's templates while this process creates or reads one.
        let in_use = lock_file(&build.with_extension("lock"))?;
        in_use.lock_shared()?;
        // Another build may have pruned the directory before this process took
        // the lock.
        wechat_platform::private_dir(build)?;
        let name = template_name(account, input, password, format_key, saved_login);
        let template = build.join(&name);
        if !template.is_dir() {
            let creating = lock_file(&build.join(format!("{name}.lock")))?;
            creating.lock()?;
            if !template.is_dir() {
                let staging = wechat_platform::private_tempdir_in(build, ".template-")?;
                create(staging.path(), input, password, format_key, saved_login)?;
                fs::rename(staging.path(), &template)?;
                staging.keep();
            }
        }
        copy_tree(&template.join("home"), home, 0)?;
        let keys = KeyFile::load(template.join("keys.json"))?;
        let report = serde_json::from_slice(&fs::read(template.join("report.json"))?)?;
        let proof = fs::read_to_string(template.join("proof"))?;
        drop(in_use);
        self.template_proofs
            .lock()
            .map_err(|_| anyhow::anyhow!("template proofs unavailable"))?
            .insert(account.into(), proof);
        let directory = wechat_profile::official_account_directory(&input.username, input.uin)?;
        let location = ProfileLocation::new(home.join("xwechat_files").join(directory))?;
        Ok((location, keys, report))
    }
}

/// This test build's template directory, found once per process, or none
/// when the directories cannot be made private and owned by this user.
fn build_directory() -> Option<&'static Path> {
    static BUILD: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILD.get_or_init(|| find_build_directory().ok()).as_deref()
}

/// The build's directory is named by the test executable's path, size and
/// modification time, so that a rebuild never reuses an older profile layout.
/// Creating it prunes other builds' directories.
fn find_build_directory() -> Result<PathBuf> {
    #[cfg(unix)]
    let root = {
        let user = unsafe { libc::geteuid() };
        std::env::temp_dir().join(format!("wechat-core-test-profiles-{user}"))
    };
    #[cfg(not(unix))]
    let root = std::env::temp_dir().join("wechat-core-test-profiles");
    // Creates the directory with mode 0700, and refuses one that is a link,
    // is owned by another user or is open to others.
    wechat_platform::private_dir(&root)?;
    let executable = std::env::current_exe()?;
    let metadata = fs::metadata(&executable)?;
    let modified = metadata.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
    let mut digest = Sha256::new();
    digest.update(executable.as_os_str().as_encoded_bytes());
    digest.update(metadata.len().to_le_bytes());
    digest.update(modified.to_le_bytes());
    let build = root.join(format!("{:x}", digest.finalize()));
    let created = !build.exists();
    wechat_platform::private_dir(&build)?;
    if created {
        prune(&root, &build)?;
    }
    Ok(build)
}

fn lock_file(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}

/// Remove other builds' template directories that are over a day old or not
/// among the newest [`KEPT_BUILDS`], and lock files left without a directory,
/// each only while no test process holds its lock.
fn prune(root: &Path, current: &Path) -> Result<()> {
    let mut builds = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path == current || path.with_extension("") == current {
            continue;
        }
        if path.is_dir() {
            let modified = fs::metadata(&path).and_then(|m| m.modified());
            builds.push((modified.unwrap_or(UNIX_EPOCH), path));
        } else if path.extension().is_some_and(|e| e == "lock") && !path.with_extension("").exists()
        {
            remove_unused(&path.with_extension(""))?;
        }
    }
    builds.sort_by(|a, b| b.0.cmp(&a.0));
    let day = Duration::from_secs(24 * 60 * 60);
    for (index, (modified, build)) in builds.iter().enumerate() {
        let old = modified.elapsed().is_ok_and(|age| age > day);
        if old || index + 1 >= KEPT_BUILDS {
            remove_unused(build)?;
        }
    }
    Ok(())
}

/// Remove a build's templates and lock file if no test process holds the lock.
fn remove_unused(build: &Path) -> Result<()> {
    let path = build.with_extension("lock");
    let in_use = lock_file(&path)?;
    if in_use.try_lock().is_ok() {
        let _ = fs::remove_dir_all(build);
        let _ = fs::remove_file(&path);
    }
    Ok(())
}

/// Create the profile the real way into `directory` and record what each copy
/// needs: the key file, the creation report and the verified password proof.
fn create(
    directory: &Path,
    input: &OfficialHomeBootstrap,
    password: &[u8],
    format_key: &[u8],
    saved_login: &SavedLoginProjection<'_>,
) -> Result<()> {
    let (location, keys, report) = wechat_profile::initialize_official_home_with_login(
        directory.join("home"),
        input,
        password,
        format_key,
        saved_login,
    )?;
    // The check each copy's first identity check would otherwise repeat.
    wechat_profile::verify_profile_password(&location, &keys, password)?;
    let keys_path = directory.join("keys.json");
    keys.write_new(&keys_path)?;
    fs::write(directory.join("report.json"), serde_json::to_vec(&report)?)?;
    let proof = super::identity::password_proof_stamp(
        password,
        &keys_path,
        &location.root().join("db_storage"),
    )?;
    fs::write(directory.join("proof"), proof)?;
    Ok(())
}

/// A digest of the account ID and every input of the profile, so that two
/// accounts never share one template's salts and keys.
fn template_name(
    account: &str,
    input: &OfficialHomeBootstrap,
    password: &[u8],
    format_key: &[u8],
    saved_login: &SavedLoginProjection<'_>,
) -> String {
    let mut digest = Sha256::new();
    let mut field = |bytes: &[u8]| {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    };
    field(account.as_bytes());
    field(input.username.as_bytes());
    field(&input.uin.to_le_bytes());
    field(&input.device_id);
    for (key, value) in &input.global_values {
        field(key.as_bytes());
        field(value.as_deref().unwrap_or(b"\0absent"));
    }
    field(password);
    field(format_key);
    field(saved_login.auto_auth_key);
    field(saved_login.cookie);
    field(saved_login.key_info);
    field(&saved_login.auto_login_flag.to_le_bytes());
    field(saved_login.pc_account_name.unwrap_or("\0absent").as_bytes());
    field(format!("{:?}", saved_login.local_device_id64).as_bytes());
    format!("{:x}", digest.finalize())
}

/// Copy the files and directories under `from` into the existing `to`,
/// keeping each one's permissions.
fn copy_tree(from: &Path, to: &Path, depth: usize) -> Result<()> {
    if depth > 16 {
        bail!("template profile is too deep");
    }
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            fs::create_dir(&target)?;
            copy_tree(&entry.path(), &target, depth + 1)?;
            fs::set_permissions(&target, entry.metadata()?.permissions())?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        } else {
            bail!("template profile holds an unsupported file");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::sync_projection::encrypted_roundtrip::state;
    use super::*;

    fn files(root: &Path) -> Vec<(String, u64)> {
        fn walk(root: &Path, path: &Path, out: &mut Vec<(String, u64)>) {
            for entry in fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                let metadata = entry.metadata().unwrap();
                let relative = entry.path().strip_prefix(root).unwrap().to_owned();
                if metadata.is_dir() {
                    walk(root, &entry.path(), out);
                } else {
                    out.push((relative.to_string_lossy().into_owned(), metadata.len()));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    fn account(create: bool) -> (tempfile::TempDir, Arc<Core>, Value) {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let report = if create {
            core.configure_profile_format_key(&[9; 16]).unwrap();
            core.install_login_state("one", &state(), None).unwrap();
            core.ensure_managed_profile("one", &state()).unwrap()
        } else {
            core.copied_managed_profile("one", &state()).unwrap()
        };
        (directory, core, report)
    }

    /// A copied profile holds the files a created one does and is registered
    /// with the same report. Its Core's first identity check finds the
    /// template's verified password proof, a check with another password
    /// still fails, and another Core opened on the same files has no proof and
    /// verifies the password itself.
    #[test]
    fn a_copied_profile_matches_a_created_one_and_keeps_its_password_check() {
        let (_created_directory, created, created_report) = account(true);
        let (_copied_directory, copied, copied_report) = account(false);
        assert!(build_directory().is_some());
        assert_eq!(copied_report, created_report);
        let home = |core: &Core| core.store.account("one").unwrap().profile_path;
        assert_eq!(files(&home(&copied)), files(&home(&created)));
        let (location, _) = copied.profile_location_keys("one").unwrap();
        let keys = copied.store.keys_file("one").unwrap().unwrap();
        let stamp = super::super::identity::password_proof_stamp(
            &state().database_password,
            &keys,
            &location.root().join("db_storage"),
        )
        .unwrap();
        assert!(copied.verified_template("one", &stamp));
        assert!(!created.verified_template("one", &stamp));
        copied.check_state_profile("one", &state()).unwrap();
        copied.write_options("one", "check").unwrap();
        let mut other = state();
        other.database_password = vec![43; 32];
        let error = copied.check_state_profile("one", &other).unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<wechat_profile::ProfileError>(),
                Some(wechat_profile::ProfileError::KeyMismatch(_))
            ),
            "{error:#}"
        );
        let store = copied.store.clone();
        drop(copied);
        let restarted = Core::new(store, None).unwrap();
        assert!(!restarted.verified_template("one", &stamp));
        restarted.check_state_profile("one", &state()).unwrap();
    }

    /// Two accounts with the same login never copy the same template.
    #[test]
    fn each_account_has_its_own_template() {
        let state = state();
        let saved_login = SavedLoginProjection {
            auto_auth_key: &state.auto_auth_key,
            cookie: &state.cookie,
            key_info: &state.key_info,
            auto_login_flag: 3,
            pc_account_name: None,
            local_device_id64: None,
        };
        let input = OfficialHomeBootstrap {
            username: state.own_username.clone(),
            uin: state.uin,
            device_id: state.device.device_id.clone(),
            global_values: vec![],
        };
        let name = |account| {
            template_name(
                account,
                &input,
                &state.database_password,
                &[9; 16],
                &saved_login,
            )
        };
        assert_eq!(name("one"), name("one"));
        assert_ne!(name("one"), name("two"));
    }
}
