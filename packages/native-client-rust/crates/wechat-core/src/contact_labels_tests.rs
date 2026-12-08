use super::*;
use wechat_protocol::{protobuf as p, wire::SyncCommand};

/// A pushed ModContact for "peer" with a label list in field 61 and, when
/// `controlled`, a field 89 control naming field 61.
fn push(list: &str, controlled: bool) -> SyncCommand {
    push_record(Some(list), controlled)
}

/// The same record with field 61 left out entirely when `list` is `None`.
fn push_record(list: Option<&str>, controlled: bool) -> SyncCommand {
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, b"peer")),
        p::bytes(2, &p::bytes(1, b"Peer nickname")),
    ];
    if let Some(list) = list {
        fields.push(p::bytes(61, list.as_bytes()));
    }
    if controlled {
        let control = p::message(&[
            p::uint(1, 1),
            p::uint(2, 7),
            p::uint(3, 1),
            p::bytes(4, &p::uint(1, 61)),
        ])
        .unwrap();
        fields.push(p::bytes(
            89,
            &p::message(&[p::uint(1, 1), p::bytes(2, &control)]).unwrap(),
        ));
    }
    SyncCommand {
        id: 2,
        payload: p::message(&fields).unwrap(),
    }
}

/// Answers the label list request with a reply written out by hand in the
/// Linux 4.1.13.26 layout: {1: {1: 0}, 2: 2, 3: {1: "b", 2: 2}, 3: {1: "a2", 2: 1}}.
struct LabelList;
impl crate::upstream::Upstream for LabelList {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        assert_eq!(request.cgi, 639);
        Ok(b"\x0a\x02\x08\x00\x10\x02\x1a\x05\x0a\x01b\x10\x02\x1a\x06\x0a\x02a2\x10\x01".to_vec())
    }
}

fn saved_list(core: &Core) -> Option<String> {
    let contact = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    wechat_profile::contact_label_list(&contact).unwrap()
}

#[test]
fn a_pushed_label_list_is_saved_and_an_unknown_label_fetches_the_list() {
    let (_temp, mut core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &push(",1,2", false), "labels-1", "live")
        .unwrap();
    // Saved verbatim, leading empty segment included, as the official client does.
    assert_eq!(saved_list(&core).as_deref(), Some(",1,2"));
    assert!(core.contact_label_refresh("one").is_some());

    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(LabelList);
    assert!(core.refresh_due_contact_labels("one", None).unwrap());
    assert!(core.contact_label_refresh("one").is_none());
    let rows = core
        .profile_reader_owned("one")
        .unwrap()
        .contact_labels()
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|label| (label.id, label.name.as_str(), label.sort_order))
            .collect::<Vec<_>>(),
        vec![(2, "b", 0), (1, "a2", 1)]
    );
    // Known labels now: a later list naming them queues nothing.
    core.apply_sync_command("one", &push("1", false), "labels-2", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("1"));
    assert!(core.contact_label_refresh("one").is_none());
    // Nothing is queued: nothing is fetched.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
}

#[test]
fn a_version_controlled_label_list_is_left_to_the_exact_lookup() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &push("1,2", true), "labels-controlled", "live")
        .unwrap();
    assert_eq!(saved_list(&core), None);
    assert!(core.contact_label_refresh("one").is_none());
}

#[test]
fn a_refresh_queued_before_logout_is_dropped_without_fetching() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.queue_contact_label_refresh("one");
    core.store
        .put_runtime("one", "logout-epoch", b"later-generation")
        .unwrap();
    // The fixture's upstream would fail the request; it is never asked.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
    assert!(core.contact_label_refresh("one").is_none());
}

#[test]
fn a_label_list_that_cannot_be_saved_never_holds_the_contact_update() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // A control character: refused by the profile writer.
    core.apply_sync_command("one", &push("1\n2", false), "labels-bad", "live")
        .unwrap();
    assert!(core.store.runtime("one", "labels-bad").unwrap().is_some());
    assert_eq!(saved_list(&core), None);
    // The contact's other fields are saved.
    let contact = core
        .profile_reader_owned("one")
        .unwrap()
        .contact("peer")
        .unwrap();
    assert_eq!(contact.nickname.as_deref(), Some("Peer nickname"));
}

#[test]
fn a_new_trigger_keeps_a_retry_delay_already_running() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.queue_contact_label_refresh("one");
    // The fixture's upstream refuses the request: the job waits with a delay.
    assert!(!core.refresh_due_contact_labels("one", None).unwrap());
    let waiting = core.contact_label_refresh("one").unwrap();
    assert_eq!(waiting.attempts, 1);
    assert!(waiting.not_before > 0);
    assert!(waiting.last_error.is_some());
    core.queue_contact_label_refresh("one");
    let kept = core.contact_label_refresh("one").unwrap();
    assert_eq!((kept.id, kept.attempts), (waiting.id, 1));
    assert_eq!(kept.not_before, waiting.not_before);
}

#[test]
fn a_record_without_field_61_clears_the_contacts_labels() {
    // The official converter copies field 61 unconditionally, so a contact
    // WeChat sends back after its labels were cleared carries none.
    let (_temp, core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &push("1,2", false), "labels-set", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some("1,2"));
    core.apply_sync_command("one", &push_record(None, false), "labels-cleared", "live")
        .unwrap();
    assert_eq!(saved_list(&core).as_deref(), Some(""));
}
