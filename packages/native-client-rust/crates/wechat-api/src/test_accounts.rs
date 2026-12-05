//! Account `one` as route tests need it: an official profile, the identity
//! bound to it and saved credentials, set up through the calls `wx` uses to
//! restore an account without a network login.
use base64::{engine::general_purpose::STANDARD, Engine};
use wechat_core::Core;

/// The key file binds the profile to its directory name, `profile` for an
/// account the daemon created, and the bound identity must name the same user.
const OWN_USERNAME: &str = "profile";
const DEVICE_ID: &[u8; 16] = b"A0123456789abcde";
const FORMAT_KEY: [u8; 16] = [9; 16];

/// Initialize account `one`'s empty official profile and register its keys.
pub(crate) fn profile(core: &Core) -> (wechat_profile::ProfileLocation, wechat_profile::KeyFile) {
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
    (location, keys)
}

/// Bind the identity of account `one`'s existing profile and restore saved
/// credentials for it. The account is then signed in, though not connected.
pub(crate) fn sign_in(core: &Core) {
    let string = |value: &[u8]| Some(wechat_profile::mmkv_string_value(value).unwrap().to_vec());
    let empty = wechat_profile::create_mmkv_v4(&FORMAT_KEY, [3; 16], 4096).unwrap();
    let staged = wechat_profile::stage_mmkv_values(
        empty.data(),
        empty.metadata(),
        &FORMAT_KEY,
        &[
            ("mmkv_key_user_name".into(), string(OWN_USERNAME.as_bytes())),
            ("mmkv_key_latest_login_uin".into(), Some(vec![1])),
            ("key_wechat_device_id".into(), string(DEVICE_ID)),
        ],
    )
    .unwrap();
    let account = core.store.account("one").unwrap();
    let identity = account.profile_path.join("identity");
    std::fs::write(&identity, staged.data()).unwrap();
    std::fs::write(identity.with_extension("crc"), staged.metadata()).unwrap();
    core.bind_profile_identity("one", &identity, &FORMAT_KEY)
        .unwrap();
    // The baseline credential file an operator gives `wx` to restore.
    let credentials = serde_json::json!({
        "schema": 1,
        "uin": 1,
        "ownUsername": OWN_USERNAME,
        "deviceId": STANDARD.encode(DEVICE_ID),
        "deviceType": "UnifiedPCLinux x86_64",
        "clientVersion": -227271398,
        "sessionKey": STANDARD.encode([1u8; 16]),
    });
    let credentials = serde_json::to_vec(&credentials).unwrap();
    core.restore_credentials("one", &credentials).unwrap();
}
