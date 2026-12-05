//! One identity check reads each store record once, and nothing is kept
//! between checks (#979): a change made between two checks is seen by the
//! second.
use super::super::sync_projection::encrypted_roundtrip::state;
use super::*;

/// A signed-in account with a managed profile and profile writes enabled.
fn signed_in() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (directory, core)
}

/// Saves `state` as the account's login without checking it, as a write
/// from elsewhere between two checks would.
fn put_unchecked(core: &Core, state: &AccountState) {
    let plain = serde_json::to_vec(state).unwrap();
    let sealed = core.vault.seal("one", "account-state", &plain).unwrap();
    core.store
        .put_runtime("one", "account-state", &sealed)
        .unwrap();
}

/// The error code of each check that reads the saved login: the account
/// state, and the profile write options, which also compare the profile's
/// identity with it.
fn check_errors(core: &Core) -> [String; 2] {
    [
        core.account_state("one").unwrap_err().to_string(),
        core.write_options("one", "check").unwrap_err().to_string(),
    ]
}

#[test]
fn each_check_reads_the_saved_login_again() {
    let (_directory, core) = signed_in();
    assert_eq!(core.account_state("one").unwrap().cookie, state().cookie);
    core.write_options("one", "check").unwrap();
    let mut changed = state();
    changed.cookie = vec![9; 15];
    core.save_state("one", &changed).unwrap();
    assert_eq!(core.account_state("one").unwrap().cookie, vec![9; 15]);
    core.write_options("one", "check").unwrap();
    // A login for another device, another account or another database
    // password, saved between two checks, fails the second.
    let mut device = state();
    device.device.device_id[1] ^= 1;
    put_unchecked(&core, &device);
    let device_mismatch = codes::ACCOUNT_DEVICE_MISMATCH.to_string();
    assert_eq!(
        check_errors(&core),
        [device_mismatch.clone(), device_mismatch]
    );
    let mut account = state();
    account.uin = 8;
    put_unchecked(&core, &account);
    let identity_mismatch = codes::ACCOUNT_IDENTITY_MISMATCH.to_string();
    assert_eq!(
        check_errors(&core),
        [identity_mismatch.clone(), identity_mismatch]
    );
    let mut password = state();
    password.database_password = vec![8; 32];
    put_unchecked(&core, &password);
    let password_mismatch = "account_database_password_mismatch".to_string();
    assert_eq!(
        check_errors(&core),
        [password_mismatch.clone(), password_mismatch]
    );
    // Back to the accepted login, both checks pass again.
    put_unchecked(&core, &changed);
    assert_eq!(core.account_state("one").unwrap().cookie, vec![9; 15]);
    core.write_options("one", "check").unwrap();
}

#[test]
fn each_check_reads_the_key_file_again() {
    let (_directory, core) = signed_in();
    core.account_state("one").unwrap();
    let path = core.store.keys_file("one").unwrap().unwrap();
    let mut keys = wechat_profile::KeyFile::load(&path).unwrap();
    keys.account_binding = "another_account".into();
    // Beside the account's own key file, in a directory only its owner reads.
    let other = path.with_file_name("other-keys.json");
    keys.write_new(&other).unwrap();
    core.store.set_keys_file("one", &other).unwrap();
    // The profile's identity no longer matches the account the keys are for.
    let identity_mismatch = codes::ACCOUNT_IDENTITY_MISMATCH.to_string();
    assert_eq!(
        check_errors(&core),
        [identity_mismatch.clone(), identity_mismatch]
    );
    core.store.set_keys_file("one", &path).unwrap();
    core.account_state("one").unwrap();
    core.write_options("one", "check").unwrap();
}
