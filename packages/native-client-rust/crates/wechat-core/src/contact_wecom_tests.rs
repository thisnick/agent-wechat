use super::*;
use std::collections::HashMap;
use std::sync::Mutex;
use wechat_profile::{ContactProjection, SqlValue};
use wechat_protocol::protobuf as p;

/// The WeCom details the profile saved for one person.
fn saved(core: &Core, username: &str) -> Option<OpenImContactDetails> {
    core.profile_reader_owned("one")
        .unwrap()
        .openim_details(username)
        .unwrap()
}

fn base(code: i32) -> Vec<u8> {
    p::message(&[p::bytes(1, &p::int32(1, code))]).unwrap()
}

/// A WeCom server: answers CGI 881 with a made-up record, 667, 243 and 853
/// with the configured codes, and records every request. `lost` loses the
/// reply of that CGI, as a dropped connection would.
#[derive(Default)]
struct WecomServer {
    calls: Mutex<Vec<String>>,
    bodies: Mutex<HashMap<u16, Vec<u8>>>,
    lookup_code: i32,
    add_code: i32,
    verify_code: i32,
    lost: Option<u16>,
}

impl crate::upstream::Upstream for WecomServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(&self, _: &mut AccountState, request: &ContactRpc) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push(request.cgi.to_string());
        self.bodies
            .lock()
            .unwrap()
            .insert(request.cgi, request.body.clone());
        if self.lost == Some(request.cgi) {
            bail!("response lost");
        }
        Ok(base(match request.cgi {
            667 => self.add_code,
            243 => self.verify_code,
            853 => 0,
            other => panic!("unexpected CGI {other}"),
        }))
    }
    fn lookup_openim_contact_raw(
        &self,
        _: &mut AccountState,
        username: &str,
        room: Option<&str>,
        ticket: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push(format!(
            "881 {username} room={} ticket={}",
            room.unwrap_or("-"),
            ticket.unwrap_or("-")
        ));
        if self.lost == Some(881) {
            bail!("response lost");
        }
        if self.lookup_code != 0 {
            return p::message(&[p::int32(1, self.lookup_code)]);
        }
        let record = p::message(&[
            p::bytes(1, username.as_bytes()),
            p::bytes(2, b"Ann"),
            p::uint(3, 0),
            p::bytes(13, b"fresh-ticket"),
            p::uint(15, 2),
            p::bytes(17, b"finder-example"),
        ])?;
        p::message(&[p::int32(1, 0), p::bytes(2, &record)])
    }
}

fn serve(core: &mut Arc<Core>, server: WecomServer) -> Arc<WecomServer> {
    let server = Arc::new(server);
    Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    server
}

fn calls(server: &WecomServer) -> Vec<String> {
    server.calls.lock().unwrap().clone()
}

fn body(server: &WecomServer, cgi: u16) -> Vec<p::Field> {
    p::decode(&server.bodies.lock().unwrap()[&cgi]).unwrap()
}

fn text(fields: &[p::Field], number: u32) -> String {
    String::from_utf8(p::data(fields, number).unwrap().to_vec()).unwrap()
}

/// A sealed `recipientRef` for `username`, as a search (scene 14) or a card
/// (scene 17) returns one.
fn reference(core: &Core, username: &str, ticket: &str, scene: u32) -> String {
    let recipient = Recipient {
        target: ContactRequestTarget {
            username: username.into(),
            ticket: ticket.into(),
            scene,
        },
        query: username.into(),
        session: digest(&core.account_state("one").unwrap().session_key),
        epoch: core.store.runtime("one", "logout-epoch").unwrap(),
        expires: wechat_store::unix_seconds() + 600,
    };
    let sealed = core
        .vault
        .seal(
            "one",
            "contact-recipient",
            &serde_json::to_vec(&recipient).unwrap(),
        )
        .unwrap();
    URL_SAFE_NO_PAD.encode(sealed)
}

fn send(recipient_ref: String, privacy: Option<ContactPrivacySettings>) -> ContactMutation {
    ContactMutation::SendRequest {
        recipient_ref,
        message: "Hello from the lab".into(),
        privacy,
    }
}

fn hide(chats_only: bool, hide_my_posts: bool, hide_their_posts: bool) -> ContactPrivacySettings {
    ContactPrivacySettings {
        chats_only,
        hide_my_posts,
        hide_their_posts,
    }
}

/// Run an admitted operation as the account worker does.
async fn execute(core: &Arc<Core>, op: &Operation) -> Result<()> {
    let guard = core.lock_account("one").await.unwrap();
    let worker = core.clone();
    let id = op.id.clone();
    tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        worker.execute_contact("one", &id, &mut permit)
    })
    .await
    .unwrap()
}

fn stored(core: &Core, op: &Operation) -> wechat_store::StoredContactMutation {
    core.store.contact_mutation("one", &op.id).unwrap()
}

fn save_friend(core: &Core, username: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fields = [
        ("local_type", SqlValue::Integer("5".into())),
        ("flag", SqlValue::Integer("1".into())),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: username.into(),
            fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        },
        &core.write_options("one", "wecom-test").unwrap(),
    )
    .unwrap();
}

fn admission_error(core: &Core, action: ContactMutation) -> anyhow::Error {
    match core.admit_contact("one", action, "refused") {
        Ok(_) => panic!("admission is refused"),
        Err(error) => error,
    }
}

#[tokio::test]
async fn group_search_finds_a_wecom_member_saves_the_row_and_returns_a_reference() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let found = core
        .search_contacts("one", "member-a@openim", Some("team@chatroom"))
        .await
        .unwrap();
    assert_eq!(
        calls(&server),
        ["881 member-a@openim room=team@chatroom ticket=-"]
    );
    assert_eq!(found["source"], "wecom");
    assert_eq!(found["displayName"], "Ann");
    assert!(found["contactId"].is_null());
    let details = saved(&core, "member-a@openim").unwrap();
    assert_eq!((details.local_type, details.sex), (6, 2));
    let state = core.account_state("one").unwrap();
    let recipient = core
        .recipient("one", found["recipientRef"].as_str().unwrap(), &state)
        .unwrap();
    assert_eq!(
        (
            recipient.target.username.as_str(),
            recipient.target.ticket.as_str(),
            recipient.target.scene
        ),
        ("member-a@openim", "fresh-ticket", 14)
    );
    // The ticket only travels sealed.
    assert!(!found.to_string().contains("fresh-ticket"));
}

#[tokio::test]
async fn search_without_a_group_uses_the_saved_ticket_or_asks_for_context() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let error = core
        .search_contacts("one", "member-b@openim", None)
        .await
        .unwrap_err();
    assert!(codes::WECOM_CONTEXT_REQUIRED.is_in(&error));
    assert!(calls(&server).is_empty());

    core.search_contacts("one", "member-b@openim", Some("team@chatroom"))
        .await
        .unwrap();
    let found = core
        .search_contacts("one", "member-b@openim", None)
        .await
        .unwrap();
    assert_eq!(
        calls(&server)[1],
        "881 member-b@openim room=- ticket=fresh-ticket"
    );
    assert!(found["recipientRef"].is_string());

    let error = core
        .search_contacts("one", "wxid_example", Some("team@chatroom"))
        .await
        .unwrap_err();
    assert!(codes::WECOM_CONTACT_REQUIRED.is_in(&error));
    let error = core
        .search_contacts("one", "member-b@openim", Some("team@im.chatroom"))
        .await
        .unwrap_err();
    assert!(codes::ORDINARY_GROUP_REQUIRED.is_in(&error));
    assert_eq!(calls(&server).len(), 2);
}

#[tokio::test]
async fn a_refused_lookup_is_a_discovery_rejection() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        WecomServer {
            lookup_code: -4,
            ..Default::default()
        },
    );
    let error = core
        .search_contacts("one", "member-c@openim", Some("team@chatroom"))
        .await
        .unwrap_err();
    assert!(codes::CONTACT_DISCOVERY_REJECTED.is_in(&error));
    assert_eq!(calls(&server).len(), 1);
    assert!(saved(&core, "member-c@openim").is_none());
}

#[test]
fn wecom_cards_get_a_reference_with_their_antispam_ticket_or_ticket() {
    let (_temp, core) = super::super::super::groups::tests::fixture();
    let state = core.account_state("one").unwrap();
    let target = |xml: &str, kind: i64| {
        let card = crate::contact_cards::parse_contact_card_detail(kind, xml).unwrap();
        core.contact_card_recipient_ref("one", &card, xml)
            .map(|reference| core.recipient("one", &reference, &state).unwrap().target)
    };
    let card = target(
        "<msg username='card-a@openim' nickname='Chen' openimappid='app' ticket='card-ticket'/>",
        66,
    )
    .unwrap();
    assert_eq!(
        (card.username.as_str(), card.ticket.as_str(), card.scene),
        ("card-a@openim", "card-ticket", 17)
    );
    let card = target(
        "<msg username='card-a@openim' nickname='Chen' antispamticket='anti' ticket='card-ticket'/>",
        66,
    )
    .unwrap();
    assert_eq!(card.ticket, "anti");
    assert!(target("<msg username='card-a@openim' nickname='Chen'/>", 66).is_none());
    assert!(target(
        "<msg username='desk@kefu.openim' nickname='Desk' ticket='t'/>",
        67
    )
    .is_none());
    let personal = target("<msg username='wxid_card' antispamticket='p'/>", 42).unwrap();
    assert_eq!((personal.ticket.as_str(), personal.scene), ("p", 17));
}

#[tokio::test]
async fn a_direct_add_sends_only_667_and_settles_when_sync_saves_the_contact() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let action = send(reference(&core, "add-a@openim", "group-ticket", 14), None);
    let (op, _) = core.admit_contact("one", action, "wecom-add").unwrap();
    execute(&core, &op).await.unwrap();
    assert_eq!(calls(&server), ["667"]);
    let add = body(&server, 667);
    assert_eq!(
        (text(&add, 1), text(&add, 2)),
        ("add-a@openim".into(), "group-ticket".into())
    );
    let record = stored(&core, &op);
    assert_eq!(record.operation.state, "succeeded");
    let result = &record.operation.result;
    assert_eq!(result["wecomOutcome"], "added");
    assert_eq!(result["remoteOutcome"], "accepted");
    assert_eq!(result["peerId"], "add-a@openim");
    assert_eq!(result["profileProjection"], "awaiting_contact_sync");
    // Like Linux, nothing is written locally: no outgoing request row.
    assert!(matches!(
        core.profile_reader_owned("one")
            .unwrap()
            .contact_request("add-a@openim"),
        Err(wechat_profile::ProfileError::NotCached)
    ));
    save_friend(&core, "add-a@openim");
    core.settle_contact_relationship("one", "add-a@openim", true, "wecom-sync")
        .unwrap();
    let result = stored(&core, &op).operation.result;
    assert_eq!(result["profileProjection"], "complete");
    assert_eq!(result["relationship"], "contact");
}

#[tokio::test]
async fn a_card_request_looks_up_then_sends_243_only_after_667_asks_for_verification() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        WecomServer {
            add_code: openim::VERIFICATION_REQUIRED,
            ..Default::default()
        },
    );
    let action = send(
        reference(&core, "card-b@openim", "card-ticket", 17),
        Some(hide(false, false, true)),
    );
    let (op, _) = core.admit_contact("one", action, "wecom-verify").unwrap();
    execute(&core, &op).await.unwrap();
    assert_eq!(
        calls(&server),
        ["881 card-b@openim room=- ticket=card-ticket", "667", "243"]
    );
    assert!(saved(&core, "card-b@openim").is_some());
    assert_eq!(text(&body(&server, 667), 2), "card-ticket");
    let verify = body(&server, 243);
    assert_eq!(text(&verify, 2), "Hello from the lab");
    assert_eq!(text(&verify, 3), "card-ticket");
    assert_eq!(p::scalar(&verify, 4).unwrap(), 2);
    let record = stored(&core, &op);
    assert_eq!((record.phase.as_str(), record.step), ("succeeded", 2));
    let result = &record.operation.result;
    assert_eq!(result["wecomOutcome"], "request_sent");
    assert_eq!(result["profileProjection"], "complete");
    let receipts = core.load_contact_attempt(&record).unwrap().1;
    assert_eq!(receipts.wecom_replies.len(), 3);
    assert!(matches!(
        core.profile_reader_owned("one")
            .unwrap()
            .contact_request("card-b@openim"),
        Err(wechat_profile::ProfileError::NotCached)
    ));
}

#[tokio::test]
async fn a_refused_add_fails_with_its_code_and_sends_nothing_more() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        WecomServer {
            add_code: -34,
            ..Default::default()
        },
    );
    let action = send(reference(&core, "add-c@openim", "t", 14), None);
    let (op, _) = core.admit_contact("one", action, "wecom-refused").unwrap();
    execute(&core, &op).await.unwrap();
    assert_eq!(calls(&server), ["667"]);
    let record = stored(&core, &op);
    assert_eq!(record.operation.state, "failed");
    let result = &record.operation.result;
    assert_eq!(result["remoteOutcome"], "rejected");
    assert_eq!(result["serviceCode"], -34);
    assert!(result.get("wecomOutcome").is_none());
}

#[tokio::test]
async fn a_restart_with_a_step_under_way_needs_review_and_never_resends() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(
        &mut core,
        WecomServer {
            add_code: openim::VERIFICATION_REQUIRED,
            lost: Some(243),
            ..Default::default()
        },
    );
    // The 243 reply is lost: the request may have reached WeChat.
    let action = send(reference(&core, "lost-a@openim", "t", 14), None);
    let (op, _) = core.admit_contact("one", action, "wecom-lost").unwrap();
    assert!(execute(&core, &op).await.is_err());
    core.hold_contact("one", &op.id, None).unwrap();
    core.store.recover_contact_mutations("one").unwrap();
    core.repair_contact_mutations("one").unwrap();
    let record = stored(&core, &op);
    assert_eq!((record.phase.as_str(), record.step), ("needs_review", 1));
    assert_eq!(record.operation.result["remoteOutcome"], "unknown");
    assert_eq!(calls(&server), ["667", "243"]);
    assert!(execute(&core, &op).await.is_ok());
    assert_eq!(calls(&server), ["667", "243"]);

    // The daemon stopped after 667 asked for verification and before 243
    // began: the restart doesn't send 243.
    let action = send(reference(&core, "lost-b@openim", "t", 14), None);
    let (op, _) = core.admit_contact("one", action, "wecom-stopped").unwrap();
    let (attempt, _) = core.load_contact_attempt(&stored(&core, &op)).unwrap();
    let cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    assert!(core
        .store
        .begin_contact_step(
            "one",
            &op.id,
            0,
            &cipher,
            attempt.epoch.as_deref(),
            &attempt.owner
        )
        .unwrap());
    let receipts = Receipts {
        wecom_replies: vec![base(openim::VERIFICATION_REQUIRED)],
        ..Default::default()
    };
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
    let running = stored(&core, &op).operation;
    core.store
        .advance_contact_mutation(&running, "queued", 1)
        .unwrap();
    core.store.recover_contact_mutations("one").unwrap();
    core.repair_contact_mutations("one").unwrap();
    let record = stored(&core, &op);
    assert_eq!((record.phase.as_str(), record.step), ("needs_review", 1));
    assert_eq!(calls(&server), ["667", "243"]);
}

#[tokio::test]
async fn a_saved_final_reply_is_finished_by_repair_without_sending() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let action = send(reference(&core, "saved-a@openim", "t", 14), None);
    let (op, _) = core.admit_contact("one", action, "wecom-saved").unwrap();
    let (attempt, _) = core.load_contact_attempt(&stored(&core, &op)).unwrap();
    let cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    assert!(core
        .store
        .begin_contact_step(
            "one",
            &op.id,
            0,
            &cipher,
            attempt.epoch.as_deref(),
            &attempt.owner
        )
        .unwrap());
    let receipts = Receipts {
        wecom_replies: vec![base(0)],
        ..Default::default()
    };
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
    core.store.recover_contact_mutations("one").unwrap();
    core.repair_contact_mutations("one").unwrap();
    let record = stored(&core, &op);
    assert_eq!(record.phase, "succeeded");
    assert_eq!(record.operation.result["wecomOutcome"], "added");
    assert!(calls(&server).is_empty());
}

#[test]
fn wecom_requests_offer_only_hide_their_posts() {
    let (_temp, core) = super::super::super::groups::tests::fixture();
    for privacy in [hide(true, false, false), hide(false, true, true)] {
        let action = send(reference(&core, "privacy-a@openim", "t", 14), Some(privacy));
        assert!(codes::WECOM_PRIVACY_UNSUPPORTED.is_in(&admission_error(&core, action)));
    }
    for (privacy, flag) in [(None, 0), (Some(hide(false, false, true)), 2)] {
        let action = send(reference(&core, "privacy-a@openim", "t", 14), privacy);
        let key = format!("wecom-privacy-{flag}");
        let (op, _) = core.admit_contact("one", action, &key).unwrap();
        let (attempt, _) = core.load_contact_attempt(&stored(&core, &op)).unwrap();
        let verify = p::decode(&attempt.wecom.unwrap().verify.body).unwrap();
        assert_eq!(p::scalar(&verify, 4).unwrap(), flag);
    }
}

fn save_incoming_request(core: &Core, username: &str) -> Value {
    core.ensure_request_database("one", "wecom-test").unwrap();
    let input = wechat_profile::ContactRequestProjection {
        username: username.into(),
        encrypted_username: String::new(),
        message_type: 65,
        message: wechat_profile::ContactRequestMessage {
            server_id: "9001".into(),
            content: "Hi, it's Ann from Example Co".into(),
            timestamp: wechat_store::unix_seconds(),
            sender: false,
        },
        ticket: "incoming-ticket".into(),
        scene: 0,
        attention: true,
        waiting: false,
        aged: false,
    };
    let stage = wechat_profile::stage_contact_request_projection(None, &input).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_request_projection(
        &location,
        &keys,
        &stage,
        &core.write_options("one", "wecom-test").unwrap(),
    )
    .unwrap();
    let page = core
        .contact_requests("one", &ContactRequestQuery::default())
        .unwrap();
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["peerId"] == username)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn an_incoming_wecom_request_is_listed_and_accepted_with_853() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let request = save_incoming_request(&core, "asker-a@openim");
    assert_eq!(request["direction"], "incoming");
    assert_eq!(request["actionable"], true);
    assert!(!request.to_string().contains("incoming-ticket"));
    let accept = |privacy| ContactMutation::AcceptRequest {
        id: request["id"].as_str().unwrap().into(),
        expected_version: request["version"].as_str().unwrap().into(),
        privacy,
    };
    let error = admission_error(&core, accept(Some(hide(false, true, false))));
    assert!(codes::WECOM_PRIVACY_UNSUPPORTED.is_in(&error));

    let (op, _) = core
        .admit_contact(
            "one",
            accept(Some(hide(false, false, true))),
            "wecom-accept",
        )
        .unwrap();
    execute(&core, &op).await.unwrap();
    assert_eq!(calls(&server), ["853"]);
    let fields = body(&server, 853);
    assert_eq!(
        (text(&fields, 1), text(&fields, 2)),
        ("asker-a@openim".into(), "incoming-ticket".into())
    );
    assert_eq!(p::scalar(&fields, 3).unwrap(), 2);
    let result = stored(&core, &op).operation.result;
    assert_eq!(result["remoteOutcome"], "accepted");
    assert_eq!(result["profileProjection"], "awaiting_contact_sync");
    save_friend(&core, "asker-a@openim");
    core.settle_contact_relationship("one", "asker-a@openim", true, "wecom-accept-sync")
        .unwrap();
    assert_eq!(
        stored(&core, &op).operation.result["profileProjection"],
        "complete"
    );
}

#[test]
fn contact_reads_carry_gender_for_everyone() {
    let (_temp, core) = super::super::super::groups::tests::fixture();
    let contact = core.catalog_item("one", "contacts", "peer").unwrap();
    assert!(contact.get("gender").is_some_and(Value::is_null));
}

#[tokio::test]
async fn a_card_add_settles_at_its_last_step_when_sync_delivers_the_contact() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let action = send(reference(&core, "card-d@openim", "card-ticket", 17), None);
    let (op, _) = core
        .admit_contact("one", action, "wecom-card-added")
        .unwrap();
    execute(&core, &op).await.unwrap();
    assert_eq!(
        calls(&server),
        ["881 card-d@openim room=- ticket=card-ticket", "667"]
    );
    let record = stored(&core, &op);
    assert_eq!(record.step, 1);
    assert_eq!(
        record.operation.result["profileProjection"],
        "awaiting_contact_sync"
    );
    // Sync delivers the saved contact (command 400, flag bit 0).
    let friend = wechat_protocol::wire::SyncCommand {
        id: 400,
        payload: p::message(&[p::bytes(1, b"card-d@openim"), p::uint(3, 1)]).unwrap(),
    };
    core.apply_openim_command("one", &friend, "openim-card-d:0", "live")
        .unwrap();
    let record = stored(&core, &op);
    assert_eq!(
        (record.operation.state.as_str(), record.step),
        ("succeeded", 1)
    );
    assert_eq!(record.operation.result["profileProjection"], "complete");
}

#[tokio::test]
async fn a_stop_between_the_final_writes_is_finished_by_repair() {
    let (_temp, mut core) = super::super::super::groups::tests::fixture();
    let server = serve(&mut core, WecomServer::default());
    let action = send(reference(&core, "stop-a@openim", "t", 14), None);
    let (op, _) = core
        .admit_contact("one", action, "wecom-stop-final")
        .unwrap();
    let (attempt, _) = core.load_contact_attempt(&stored(&core, &op)).unwrap();
    let cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    assert!(core
        .store
        .begin_contact_step(
            "one",
            &op.id,
            0,
            &cipher,
            attempt.epoch.as_deref(),
            &attempt.owner
        )
        .unwrap());
    // 667 added the person: the final reply is saved.
    let receipts = Receipts {
        wecom_replies: vec![base(0)],
        ..Default::default()
    };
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
    // The first of the two final writes, as the finish now writes it, then
    // a stop before the terminal write.
    let mut running = stored(&core, &op).operation;
    running.result["profileProjection"] = serde_json::json!("pending");
    core.store
        .advance_contact_mutation(&running, "projecting", 0)
        .unwrap();
    core.store.recover_contact_mutations("one").unwrap();
    core.repair_contact_mutations("one").unwrap();
    let record = stored(&core, &op);
    assert_eq!(record.phase, "succeeded");
    assert_eq!(record.operation.result["wecomOutcome"], "added");
    assert_eq!(
        record.operation.result["profileProjection"],
        "awaiting_contact_sync"
    );
    assert!(calls(&server).is_empty(), "repair never sends");
}
