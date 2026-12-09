//! Tests for starring and blocking ordinary contacts. They share the
//! contact privacy tests' fixtures.
use super::super::tests::{accepted_oplog, receive_reply_and_finish, set_fields, with_lookup};
use super::*;

fn mark(core: &Core, flag: ContactFlag, on: bool) -> ContactMutation {
    ContactMutation::SetContactFlag {
        username: "peer".into(),
        flag,
        on,
        expected_version: Some(
            core.contact_privacy("one", "peer").unwrap()["version"]
                .as_str()
                .unwrap()
                .into(),
        ),
    }
}

#[test]
fn star_and_block_copy_a_fresh_record_and_save_the_bit_once_wechat_accepts() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    with_lookup(&mut core, "");
    let flag = |core: &Core| core.catalog_item("one", "contacts", "peer").unwrap();
    for (setting, field) in [
        (ContactFlag::Star, "starred"),
        (ContactFlag::Block, "blocked"),
    ] {
        let (op, _) = core
            .admit_contact("one", mark(&core, setting, true), field)
            .unwrap();
        let record = core.store.contact_mutation("one", &op.id).unwrap();
        let rpc = core.load_contact_attempt(&record).unwrap().0.rpc.unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (681, "/cgi-bin/micromsg-bin/oplog")
        );
        assert_eq!(
            flag(&core)[field],
            false,
            "nothing is saved before WeChat accepts"
        );
        receive_reply_and_finish(&core, &op, Some(accepted_oplog()));
        let done = core
            .store
            .contact_mutation("one", &op.id)
            .unwrap()
            .operation;
        assert_eq!(done.state, "succeeded");
        assert_eq!(
            done.result["action"],
            if setting == ContactFlag::Star {
                "star"
            } else {
                "block"
            }
        );
        assert_eq!(done.result["profileProjection"], "complete");
        assert_eq!(flag(&core)[field], true);
    }
    // Groups can't be starred or blocked.
    let group = ContactMutation::SetContactFlag {
        username: "room@chatroom".into(),
        flag: ContactFlag::Star,
        on: true,
        expected_version: Some("v".into()),
    };
    assert!(codes::ORDINARY_CONTACT_REQUIRED
        .is_in(&core.admit_contact("one", group, "group-star").unwrap_err()));
}

#[test]
fn a_star_already_set_sends_nothing_even_against_an_older_version() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    with_lookup(&mut core, "");
    let action = mark(&core, ContactFlag::Star, false);
    // Unstarring an unstarred contact: nothing to send, even after the
    // version moved on.
    set_fields(&core, "peer", &[("flag", "257")]);
    let (op, _) = core.admit_contact("one", action, "unstar").unwrap();
    let record = core.store.contact_mutation("one", &op.id).unwrap();
    assert!(core.load_contact_attempt(&record).unwrap().0.rpc.is_none());
    receive_reply_and_finish(&core, &op, None);
    // A star against the older version is refused.
    let mut stale = mark(&core, ContactFlag::Star, true);
    if let ContactMutation::SetContactFlag {
        expected_version, ..
    } = &mut stale
    {
        *expected_version = Some("older".into());
    }
    assert!(
        codes::STALE_CONTACT_PRIVACY.is_in(&core.admit_contact("one", stale, "star").unwrap_err())
    );
}

#[test]
fn friends_report_starred_and_blocked_and_the_list_filters_blocked() {
    let (_temp, core) = super::super::groups::tests::fixture();
    set_fields(&core, "peer", &[("flag", "9")]);
    let peer = core.catalog_item("one", "contacts", "peer").unwrap();
    assert_eq!(
        (&peer["starred"], &peer["blocked"]),
        (&json!(false), &json!(true))
    );
    let list = |blocked| {
        let query = CatalogQuery {
            blocked: Some(blocked),
            ..Default::default()
        };
        let page = core.catalog_page("one", "contacts", None, &query).unwrap();
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(list(true), ["peer"]);
    assert!(!list(false).contains(&"peer".to_owned()));
}

#[test]
fn a_star_waits_for_a_privacy_change_still_in_flight() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    with_lookup(&mut core, "");
    let privacy = ContactMutation::UpdatePrivacy {
        username: "peer".into(),
        privacy: ContactPrivacySettings {
            chats_only: true,
            ..Default::default()
        },
        expected_version: core.contact_privacy("one", "peer").unwrap()["version"]
            .as_str()
            .unwrap()
            .into(),
    };
    core.admit_contact("one", privacy, "privacy-first").unwrap();
    // The star would copy the flag word, privacy bits included.
    let error = core
        .admit_contact("one", mark(&core, ContactFlag::Star, true), "star-after")
        .unwrap_err();
    assert!(codes::CONTACT_PRIVACY_PENDING.is_in(&error));
}
