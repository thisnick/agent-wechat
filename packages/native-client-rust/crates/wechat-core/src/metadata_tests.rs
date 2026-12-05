use super::*;
fn synthetic_record(name: &str) -> ContactRecord {
    wechat_protocol::wire::decode_contact_record(&p::bytes(1, &p::bytes(1, name.as_bytes())))
        .unwrap()
}
#[test]
fn recognized_rejection_settles_only_current_pass_and_unknown_results_remain_pending() {
    let requested = vec!["unavailable".into(), "available".into()];
    let reply = ContactLookup {
        contacts: vec![synthetic_record("available")],
        results: vec![1, 0],
    };
    let outcome = contact_hydration(&requested, &reply, 1);
    assert_eq!(outcome.applied, 1);
    assert_eq!(outcome.failed, 1);
    assert_eq!(outcome.unresolved, 0);
    assert_eq!(outcome.settled, requested);
    assert_eq!(outcome.rejections[0].service_code, 1);
    let reply = ContactLookup {
        contacts: vec![synthetic_record("available")],
        results: vec![2, 0],
    };
    let outcome = contact_hydration(&requested, &reply, 1);
    assert_eq!(outcome.unresolved, 1);
    assert_eq!(outcome.settled, vec!["available"]);
    assert!(outcome.rejections.is_empty());
}
#[test]
fn catalog_checkpoint_accepts_legacy_progress_and_preserves_explicit_rejections() {
    let catalog = vec!["one".into(), "two".into()];
    let legacy = catalog_hydration(Some(br#"["one"]"#), &catalog).unwrap();
    assert_eq!(legacy.settled, vec!["one"]);
    assert!(legacy.rejections.is_empty());
    let mut progress = legacy;
    progress.settled.push("two".into());
    progress.rejections.push(CatalogRejection {
        username: "two".into(),
        service_code: 1,
    });
    let bytes = serde_json::to_vec(&progress).unwrap();
    let restored = catalog_hydration(Some(&bytes), &catalog).unwrap();
    assert_eq!(restored.rejections.len(), 1);
    progress.rejections[0].service_code = 2;
    assert!(catalog_hydration(Some(&serde_json::to_vec(&progress).unwrap()), &catalog).is_err());
    assert!(catalog_hydration(Some(br#"["foreign"]"#), &catalog).is_err());
}
#[test]
fn catalog_drain_is_separate_from_successful_contact_hydration() {
    let result = contact_catalog_result(99, 1, true, 1);
    assert_eq!(result["catalogComplete"], true);
    assert_eq!(result["complete"], false);
    assert_eq!(result["unavailableCount"], 1);
    assert_eq!(result["profileProjection"], "partial");
    assert_eq!(result["resumeAvailable"], true);
    assert_eq!(contact_catalog_result(100, 1, true, 0)["complete"], true);
}
#[test]
fn malformed_raw_contact_receipt_and_rejection_rotation_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    let store = Arc::new(wechat_store::Store::open(&root).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let ids = vec!["synthetic".into()];
    let raw = b"synthetic malformed contact response";
    let key = core.retain_contact_wire("one", &ids, raw).unwrap();
    assert!(wechat_protocol::wire::decode_contacts(raw, &ids).is_err());
    let failed = ContactHydration {
        applied: 0,
        failed: 3,
        unresolved: 0,
        settled: vec!["a".into(), "b".into(), "c".into()],
        rejections: ["a", "b", "c"]
            .into_iter()
            .map(|username| CatalogRejection {
                username: username.into(),
                service_code: 1,
            })
            .collect(),
    };
    core.record_contact_hydration("one", &failed).unwrap();
    let retry = contact_hydration(
        &["a".into()],
        &ContactLookup {
            contacts: vec![],
            results: vec![1],
        },
        0,
    );
    core.record_contact_hydration("one", &retry).unwrap();
    assert_eq!(
        core.contact_unavailable("one")
            .unwrap()
            .iter()
            .map(|r| r.username.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "c", "a"]
    );
    let success = contact_hydration(
        &["b".into()],
        &ContactLookup {
            contacts: vec![synthetic_record("b")],
            results: vec![0],
        },
        1,
    );
    core.record_contact_hydration("one", &success).unwrap();
    drop(core);
    let store = Arc::new(wechat_store::Store::open_existing(&root).unwrap());
    let core = Core::new(store, None).unwrap();
    let sealed = core.store.runtime("one", &key).unwrap().unwrap();
    assert!(!sealed.windows(raw.len()).any(|w| w == raw));
    let body: ContactWireReceipt =
        serde_json::from_slice(&core.vault.open_record("one", &key, &sealed).unwrap()).unwrap();
    assert_eq!(body.requested, ids);
    assert_eq!(body.raw, raw);
    assert_eq!(
        core.contact_unavailable("one")
            .unwrap()
            .iter()
            .map(|r| r.username.as_str())
            .collect::<Vec<_>>(),
        vec!["c", "a"]
    );
}
#[test]
fn bounded_catalog_retains_explicit_resume_and_incomplete_projection() {
    let value = bounded_catalog_result(4, 1, "contact_inventory");
    assert_eq!(value["recordCount"], 4);
    assert_eq!(value["complete"], false);
    assert_eq!(value["resumeAvailable"], true);
    assert_eq!(value["profileProjection"], "pending");
}
#[test]
fn metadata_action_contract_uses_tag_and_camel_case_fields() {
    let action: MetadataAction =
        serde_json::from_value(json!({"kind":"contact_sync","maxPages":2})).unwrap();
    assert!(matches!(
        action,
        MetadataAction::ContactSync { max_pages: 2 }
    ));
    #[cfg(feature = "typescript")]
    {
        let types = <MetadataAction as ts_rs::TS>::decl();
        assert!(types.contains("contact_sync"));
        assert!(types.contains("maxPages"));
        assert!(!types.contains("max_pages"));
    }
}
#[test]
fn avatar_context_is_optional_and_legacy_actions_remain_readable() {
    let legacy: MetadataAction =
        serde_json::from_value(json!({"kind":"avatar","contactId":"peer"})).unwrap();
    assert!(matches!(
        legacy,
        MetadataAction::Avatar { room_id: None, .. }
    ));
    assert!(serde_json::to_value(&legacy)
        .unwrap()
        .get("roomId")
        .is_none());
    let contextual: MetadataAction = serde_json::from_value(
        json!({"kind":"avatar","contactId":"200001@openim","roomId":"room@chatroom"}),
    )
    .unwrap();
    assert!(
        matches!(contextual, MetadataAction::Avatar { room_id: Some(ref room), .. } if room == "room@chatroom")
    );
}
#[test]
fn openim_avatar_lookup_keeps_group_context_and_checks_response_identity() {
    struct AvatarHost {
        mismatch: bool,
    }
    impl crate::upstream::Upstream for AvatarHost {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
            panic!("OpenIM avatar must use the dedicated contact request");
        }
        fn lookup_openim_contact_raw(
            &self,
            state: &mut AccountState,
            username: &str,
            room: Option<&str>,
            ticket: Option<&str>,
        ) -> Result<Vec<u8>> {
            assert_eq!(username, "200001@openim");
            assert_eq!(room, Some("group@chatroom"));
            assert_eq!(ticket, None);
            state.cookie = vec![7];
            let identity = if self.mismatch {
                "other@openim"
            } else {
                username
            };
            p::message(&[
                p::int32(1, 0),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, identity.as_bytes()),
                        p::bytes(6, b"https://wework.qpic.cn/wwhead/synthetic/100"),
                    ])?,
                ),
            ])
        }
    }
    for mismatch in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::with_upstream(store, None, Arc::new(AvatarHost { mismatch })).unwrap();
        core.save_state("one", &super::super::tests::state())
            .unwrap();
        let result =
            core.metadata_openim_avatar_source("one", "200001@openim", Some("group@chatroom"));
        if mismatch {
            assert!(result.is_err());
        } else {
            assert_eq!(
                result.unwrap(),
                "https://wework.qpic.cn/wwhead/synthetic/100"
            );
            assert_eq!(core.account_state("one").unwrap().cookie, vec![7]);
        }
    }
}
#[tokio::test]
async fn openim_operation_reports_only_the_numeric_service_failure() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let op = core
        .start_operation("one", "metadata", |_, _| async {
            Err(wechat_protocol::openim::OpenImServiceError { service_code: -42 }.into())
        })
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let value = store.operation("one", &op.id).unwrap();
            if value.state == "failed" {
                break value.result;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        result,
        json!({"code":"openim_contact_failed","serviceCode":-42})
    );
    assert!(auth_rejected(
        &wechat_protocol::openim::OpenImServiceError { service_code: -13 }.into()
    ));
}
#[test]
fn sparse_contacts_preserve_absence_and_explicit_empty() {
    let raw = p::message(&[
        p::bytes(1, &p::bytes(1, b"synthetic")),
        p::bytes(2, &p::bytes(1, b"")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 1),
        p::uint(24, 4),
    ])
    .unwrap();
    let record = wechat_protocol::wire::decode_contact_record(&raw).unwrap();
    let patch = contact_patch(&record).unwrap();
    assert_eq!(patch.fields["nick_name"], SqlValue::Text(String::new()));
    assert!(!patch.fields.contains_key("remark"));
    assert_eq!(patch.fields["flag"], SqlValue::Integer("1".into()));
    assert_eq!(patch.fields["local_type"], SqlValue::Integer("1".into()));
}
fn direct_contact(mask: u64, flag: u64, controlled: bool) -> wechat_protocol::wire::SyncCommand {
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, b"peer")),
        p::uint(7, mask),
        p::uint(8, flag),
    ];
    if controlled {
        let control = p::message(&[
            p::uint(1, 1),
            p::uint(2, 14),
            p::uint(3, 1),
            p::bytes(4, &p::uint(1, 8)),
        ])
        .unwrap();
        fields.push(p::bytes(
            89,
            &p::message(&[p::uint(1, 1), p::bytes(2, &control)]).unwrap(),
        ));
    }
    wechat_protocol::wire::SyncCommand {
        id: 2,
        payload: p::message(&fields).unwrap(),
    }
}
fn direct_muted(core: &Core) -> Value {
    let mut rows = vec![json!({"id":"peer"}), json!({"id":"missing"})];
    core.thread_summaries(
        "one",
        &mut rows,
        &core.profile_reader("one").unwrap(),
        Some("synthetic_self"),
    )
    .unwrap();
    assert!(rows[1]["muted"].is_null());
    rows.remove(0)["muted"].clone()
}
fn pin_fixture() -> (tempfile::TempDir, Arc<Core>) {
    let (temp, core) = super::super::groups::tests::fixture();
    core.apply_sync_command(
        "one",
        &direct_contact(u64::from(u32::MAX), 259, false),
        "pin-baseline",
        "catchup",
    )
    .unwrap();
    core.project_accepted_text("one", "peer", "Synthetic history", 100, "123", "pin-seed")
        .unwrap();
    (temp, core)
}
fn direct_pinned(core: &Core) -> Value {
    let mut rows = vec![json!({"id":"peer"})];
    core.thread_summaries(
        "one",
        &mut rows,
        &core.profile_reader("one").unwrap(),
        Some("synthetic_self"),
    )
    .unwrap();
    rows.remove(0)["pinned"].clone()
}
fn saved_sort(core: &Core) -> SqlValue {
    core.profile_reader("one")
        .unwrap()
        .threads(&Default::default())
        .unwrap()
        .items
        .into_iter()
        .find(|thread| thread.username == "peer")
        .unwrap()
        .raw_fields["sort_timestamp"]
        .clone()
}
#[test]
fn received_pin_masks_preserve_other_bits_and_order_before_event_and_replay() {
    let (_temp, core) = pin_fixture();
    for (receipt, mask, value, timestamp, pinned, muted) in [
        ("pin-first", 0x800, 0x800, 200, true, false),
        ("pin-clear", 0x800, 0, 250, false, false),
        ("pin-and-mute", 0xa00, 0xa00, 300, true, true),
    ] {
        core.contact_pin_time("one", receipt, Some(timestamp))
            .unwrap();
        core.apply_sync_command(
            "one",
            &direct_contact(mask, value, false),
            receipt,
            "contact_sync",
        )
        .unwrap();
        assert_eq!(direct_pinned(&core), pinned);
        assert_eq!(direct_muted(&core), muted);
        assert_eq!(saved_sort(&core), SqlValue::Integer(timestamp.to_string()));
        let contact = core
            .profile_reader("one")
            .unwrap()
            .contacts(&Default::default())
            .unwrap()
            .items
            .into_iter()
            .find(|contact| contact.username == "peer")
            .unwrap();
        let expected = 259 | if pinned { 0x800 } else { 0 } | if muted { 0x200 } else { 0 };
        assert_eq!(
            contact.raw_fields["flag"],
            SqlValue::Integer(expected.to_string())
        );
        assert!(core
            .store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .any(|event| {
                event.kind == "thread.updated"
                    && event.data["threadId"] == "peer"
                    && event.data["pinned"] == pinned
            }));
    }
    core.apply_sync_command(
        "one",
        &direct_contact(0x800, 0x800, false),
        "pin-first",
        "catchup",
    )
    .unwrap();
    assert!(direct_pinned(&core).as_bool().unwrap());
    assert_eq!(saved_sort(&core), SqlValue::Integer("300".into()));
    assert_eq!(
        core.contact_pin_time("one", "pin-first", Some(900))
            .unwrap(),
        200
    );
    assert_eq!(
        core.store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "thread.updated")
            .count(),
        3
    );
}
#[test]
fn pin_unknown_masks_and_controls_stay_unapplied_and_old_settlement_keeps_new_unknown() {
    let (_temp, core) = pin_fixture();
    for (receipt, command) in [
        ("pin-controlled", direct_contact(0x800, 0x800, true)),
        ("pin-unknown-mask", direct_contact(0x801, 0x801, false)),
    ] {
        core.apply_sync_command("one", &command, receipt, "contact_sync")
            .unwrap();
        assert!(direct_pinned(&core).is_null());
        // Acknowledged unapplied; a background lookup supplies the pin.
        assert!(core.store.runtime("one", receipt).unwrap().is_some());
        assert!(core.remark_refresh_pending("one", "peer").unwrap());
    }
    let known = wechat_protocol::wire::decode_contact_record(
        &direct_contact(u64::from(u32::MAX), 259, false).payload,
    )
    .unwrap();
    core.settle_contact_pinning(
        "one",
        &known,
        &contact_patch(&known).unwrap(),
        true,
        "pin-controlled",
    )
    .unwrap();
    assert_eq!(
        core.store
            .runtime("one", "contact-pinning-unresolved:peer")
            .unwrap()
            .as_deref(),
        Some(b"pin-unknown-mask".as_slice())
    );
    core.apply_sync_command(
        "one",
        &direct_contact(0x800, 0, false),
        "pin-fresh",
        "contact_sync",
    )
    .unwrap();
    assert_eq!(direct_pinned(&core), false);
    core.apply_sync_command(
        "one",
        &direct_contact(0x801, 0x801, false),
        "pin-unknown-mask",
        "catchup",
    )
    .unwrap();
    assert_eq!(direct_pinned(&core), false);
}
#[test]
fn unchanged_contact_pin_refresh_does_not_emit_thread_events_or_advance_order() {
    let (_temp, core) = pin_fixture();
    for (id, pinned, flag) in [
        ("pin-no-change", false, 259),
        ("pin-no-change-after-set", true, 259 | 0x800),
    ] {
        if pinned {
            core.contact_pin_time("one", "pin-set", Some(200)).unwrap();
            core.apply_sync_command(
                "one",
                &direct_contact(0x800, 0x800, false),
                "pin-set",
                "contact_sync",
            )
            .unwrap();
        }
        let before = core
            .store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "thread.updated")
            .count();
        let sort = saved_sort(&core);
        core.apply_sync_command(
            "one",
            &direct_contact(0x800, if pinned { 0x800 } else { 0 }, false),
            id,
            "contact_sync",
        )
        .unwrap();
        let record = wechat_protocol::wire::decode_contact_record(
            &direct_contact(u64::from(u32::MAX), flag, false).payload,
        )
        .unwrap();
        let receipt = core
            .stage_metadata_body(
                "one",
                ReceiptBody::Contacts {
                    requested: vec!["peer".into()],
                    reply: MetadataReply {
                        value: ContactLookup {
                            contacts: vec![record],
                            results: vec![0],
                        },
                        raw: vec![],
                    },
                },
            )
            .unwrap();
        core.apply_metadata_receipt("one", &receipt, false).unwrap();
        assert_eq!(direct_pinned(&core), pinned);
        assert_eq!(saved_sort(&core), sort);
        assert_eq!(
            core.store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(|event| event.kind == "thread.updated")
                .count(),
            before
        );
    }
}
#[test]
fn interrupted_pin_invalidation_cannot_reset_a_newer_revision_or_unknown_marker() {
    let (_temp, core) = pin_fixture();
    core.contact_pin_time("one", "pin-current", Some(200))
        .unwrap();
    core.apply_sync_command(
        "one",
        &direct_contact(0x800, 0x800, false),
        "pin-current",
        "contact_sync",
    )
    .unwrap();
    let invalidation = PinInvalidation {
        previous_revision: core.group_revision("one", "peer").unwrap(),
    };
    // Crash after preparing invalidation, before either the profile revision
    // or its unresolved-work marker was changed by this older receipt.
    core.store
        .put_runtime(
            "one",
            "contact-pinning:pin-interrupted:peer",
            &serde_json::to_vec(&invalidation).unwrap(),
        )
        .unwrap();
    core.apply_sync_command(
        "one",
        &direct_contact(0x801, 0x801, false),
        "pin-new-unknown",
        "contact_sync",
    )
    .unwrap();
    // The older record is superseded: acknowledged without applying,
    // and the contact is looked up in the background instead.
    core.apply_sync_command(
        "one",
        &direct_contact(u64::from(u32::MAX), 259, false),
        "pin-interrupted",
        "catchup",
    )
    .unwrap();
    assert!(core
        .store
        .runtime("one", "pin-interrupted")
        .unwrap()
        .is_some());
    assert!(core.remark_refresh_pending("one", "peer").unwrap());
    // It stays findable as not applied, with its raw bytes kept.
    assert!(core
        .store
        .runtime("one", "skipped-control:pin-interrupted")
        .unwrap()
        .is_some());
    assert!(core
        .store
        .runtime("one", "sync-control:pin-interrupted")
        .unwrap()
        .is_some());
    assert_eq!(
        core.group_revision("one", "peer").unwrap().as_deref(),
        Some(b"pin-new-unknown".as_slice())
    );
    assert_eq!(
        core.store
            .runtime("one", "contact-pinning-unresolved:peer")
            .unwrap()
            .as_deref(),
        Some(b"pin-new-unknown".as_slice())
    );
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .thread_pinned(&["peer".into()])
            .unwrap()["peer"],
        Some(true)
    );
    assert!(direct_pinned(&core).is_null());
    assert_eq!(saved_sort(&core), SqlValue::Integer("200".into()));
}
#[test]
fn metadata_pin_uses_received_time_and_stale_full_receipt_cannot_replace_newer_flag() {
    let (_temp, core) = pin_fixture();
    let make_receipt = |pinned: bool, received_at| MetadataReceipt {
        received_at: Some(received_at),
        body: ReceiptBody::Contacts {
            requested: vec!["peer".into()],
            reply: MetadataReply {
                value: ContactLookup {
                    contacts: vec![wechat_protocol::wire::decode_contact_record(
                        &direct_contact(
                            u64::from(u32::MAX),
                            259 | if pinned { 0x800 } else { 0 },
                            false,
                        )
                        .payload,
                    )
                    .unwrap()],
                    results: vec![0],
                },
                raw: vec![],
            },
        },
    };
    for (id, receipt) in [
        ("pin-known", make_receipt(true, 400)),
        ("pin-stale", make_receipt(false, 450)),
    ] {
        core.store
            .stage_metadata(
                "one",
                id,
                &core
                    .vault
                    .seal(
                        "one",
                        &format!("metadata:{id}"),
                        &serde_json::to_vec(&receipt).unwrap(),
                    )
                    .unwrap(),
            )
            .unwrap();
    }
    core.apply_metadata_receipt("one", "pin-known", false)
        .unwrap();
    assert_eq!(direct_pinned(&core), true);
    assert_eq!(saved_sort(&core), SqlValue::Integer("400".into()));
    let stale = wechat_protocol::wire::decode_contact_record(
        &direct_contact(u64::from(u32::MAX), 259, false).payload,
    )
    .unwrap();
    // Restart boundary: invalidation is saved, but file application has not
    // yet begun. A later contact receipt supersedes this full replacement.
    core.invalidate_contact_notifications("one", &stale, "pin-stale")
        .unwrap();
    core.invalidate_contact_pinning("one", &stale, "pin-stale")
        .unwrap();
    core.apply_sync_command(
        "one",
        &direct_contact(0x800, 0x800, false),
        "pin-newer",
        "contact_sync",
    )
    .unwrap();
    assert_eq!(
        core.apply_metadata_receipt("one", "pin-stale", false)
            .unwrap_err()
            .to_string(),
        "contact_pin_projection_superseded"
    );
    assert_eq!(direct_pinned(&core), true);
    assert_eq!(saved_sort(&core), SqlValue::Integer("400".into()));
    // A permanently superseded receipt is retired instead of looping in recovery.
    assert!(core.store.pending_metadata("one").unwrap().is_empty());
    assert_eq!(core.recover_metadata("one").unwrap(), 0);
    let step = core
        .store
        .retention_step("one", wechat_store::unix_seconds(), 0)
        .unwrap();
    assert!(step.runtime_removed >= 1);
    assert!(core
        .store
        .runtime("one", "metadata-receipt:pin-stale")
        .unwrap()
        .is_none());
}
#[test]
fn superseded_group_metadata_receipts_retire_instead_of_looping_in_recovery() {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let room = "synthetic@chatroom";
    let prior = core.group_revision("one", room).unwrap();
    let stage = |id: &str, body: ReceiptBody| {
        let receipt = MetadataReceipt {
            body,
            received_at: Some(100),
        };
        core.store
            .stage_metadata(
                "one",
                id,
                &core
                    .vault
                    .seal(
                        "one",
                        &format!("metadata:{id}"),
                        &serde_json::to_vec(&receipt).unwrap(),
                    )
                    .unwrap(),
            )
            .unwrap();
    };
    stage(
        "stale-roster",
        ReceiptBody::Roster {
            reply: MetadataReply {
                value: RoomRoster {
                    room_id: room.into(),
                    version: 1,
                    owner: None,
                    members: vec![],
                    full_member_ids: None,
                    administrator_ids: None,
                },
                raw: vec![],
            },
            complete: false,
            profile_revision: prior.clone(),
        },
    );
    stage(
        "stale-detail",
        ReceiptBody::GroupDetail {
            group_id: room.into(),
            raw: vec![],
            profile_revision: prior,
        },
    );
    // A newer group update moves the revision forward.
    core.mark_group_revision("one", room, "newer-group-change")
        .unwrap();
    let events_before = core.store.events("one", 0, 200).unwrap().len();
    assert_eq!(core.recover_metadata("one").unwrap(), 0);
    assert!(core.store.pending_metadata("one").unwrap().is_empty());
    assert_eq!(
        core.store.events("one", 0, 200).unwrap().len(),
        events_before
    );
    let step = core
        .store
        .retention_step("one", wechat_store::unix_seconds(), 0)
        .unwrap();
    assert_eq!(step.runtime_removed, 2);
    assert!(core
        .store
        .runtime("one", "metadata-receipt:stale-roster")
        .unwrap()
        .is_none());
    assert!(core
        .store
        .runtime("one", "metadata-receipt:stale-detail")
        .unwrap()
        .is_none());
}
#[test]
fn unrequested_contact_metadata_receipt_retires_instead_of_looping_in_recovery() {
    let (_temp, core) = pin_fixture();
    let record = wechat_protocol::wire::decode_contact_record(
        &direct_contact(u64::from(u32::MAX), 259, false).payload,
    )
    .unwrap();
    let receipt = MetadataReceipt {
        body: ReceiptBody::Contacts {
            requested: vec!["other".into()],
            reply: MetadataReply {
                value: ContactLookup {
                    contacts: vec![record],
                    results: vec![0],
                },
                raw: vec![],
            },
        },
        received_at: Some(100),
    };
    core.store
        .stage_metadata(
            "one",
            "unrequested-contact",
            &core
                .vault
                .seal(
                    "one",
                    "metadata:unrequested-contact",
                    &serde_json::to_vec(&receipt).unwrap(),
                )
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        core.apply_metadata_receipt("one", "unrequested-contact", false)
            .unwrap_err()
            .to_string(),
        "unrequested_metadata_identity"
    );
    assert!(core.store.pending_metadata("one").unwrap().is_empty());
    assert_eq!(core.recover_metadata("one").unwrap(), 0);
    assert_eq!(
        core.store
            .retention_step("one", wechat_store::unix_seconds(), 0)
            .unwrap()
            .runtime_removed,
        1
    );
    assert!(core
        .store
        .runtime("one", "metadata-receipt:unrequested-contact")
        .unwrap()
        .is_none());
}
#[test]
fn received_direct_mute_is_saved_before_event_and_replay_preserves_newer_state() {
    let (_temp, core) = super::super::groups::tests::fixture();
    let baseline = direct_contact(u64::from(u32::MAX), 259, false);
    core.apply_sync_command("one", &baseline, "baseline", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
    let muted = direct_contact(0x200, 0x200, false);
    core.apply_sync_command("one", &muted, "mute", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), true);
    let contacts = core
        .profile_reader("one")
        .unwrap()
        .contacts(&Default::default())
        .unwrap();
    let contact = contacts
        .items
        .iter()
        .find(|c| c.username == "peer")
        .unwrap();
    assert_eq!(contact.raw_fields["flag"], SqlValue::Integer("771".into()));
    assert!(core.store.runtime("one", "mute").unwrap().is_some());
    assert!(core
        .store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|event| event.kind == "contacts.updated" && event.data["contactId"] == "peer"));
    core.apply_sync_command("one", &direct_contact(0x200, 0, false), "unmute", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
    core.apply_sync_command("one", &muted, "mute", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
    core.store
        .put_runtime("one", "contact-mute:interrupted-mute", b"1")
        .unwrap();
    core.apply_sync_command("one", &muted, "interrupted-mute", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
    let contacts = core
        .profile_reader("one")
        .unwrap()
        .contacts(&Default::default())
        .unwrap();
    assert_eq!(
        contacts
            .items
            .iter()
            .find(|c| c.username == "peer")
            .unwrap()
            .raw_fields["flag"],
        SqlValue::Integer("259".into())
    );
}
#[test]
fn unresolved_or_legacy_direct_flag_controls_do_not_overwrite_saved_preferences() {
    let (_temp, core) = super::super::groups::tests::fixture();
    for (receipt, command) in [
        ("controlled-mute", direct_contact(0x200, 0x200, true)),
        ("other-mask", direct_contact(0x201, 0x201, false)),
        ("legacy-mute", direct_contact(0x200, 0x200, false)),
    ] {
        if receipt == "legacy-mute" {
            core.store
                .put_runtime("one", "contact-fields:legacy-mute", b"1")
                .unwrap();
        }
        // Acknowledged without applying the uncertain mute; a background
        // lookup supplies the current value.
        core.apply_sync_command("one", &command, receipt, "live")
            .unwrap();
        assert!(direct_muted(&core).is_null());
        assert!(core.store.runtime("one", receipt).unwrap().is_some());
        assert!(core.remark_refresh_pending("one", "peer").unwrap());
    }
}
#[test]
fn uncertain_mute_suppresses_notifications_until_a_newer_known_update() {
    let (_temp, core) = super::super::groups::tests::fixture();
    assert_eq!(direct_muted(&core), false);
    let unresolved = direct_contact(0x200, 0x200, true);
    core.apply_sync_command("one", &unresolved, "uncertain", "contact_sync")
        .unwrap();
    assert!(direct_muted(&core).is_null());
    core.apply_sync_command(
        "one",
        &direct_contact(0x200, 0, false),
        "fresh",
        "contact_sync",
    )
    .unwrap();
    assert_eq!(direct_muted(&core), false);
    core.apply_sync_command("one", &unresolved, "uncertain", "contact_sync")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
    // An unknown field control also prevents stale saved flags becoming a
    // known unmuted state, without replacing the original profile flag.
    let raw = p::message(&[p::uint(1, 999)]).unwrap();
    let info = p::message(&[p::uint(3, 1), p::bytes(4, &raw)]).unwrap();
    let control = p::message(&[p::uint(1, 1), p::bytes(2, &info)]).unwrap();
    let mut command = direct_contact(u64::from(u32::MAX), 3, false);
    command.payload.extend(p::bytes(89, &control));
    core.apply_sync_command("one", &command, "unknown-control", "contact_sync")
        .unwrap();
    assert!(direct_muted(&core).is_null());
    let record = wechat_protocol::wire::decode_contact_record(
        &direct_contact(u64::from(u32::MAX), 3, false).payload,
    )
    .unwrap();
    core.invalidate_contact_notifications("one", &record, "lookup")
        .unwrap();
    let patch = contact_patch(&record).unwrap();
    core.settle_contact_notifications("one", &record, &patch, false, "lookup")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
}
#[test]
fn a_background_lookup_keeps_a_controlled_flag_and_the_mute_stays_uncertain() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    // The pushed update controls the flag (field 8), so it is acknowledged
    // without applying the mute and an exact lookup is queued.
    let controlled = direct_contact(u64::from(u32::MAX), 3 | 0x200, true);
    core.apply_sync_command("one", &controlled, "pushed", "contact_sync")
        .unwrap();
    assert!(direct_muted(&core).is_null());
    assert!(core.remark_refresh_pending("one", "peer").unwrap());
    struct CurrentContact(Vec<u8>);
    impl crate::upstream::Upstream for CurrentContact {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            assert_eq!(ids, ["peer"]);
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &self.0),
                p::uint(4, 0),
            ])
        }
    }
    // The lookup reply carries the same control. Without the stored field
    // versions the official client compares, its flag can't be ordered, so
    // the saved flag is kept, as the official client does when its stored
    // version is at least the reply's. The mute stays uncertain, which
    // keeps notifications suppressed, and the lookup is done.
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(CurrentContact(controlled.payload.clone()));
    assert_eq!(core.refresh_contact_remarks("one", true).unwrap(), 1);
    assert!(direct_muted(&core).is_null());
    assert!(!core.remark_refresh_pending("one", "peer").unwrap());
    assert!(core
        .store
        .runtime("one", "contact-notifications-unresolved:peer")
        .unwrap()
        .is_some());
}
#[test]
fn missing_flag_baseline_is_not_overwritten_by_an_old_incomplete_mute() {
    let (_temp, core) = super::super::groups::tests::fixture();
    let (loc, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &loc,
        &keys,
        &ContactProjection {
            username: "peer".into(),
            fields: [("flag".into(), SqlValue::Null)].into_iter().collect(),
        },
        &core.write_options("one", "incomplete").unwrap(),
    )
    .unwrap();
    let command = direct_contact(0x200, 0x200, false);
    core.apply_sync_command("one", &command, "incomplete-mute", "live")
        .unwrap();
    assert!(direct_muted(&core).is_null());
    core.apply_sync_command(
        "one",
        &direct_contact(u64::from(u32::MAX), 3, false),
        "fresh-contact",
        "live",
    )
    .unwrap();
    core.apply_sync_command("one", &command, "incomplete-mute", "live")
        .unwrap();
    assert_eq!(direct_muted(&core), false);
}
#[test]
fn partial_masks_do_not_replace_flags_or_hide_independent_group_fields() {
    let raw = p::message(&[
        p::bytes(1, &p::bytes(1, b"synthetic@chatroom")),
        p::uint(7, 3),
        p::uint(8, 1),
        p::uint(17, 0),
        p::uint(85, 2),
    ])
    .unwrap();
    let record = wechat_protocol::wire::decode_contact_record(&raw).unwrap();
    let patch = contact_patch(&record).unwrap();
    assert!(!patch.fields.contains_key("flag"));
    assert!(!patch.fields.contains_key("local_type"));
    assert_eq!(
        patch.fields["chat_room_notify"],
        SqlValue::Integer("0".into())
    );
    assert_eq!(
        patch.fields["is_in_chat_room"],
        SqlValue::Integer("2".into())
    );
}
#[test]
fn project_metadata_roster_clears_stale_pinyin_only_on_nickname_change() {
    let (_temp, core) = super::super::groups::tests::fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-roster-pinyin").unwrap();
    for (user, nick, init, qp) in [
        ("peer", "张伟", "ZW", "zhangwei"),
        ("other", "陈明", "CM", "chenming"),
    ] {
        let mut fields = RawFields::new();
        fields.insert("nick_name".into(), SqlValue::Text(nick.into()));
        fields.insert("pin_yin_initial".into(), SqlValue::Text(init.into()));
        fields.insert("quan_pin".into(), SqlValue::Text(qp.into()));
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &ContactProjection {
                username: user.into(),
                fields,
            },
            &options,
        )
        .unwrap();
    }
    let room = "roster@chatroom";
    let raw = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::uint(3, 1),
        p::bytes(
            4,
            &p::message(&[
                p::uint(1, 3),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"peer"),
                        p::bytes(2, "张伟".as_bytes()),
                        p::uint(6, 1),
                    ])
                    .unwrap(),
                ),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"other"),
                        p::bytes(2, "安娜".as_bytes()),
                        p::uint(6, 1),
                    ])
                    .unwrap(),
                ),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"new_member"),
                        p::bytes(2, "李雷".as_bytes()),
                        p::uint(6, 1),
                    ])
                    .unwrap(),
                ),
            ])
            .unwrap(),
        ),
        p::bytes(5, b"peer"),
        p::uint(6, 3),
        p::bytes(7, &p::bytes(1, b"peer")),
        p::bytes(7, &p::bytes(1, b"other")),
        p::bytes(7, &p::bytes(1, b"new_member")),
    ])
    .unwrap();
    let reply = MetadataReply {
        value: wechat_protocol::wire::decode_room(&raw, room).unwrap(),
        raw,
    };
    core.project_metadata_roster(&location, &keys, &reply, &options, true)
        .unwrap();
    let reader = core.profile_reader_owned("one").unwrap();
    // Unchanged nickname preserves stored server pinyin.
    let peer = reader.contact("peer").unwrap();
    assert_eq!(
        peer.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text("zhangwei".into()))
    );
    assert_eq!(
        peer.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text("ZW".into()))
    );
    // Changed nickname clears stale pinyin so sorting derives from the new name.
    let other = reader.contact("other").unwrap();
    assert_eq!(other.nickname.as_deref(), Some("安娜"));
    assert_eq!(
        other.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(
        other.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text(String::new()))
    );
    // New CGI 551 member row leaves pinyin columns NULL (no synthetic writes).
    let added = reader.contact("new_member").unwrap();
    assert_eq!(added.nickname.as_deref(), Some("李雷"));
    assert_eq!(added.raw_fields.get("quan_pin"), Some(&SqlValue::Null));
    assert_eq!(
        added.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Null)
    );
}
