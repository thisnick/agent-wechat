use super::*;
use crate::own_profile_types::{md5_hex, OwnProfileGender};
use wechat_protocol::own_profile::{
    OwnMomentsProfile, OwnProfile, OwnProfileGender as ProtoGender, MOD_USER_INFO_BIT_ALIAS,
    MOD_USER_INFO_BIT_NICKNAME, MOD_USER_INFO_BIT_PERSON_CARD,
};
use wechat_protocol::protobuf as p;

fn test_state() -> AccountState {
    let mut state = crate::runtime::sync_projection::encrypted_roundtrip::state();
    state.own_username = "wxid_self".into();
    state
}

fn test_png() -> [u8; 69] {
    [
        0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde, 0, 0, 0, 12, b'I', b'D', b'A',
        b'T', 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0, 0, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d,
        0xb0, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ]
}

fn sk_string(value: &str) -> Vec<u8> {
    p::bytes(1, value.as_bytes())
}

fn setup_core() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &test_state()).unwrap();
    (temp, store, core)
}

fn seed_hydrated_profile(core: &Core) {
    let mut moments = OwnMomentsProfile::default();
    moments.sns_flag = 1;
    moments.sns_bg_img_id = "https://cover.example/1".into();
    moments.sns_bg_object_id = 1001;
    let mut profile = OwnProfile::default();
    profile.username = "wxid_self".into();
    profile.nickname = "Original Name".into();
    profile.alias = "orig_alias".into();
    profile.gender = ProtoGender::Male;
    profile.country = "US".into();
    profile.province = "California".into();
    profile.city = "San Francisco".into();
    profile.signature = "Initial bio".into();
    profile.personal_card = 1;
    profile.big_head_img_url = "https://wx.qlogo.cn/old/0".into();
    profile.small_head_img_url = "https://wx.qlogo.cn/old/132".into();
    profile.pat_suffix = "hat".into();
    profile.pat_suffix_version = 2;
    profile.moments = moments;
    core.project_own_profile("one", &profile, None, Some(42))
        .unwrap();
}

fn contact_updated_count(store: &Store) -> usize {
    store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "contact.updated")
        .count()
}

#[test]
fn mod_user_info_command_applies_bitflag_gated_fields_and_preserves_others() {
    let (_temp, store, core) = setup_core();
    seed_hydrated_profile(&core);
    let baseline_events = contact_updated_count(&store);

    // 1) BitFlag = 0x02 (NickName only): updates nickname, ignores un-gated sex/signature/alias.
    let nick_payload = p::message(&[
        p::uint(1, u64::from(MOD_USER_INFO_BIT_NICKNAME)),
        p::bytes(2, &sk_string("wxid_self")),
        p::bytes(3, &sk_string("Phone Name")),
        p::uint(10, 2),
        p::bytes(13, b"ignored bio"),
        p::bytes(27, b"ignored_alias"),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: nick_payload.clone(),
        },
        "projected:own:1",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.nickname, "Phone Name");
    assert_eq!(view.alias.as_deref(), Some("orig_alias"));
    assert_eq!(view.gender, OwnProfileGender::Male);
    assert_eq!(view.signature, "Initial bio");
    assert_eq!(view.region.country, "US");
    assert_eq!(view.pat_suffix, "hat");
    assert_eq!(contact_updated_count(&store), baseline_events + 1);

    // 2) BitFlag = 0x80 (PersonCard): updates sex/signature and clears empty region parts,
    // while keeping nickname and alias untouched.
    let card_payload = p::message(&[
        p::uint(1, u64::from(MOD_USER_INFO_BIT_PERSON_CARD)),
        p::uint(10, 2),
        p::bytes(11, b""),
        p::bytes(12, b""),
        p::bytes(13, b"From phone"),
        p::bytes(38, b""),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: card_payload,
        },
        "projected:own:2",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.nickname, "Phone Name");
    assert_eq!(view.alias.as_deref(), Some("orig_alias"));
    assert_eq!(view.gender, OwnProfileGender::Female);
    assert_eq!(view.signature, "From phone");
    assert_eq!(view.region.country, "");
    assert_eq!(view.region.province, "");
    assert_eq!(view.region.city, "");
    assert_eq!(contact_updated_count(&store), baseline_events + 2);

    // 3) BitFlag = 0x01 (Alias): updates alias only.
    let alias_payload = p::message(&[
        p::uint(1, u64::from(MOD_USER_INFO_BIT_ALIAS)),
        p::bytes(27, b"new_wechat_id"),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: alias_payload,
        },
        "projected:own:3",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.alias.as_deref(), Some("new_wechat_id"));
    assert_eq!(view.nickname, "Phone Name");
    assert_eq!(view.signature, "From phone");
    assert_eq!(contact_updated_count(&store), baseline_events + 3);

    // 4) Non-profile BitFlag (0x20 Status only): no-op, no extra event, receipt marked done.
    let status_only = p::message(&[p::uint(1, 0x20), p::uint(7, 1)]).unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: status_only,
        },
        "projected:own:4",
        "live",
    )
    .unwrap();
    assert_eq!(contact_updated_count(&store), baseline_events + 3);
    assert_eq!(
        store.runtime("one", "projected:own:4").unwrap().as_deref(),
        Some(&b"1"[..])
    );

    // 5) Replaying an already-applied receipt is an idempotent no-op.
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: nick_payload,
        },
        "projected:own:1",
        "live",
    )
    .unwrap();
    assert_eq!(contact_updated_count(&store), baseline_events + 3);

    // 6) Foreign UserName in ModUserInfo is rejected as invalid metadata and skipped safely.
    let foreign_payload = p::message(&[
        p::uint(1, u64::from(MOD_USER_INFO_BIT_NICKNAME)),
        p::bytes(2, &sk_string("wxid_other")),
        p::bytes(3, &sk_string("Hijack")),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 1,
            payload: foreign_payload,
        },
        "projected:own:5",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.nickname, "Phone Name");
    let skipped = store
        .runtime("one", "skipped-control:projected:own:5")
        .unwrap()
        .unwrap();
    let label: Value = serde_json::from_slice(&skipped).unwrap();
    assert_eq!(label["reason"], "invalid_sync_control_metadata");
}

#[test]
fn mod_user_img_command_updates_urls_evicts_stale_avatar_and_keeps_matching_upload() {
    let (_temp, store, core) = setup_core();
    seed_hydrated_profile(&core);
    let png = test_png();
    core.write_own_avatar_projection("one", "wxid_self", "https://wx.qlogo.cn/old/0", &png)
        .unwrap();
    assert!(core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .is_some());
    let baseline_events = contact_updated_count(&store);

    // 1) Remote phone avatar change updates contact.db URLs and evicts stale head_image.db row.
    let img_payload = p::message(&[
        p::uint(1, 1),
        p::uint(2, 0),
        p::bytes(4, b"imgmd5new"),
        p::bytes(5, b"https://wx.qlogo.cn/new/0"),
        p::bytes(6, b"https://wx.qlogo.cn/new/132"),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 35,
            payload: img_payload,
        },
        "projected:img:1",
        "live",
    )
    .unwrap();
    let contact = core
        .read_self_contact_row("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(
        contact.raw_fields.get("big_head_url"),
        Some(&SqlValue::Text("https://wx.qlogo.cn/new/0".into()))
    );
    assert_eq!(
        contact.raw_fields.get("small_head_url"),
        Some(&SqlValue::Text("https://wx.qlogo.cn/new/132".into()))
    );
    assert_eq!(
        contact.raw_fields.get("head_img_md5"),
        Some(&SqlValue::Text("imgmd5new".into()))
    );
    assert!(core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .is_none());
    assert_eq!(contact_updated_count(&store), baseline_events + 1);

    // 2) Self-upload echo: head_image.db already holds bytes keyed by md5(echo_url),
    // so Cmd 35 updates contact.db without evicting the fresh bytes.
    let echo_url = "https://wx.qlogo.cn/echo/0";
    core.write_own_avatar_projection("one", "wxid_self", echo_url, &png)
        .unwrap();
    let echo_payload = p::message(&[
        p::uint(1, 1),
        p::bytes(5, echo_url.as_bytes()),
        p::bytes(6, b"https://wx.qlogo.cn/echo/132"),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 35,
            payload: echo_payload.clone(),
        },
        "projected:img:2",
        "live",
    )
    .unwrap();
    let (cached_md5, cached) = core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(cached_md5, md5_hex(echo_url.as_bytes()));
    assert_eq!(cached.bytes, png);
    assert_eq!(contact_updated_count(&store), baseline_events + 2);

    // 3) Repeating the same URLs under a new receipt is a no-op when head_image.db already matches.
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 35,
            payload: echo_payload.clone(),
        },
        "projected:img:3",
        "live",
    )
    .unwrap();
    assert_eq!(contact_updated_count(&store), baseline_events + 2);

    // 4) Crash-replay / post-getprofile case: contact.db already holds echo_url,
    // but head_image.db still holds a stale avatar keyed by an older URL. Cmd 35
    // still evicts the stale head_image.db row and emits contact.updated.
    core.write_own_avatar_projection("one", "wxid_self", "https://wx.qlogo.cn/stale/0", &png)
        .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 35,
            payload: echo_payload,
        },
        "projected:img:4",
        "live",
    )
    .unwrap();
    assert!(core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .is_none());
    assert_eq!(contact_updated_count(&store), baseline_events + 3);
}

#[test]
fn user_info_ext_preserves_unhydrated_state_and_ignores_status_or_privacy_only() {
    let (_temp, store, core) = setup_core();

    // 1) Before initial getprofile hydration, Cmd 44 stores pat_suffix/cover while
    // keeping synced_at = None so the first GET /profile still fetches full state.
    let unhydrated_ext = p::message(&[
        p::bytes(
            1,
            &p::message(&[
                p::uint(1, 1),
                p::bytes(2, b"https://cover.example/pre"),
                p::uint(3, 9001),
            ])
            .unwrap(),
        ),
        p::bytes(38, b"pre-pat"),
        p::uint(39, 1),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: unhydrated_ext,
        },
        "projected:ext:0",
        "live",
    )
    .unwrap();
    let stored_ext = core.load_own_profile_ext("one").unwrap();
    assert_eq!(stored_ext.pat_suffix, "pre-pat");
    assert_eq!(stored_ext.pat_suffix_version, 1);
    assert_eq!(stored_ext.sns_bg_object_id, 9001);
    assert_eq!(stored_ext.synced_at, None);
    assert!(core.read_cached_own_profile("one").unwrap().is_none());

    // 2) Status-only UserInfoExt and privacy-only SnsUserInfo (SnsFlag without cover fields)
    // are clean no-ops that preserve the stored cover and cover_offset.
    seed_hydrated_profile(&core);
    let baseline_events = contact_updated_count(&store);
    let status_ext = p::message(&[p::uint(30, 1234)]).unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: status_ext,
        },
        "projected:ext:status",
        "live",
    )
    .unwrap();
    let privacy_only_sns =
        p::message(&[p::bytes(1, &p::message(&[p::uint(1, 1)]).unwrap())]).unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: privacy_only_sns,
        },
        "projected:ext:privacy",
        "live",
    )
    .unwrap();
    assert_eq!(contact_updated_count(&store), baseline_events);
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.cover.object_id.as_deref(), Some("1001"));
    assert_eq!(view.cover.offset, 42);
}

#[test]
fn user_info_ext_command_projects_cover_pat_suffix_and_avatar_url() {
    let (_temp, store, core) = setup_core();
    seed_hydrated_profile(&core);
    let cover_png = test_png();
    core.save_cached_own_cover("one", "https://cover.example/1", &cover_png)
        .unwrap();
    let baseline_events = contact_updated_count(&store);

    // 1) Same cover ID + updated pat_suffix keeps cover_offset = 42.
    let same_cover_ext = p::message(&[
        p::bytes(
            1,
            &p::message(&[
                p::uint(1, 1),
                p::bytes(2, b"https://cover.example/1"),
                p::uint(3, 1001),
            ])
            .unwrap(),
        ),
        p::bytes(38, b"bell"),
        p::uint(39, 3),
    ])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: same_cover_ext,
        },
        "projected:ext:1",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.cover.object_id.as_deref(), Some("1001"));
    assert_eq!(view.cover.offset, 42);
    assert_eq!(view.pat_suffix, "bell");
    assert_eq!(view.pat_suffix_version, 3);
    assert_eq!(contact_updated_count(&store), baseline_events + 1);
    assert!(core
        .read_cached_own_cover("one", "https://cover.example/1")
        .unwrap()
        .is_some());

    // 2) New cover ID resets cover_offset to 0, evicts own-cover-cache, and preserves pat_suffix.
    let new_cover_ext = p::message(&[p::bytes(
        1,
        &p::message(&[
            p::uint(1, 1),
            p::bytes(2, b"https://cover.example/2"),
            p::uint(3, 2002),
        ])
        .unwrap(),
    )])
    .unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: new_cover_ext,
        },
        "projected:ext:2",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.cover.object_id.as_deref(), Some("2002"));
    assert_eq!(view.cover.offset, 0);
    assert_eq!(view.pat_suffix, "bell");
    assert_eq!(contact_updated_count(&store), baseline_events + 2);
    assert!(store.runtime("one", "own-cover-cache").unwrap().is_none());

    // 3) Explicit empty pat_suffix clears Tickle while omitted SnsUserInfo keeps cover 2002.
    let clear_pat_ext = p::message(&[p::bytes(38, b""), p::uint(39, 4)]).unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: clear_pat_ext,
        },
        "projected:ext:3",
        "live",
    )
    .unwrap();
    let view = core.read_cached_own_profile("one").unwrap().unwrap();
    assert_eq!(view.pat_suffix, "");
    assert_eq!(view.pat_suffix_version, 4);
    assert_eq!(view.cover.object_id.as_deref(), Some("2002"));
    assert_eq!(contact_updated_count(&store), baseline_events + 3);

    // 4) BigHeadImgUrl inside UserInfoExt updates contact.db and evicts stale avatar cache.
    let png = test_png();
    core.write_own_avatar_projection("one", "wxid_self", "https://wx.qlogo.cn/old/0", &png)
        .unwrap();
    let avatar_ext = p::message(&[p::bytes(9, b"https://wx.qlogo.cn/from-ext/0")]).unwrap();
    core.apply_sync_command(
        "one",
        &SyncCommand {
            id: 44,
            payload: avatar_ext,
        },
        "projected:ext:5",
        "live",
    )
    .unwrap();
    let contact = core
        .read_self_contact_row("one", "wxid_self")
        .unwrap()
        .unwrap();
    assert_eq!(
        contact.raw_fields.get("big_head_url"),
        Some(&SqlValue::Text("https://wx.qlogo.cn/from-ext/0".into()))
    );
    assert!(core
        .read_self_avatar_with_md5("one", "wxid_self")
        .unwrap()
        .is_none());
    assert_eq!(contact_updated_count(&store), baseline_events + 4);
}
