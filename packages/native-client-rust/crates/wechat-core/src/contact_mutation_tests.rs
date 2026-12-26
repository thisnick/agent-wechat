use super::*;
use crate::upstream::{Upstream, UpstreamKind};
use wechat_protocol::{protobuf as p, AccountState};

struct LookupUpstream(Vec<u8>);
impl Upstream for LookupUpstream {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
        Ok(self.0.clone())
    }
}

fn managed_fixture() -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let raw_record = p::message(&[
        p::bytes(1, &p::bytes(1, b"gh_news")),
        p::bytes(2, &p::bytes(1, b"Daily News")),
        p::bytes(3, &p::bytes(1, b"DN")),
        p::bytes(4, &p::bytes(1, b"DailyNews")),
        p::uint(5, 0),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 3),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
    ])
    .unwrap();
    let lookup_raw = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(2, 1),
        p::bytes(3, &raw_record),
        p::uint(4, 0),
    ])
    .unwrap();
    let core =
        Core::with_upstream(store.clone(), None, Arc::new(LookupUpstream(lookup_raw))).unwrap();

    let mut state = crate::sync_projection::encrypted_roundtrip::state();
    state.own_username = "synthetic_self".into();
    state.uin = 1001;
    state.session_key = vec![1; 16];
    state.database_password = vec![7; 32];
    state.key_info = vec![8; 32];
    core.test_managed_profile("one", &state).unwrap();
    let state_bytes = serde_json::to_vec(&state).unwrap();
    let sealed = core
        .vault
        .seal("one", "account-state", &state_bytes)
        .unwrap();
    store.put_runtime("one", "account-state", &sealed).unwrap();
    store.save_accepted_authorization("one", &sealed).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn =
        rusqlite::Connection::open(location.root().join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe {
            rusqlite::ffi::sqlite3_key(conn.handle(), state.database_password.as_ptr().cast(), 32)
        },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let menu_json = r#"{"ServiceType":0,"MMBizMenu":{"button_list":[{"id":"10","name":"Help","type":1,"key":"k_help"}]}}"#;
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (10,'gh_news',1,'dailynews','',3,0,24,'','','','Daily News','DN','DailyNews',\
          '','','',0,0,'',X'',0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
         sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
         belong,ext_buffer) VALUES \
         (10,'gh_news',0,0,0,'',0,'',?1,'','','',0,'',X'')",
        [menu_json],
    )
    .unwrap();
    drop(conn);
    (dir, core)
}

#[test]
fn pre_send_cancelled_and_failed_official_account_mutations_compact_cleanly() {
    let (_dir, core) = managed_fixture();

    // Menu click is admitted directly with profileProjection: "not_applicable".
    let (click_cancel, created) = core
        .admit_contact(
            "one",
            ContactMutation::ClickOfficialAccountMenu {
                username: "gh_news".into(),
                button_id: 10,
                key: "k_help".into(),
            },
            "click-admit-cancel",
        )
        .unwrap();
    assert!(created);
    assert_eq!(click_cancel.result["profileProjection"], "not_applicable");
    let cancelled_click = core
        .store
        .cancel_contact_mutation("one", &click_cancel.id)
        .unwrap();
    assert_eq!(cancelled_click.state, "cancelled");
    assert_eq!(
        cancelled_click.result["profileProjection"],
        "not_applicable"
    );

    // Pre-send hold_contact (queued step 0) clears profileProjection to "not_applicable"
    // for menu click, follow, unfollow (RemoveContact), and star so none linger in
    // projecting_contact_mutations or block compaction.
    let cases = [
        (
            "click-hold",
            ContactMutation::ClickOfficialAccountMenu {
                username: "gh_news".into(),
                button_id: 10,
                key: "k_help".into(),
            },
        ),
        (
            "follow-hold",
            ContactMutation::FollowOfficialAccount {
                id: Some("gh_unfollowed".into()),
                target_ref: None,
            },
        ),
        (
            "unfollow-hold",
            ContactMutation::RemoveContact {
                username: "gh_news".into(),
            },
        ),
        (
            "star-hold",
            ContactMutation::SetOfficialAccountStar {
                username: "gh_news".into(),
                starred: true,
            },
        ),
    ];
    let mut ids = vec![click_cancel.id];
    for (key, action) in cases {
        let (op, created) = core.admit_contact("one", action, key).unwrap();
        assert!(created);
        let held = core.hold_contact("one", &op.id, None).unwrap();
        assert_eq!(held.state, "failed", "{key}");
        assert_eq!(held.result["remoteOutcome"], "not_attempted", "{key}");
        assert_eq!(held.result["profileProjection"], "not_applicable", "{key}");
        ids.push(op.id);
    }

    assert!(core
        .store
        .projecting_contact_mutations("one")
        .unwrap()
        .is_empty());
    core.repair_contact_mutations("one").unwrap();

    let future = wechat_store::unix_seconds() + 2 * 86_400;
    let mut after = 0;
    for _ in 0..100 {
        let step = core.store.retention_step("one", future, after).unwrap();
        after = step.runtime_after;
        if !step.more {
            break;
        }
    }
    for id in ids {
        let row = core.store.contact_mutation("one", &id).unwrap();
        assert!(
            row.encrypted_request.is_empty() && row.encrypted_receipts.is_empty(),
            "operation {id} should have compacted"
        );
    }
}

#[test]
fn menu_click_interrupted_in_projecting_or_needs_review_recovers_even_when_signed_out() {
    let (_dir, core) = managed_fixture();
    let ok_reply = p::message(&[p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap())]).unwrap();

    let seed_received = |key: &str| {
        let (op, created) = core
            .admit_contact(
                "one",
                ContactMutation::ClickOfficialAccountMenu {
                    username: "gh_news".into(),
                    button_id: 10,
                    key: "k_help".into(),
                },
                key,
            )
            .unwrap();
        assert!(created);
        assert_eq!(op.result["profileProjection"], "not_applicable");
        let record = core.store.contact_mutation("one", &op.id).unwrap();
        let (attempt, mut receipts) = core.load_contact_attempt(&record).unwrap();
        let expected = core.store.runtime("one", "account-state").unwrap().unwrap();
        assert!(core
            .store
            .begin_contact_step(
                "one",
                &op.id,
                0,
                &expected,
                attempt.epoch.as_deref(),
                &attempt.owner,
            )
            .unwrap());
        receipts.reply = Some(ok_reply.clone());
        receipts.time = Some(wechat_store::unix_seconds());
        let sealed = core
            .vault
            .seal(
                "one",
                &purpose(&op.id, "receipts"),
                &serde_json::to_vec(&receipts).unwrap(),
            )
            .unwrap();
        core.store
            .receive_contact_step("one", &op.id, 0, &sealed)
            .unwrap();
        core.store
            .contact_mutation("one", &op.id)
            .unwrap()
            .operation
    };

    // Case 1: interrupted after entering phase = "projecting" with profileProjection = "not_applicable".
    let projecting_op = seed_received("menu-interrupted-projecting");
    core.store
        .advance_contact_mutation(&projecting_op, "projecting", 0)
        .unwrap();

    // Case 2: received reply then interrupted into phase = "needs_review" before projection.
    let review_op = seed_received("menu-interrupted-review");
    let held = core.hold_contact("one", &review_op.id, None).unwrap();
    assert_eq!(held.state, "needs_review");

    // Sign out so profile writes are unavailable; menu clicks never write to the profile,
    // so repair_contact_mutations must still finish both cleanly.
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    core.store.clear_runtime("one", "account-state").unwrap();

    core.repair_contact_mutations("one").unwrap();

    for id in [&projecting_op.id, &review_op.id] {
        let finished = core.store.contact_mutation("one", id).unwrap();
        assert_eq!(finished.phase, "succeeded", "id={id}");
        assert_eq!(finished.operation.state, "succeeded", "id={id}");
        assert_eq!(
            finished.operation.result["profileProjection"], "not_applicable",
            "id={id}"
        );
        assert_eq!(finished.operation.result["accountId"], "gh_news", "id={id}");
        assert_eq!(finished.operation.result["buttonId"], 10, "id={id}");
        assert_eq!(finished.operation.result["key"], "k_help", "id={id}");
    }
    assert!(core
        .store
        .projecting_contact_mutations("one")
        .unwrap()
        .is_empty());
}
