//! End-to-end simulator + hub tests for `Control::Inbound` quoted and partial-text replies.
use crate::{
    contract::{Control, InboundQuotePartial},
    test_hub::{TestHub, HUB_TOKEN, SETTLE_TIMEOUT},
};
use std::time::{Duration, Instant};
use wechat_api::contracts::{NativeMessage, NativePage, NativePageItem};

const MSG_TYPE_IMAGE: i32 = 3;
const MSG_TYPE_APP: i32 = 49;
const APP_SUBTYPE_QUOTE: i32 = 57;

fn inbound_control(
    peer: &str,
    body: &str,
    self_sent: bool,
    sender: Option<&str>,
    reply_to: Option<&str>,
    partial: Option<(&str, Option<u32>)>,
) -> Control {
    Control::Inbound {
        account: "personal".into(),
        peer: peer.into(),
        body: body.into(),
        self_sent,
        notify: true,
        sender: sender.map(str::to_owned),
        reply_to: reply_to.map(str::to_owned),
        partial: partial.map(|(text, occurrence)| InboundQuotePartial {
            text: text.into(),
            occurrence,
        }),
    }
}

async fn wait_messages<F>(hub: &TestHub, peer: &str, check: F) -> Vec<NativeMessage>
where
    F: Fn(&[NativeMessage]) -> bool,
{
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let page: NativePage<NativeMessage> = hub
            .client
            .get(format!("{}/threads/{peer}/messages?limit=50", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let items: Vec<NativeMessage> = page
            .items
            .into_iter()
            .filter_map(|item| match item {
                NativePageItem::Resource(message) => Some(message),
                NativePageItem::Tombstone(_) => None,
            })
            .collect();
        if check(&items) {
            return items;
        }
        assert!(
            Instant::now() < deadline,
            "messages in {peer} did not satisfy predicate; got {} items",
            items.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn assert_quote_validation_errors(
    hub: &TestHub,
    target_server_id: &str,
    count_before: usize,
) {
    let err = hub
        .engine
        .control(inbound_control(
            "sim_mei",
            "Missing reply_to",
            true,
            None,
            None,
            Some(("Tuesday", Some(0))),
        ))
        .unwrap_err();
    assert!(wechat_error::codes::INVALID_QUOTE_REFERENCE.is_in(&err));

    let err = hub
        .engine
        .control(inbound_control(
            "sim_mei",
            "Ambiguous excerpt",
            true,
            None,
            Some(target_server_id),
            Some(("Tuesday", None)),
        ))
        .unwrap_err();
    assert!(wechat_error::codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS.is_in(&err));

    let err = hub
        .engine
        .control(inbound_control(
            "sim_daniel",
            "Wrong thread",
            true,
            None,
            Some(target_server_id),
            None,
        ))
        .unwrap_err();
    assert!(wechat_error::codes::QUOTE_TARGET_UNAVAILABLE.is_in(&err));

    hub.engine
        .control(Control::ReceiveMedia {
            account: "personal".into(),
            peer: "sim_mei".into(),
            kind: "image".into(),
            sender: None,
            reply_to: None,
            self_sent: false,
        })
        .unwrap();
    let with_image = wait_messages(hub, "sim_mei", |items| items.len() > count_before).await;
    let image_server_id = with_image
        .iter()
        .find(|m| {
            m.server_id.as_deref() != Some(target_server_id) && m.message_type == MSG_TYPE_IMAGE
        })
        .and_then(|m| m.server_id.clone())
        .expect("seeded image message");
    let err = hub
        .engine
        .control(inbound_control(
            "sim_mei",
            "Quoting an image",
            true,
            None,
            Some(&image_server_id),
            None,
        ))
        .unwrap_err();
    assert!(wechat_error::codes::UNSUPPORTED_QUOTE_TYPE.is_in(&err));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inbound_partial_quote_uses_simulator_clock_and_projects_verified_excerpts() {
    let hub = TestHub::start("sim-inbound-partial-quote-", "personal").await;

    hub.engine
        .control(Control::Advance { seconds: 20 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "Let's meet Tuesday at 3pm near the station, or Tuesday at 5pm if the train is late",
            false,
            None,
            None,
            None,
        ))
        .unwrap();
    let initial = wait_messages(&hub, "sim_mei", |items| {
        items.iter().any(|m| {
            m.body
                .as_deref()
                .is_some_and(|b| b.contains("Tuesday at 5pm"))
        })
    })
    .await;
    let target = initial
        .iter()
        .find(|m| {
            m.body
                .as_deref()
                .is_some_and(|b| b.contains("Tuesday at 5pm"))
        })
        .unwrap();
    let target_server_id = target.server_id.clone().unwrap();

    assert_quote_validation_errors(&hub, &target_server_id, initial.len()).await;

    // Seed two self-sent partial-text quote replies on the simulator clock (Nov 14, 2023).
    hub.engine
        .control(Control::Advance { seconds: 20 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "5pm works much better — see you then!",
            true,
            None,
            Some(&target_server_id),
            Some(("Tuesday at 5pm", Some(0))),
        ))
        .unwrap();

    hub.engine
        .control(Control::Advance { seconds: 20 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "Station entrance?",
            true,
            None,
            Some(&target_server_id),
            Some(("Let's meet Tuesday", None)),
        ))
        .unwrap();

    let messages = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Station entrance?"))
    })
    .await;

    let middle = messages
        .iter()
        .find(|m| m.body.as_deref() == Some("5pm works much better — see you then!"))
        .expect("middle partial-quote reply projected");
    assert_eq!(middle.message_type, MSG_TYPE_APP);
    assert_eq!(middle.app_message_type, Some(APP_SUBTYPE_QUOTE));
    assert_eq!(middle.direction.as_deref(), Some("outgoing"));
    assert_eq!(
        middle.created_at.as_deref(),
        Some("2023-11-14T22:14:00+00:00")
    );
    let middle_quote = middle.quote.as_ref().expect("middle quote metadata");
    assert_eq!(middle_quote.server_id, target_server_id);
    assert_eq!(middle_quote.state.as_deref(), Some("embedded"));
    assert_eq!(middle_quote.sender_id.as_deref(), Some("sim_mei"));
    assert_eq!(middle_quote.sender_name.as_deref(), Some("Mei Chen"));
    let middle_partial = middle_quote
        .partial
        .as_ref()
        .expect("middle partial excerpt");
    assert_eq!(middle_partial.text, "Tuesday at 5pm");
    assert!(middle_partial.truncated_before);
    assert!(middle_partial.truncated_after);

    let prefix = messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Station entrance?"))
        .expect("prefix partial-quote reply projected");
    assert_eq!(prefix.message_type, MSG_TYPE_APP);
    assert_eq!(prefix.app_message_type, Some(APP_SUBTYPE_QUOTE));
    assert_eq!(prefix.direction.as_deref(), Some("outgoing"));
    assert_eq!(
        prefix.created_at.as_deref(),
        Some("2023-11-14T22:14:20+00:00")
    );
    let prefix_partial = prefix
        .quote
        .as_ref()
        .and_then(|q| q.partial.as_ref())
        .expect("prefix partial excerpt");
    assert_eq!(prefix_partial.text, "Let's meet Tuesday");
    assert!(!prefix_partial.truncated_before);
    assert!(prefix_partial.truncated_after);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inbound_quote_supports_incoming_full_and_second_occurrence() {
    let hub = TestHub::start("sim-inbound-incoming-quote-", "personal").await;

    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "Tuesday morning or Tuesday afternoon?",
            true,
            None,
            None,
            None,
        ))
        .unwrap();
    let dm_initial = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Tuesday morning or Tuesday afternoon?"))
    })
    .await;
    let dm_target = dm_initial
        .iter()
        .find(|m| m.body.as_deref() == Some("Tuesday morning or Tuesday afternoon?"))
        .and_then(|m| m.server_id.clone())
        .unwrap();

    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "Either works",
            false,
            None,
            Some(&dm_target),
            None,
        ))
        .unwrap();

    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            "sim_mei",
            "Actually the second one",
            false,
            None,
            Some(&dm_target),
            Some(("Tuesday", Some(1))),
        ))
        .unwrap();

    let dm_messages = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Actually the second one"))
    })
    .await;

    let full = dm_messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Either works"))
        .expect("incoming full quote projected");
    assert_eq!(full.direction.as_deref(), Some("incoming"));
    assert_eq!(
        full.created_at.as_deref(),
        Some("2023-11-14T22:13:40+00:00")
    );
    let full_quote = full.quote.as_ref().expect("full quote metadata");
    assert_eq!(full_quote.server_id, dm_target);
    assert!(full_quote.partial.is_none());

    let second = dm_messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Actually the second one"))
        .expect("second-occurrence partial quote projected");
    assert_eq!(second.direction.as_deref(), Some("incoming"));
    assert_eq!(
        second.created_at.as_deref(),
        Some("2023-11-14T22:13:50+00:00")
    );
    let second_partial = second
        .quote
        .as_ref()
        .and_then(|q| q.partial.as_ref())
        .expect("second partial excerpt");
    assert_eq!(second_partial.text, "Tuesday");
    assert!(second_partial.truncated_before);
    assert!(second_partial.truncated_after);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inbound_quote_supports_group_chats() {
    let hub = TestHub::start("sim-inbound-group-quote-", "personal").await;
    let seeded = hub
        .engine
        .control(Control::SeedGroups {
            account: "personal".into(),
            count: 1,
        })
        .unwrap();
    let room = seeded["groups"][0].as_str().unwrap().to_owned();

    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            &room,
            "Bring snacks and water for the hike",
            false,
            Some("sim_mei"),
            None,
            None,
        ))
        .unwrap();
    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            &room,
            "I will drive from downtown",
            true,
            None,
            None,
            None,
        ))
        .unwrap();

    let group_initial = wait_messages(&hub, &room, |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Bring snacks and water for the hike"))
            && items
                .iter()
                .any(|m| m.body.as_deref() == Some("I will drive from downtown"))
    })
    .await;
    let mei_group_id = group_initial
        .iter()
        .find(|m| m.body.as_deref() == Some("Bring snacks and water for the hike"))
        .and_then(|m| m.server_id.clone())
        .unwrap();
    let own_group_id = group_initial
        .iter()
        .find(|m| m.body.as_deref() == Some("I will drive from downtown"))
        .and_then(|m| m.server_id.clone())
        .unwrap();

    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            &room,
            "Got extra water",
            false,
            Some("sim_daniel"),
            Some(&mei_group_id),
            Some(("snacks and water", None)),
        ))
        .unwrap();
    hub.engine
        .control(Control::Advance { seconds: 10 })
        .unwrap();
    hub.engine
        .control(inbound_control(
            &room,
            "Can I ride along?",
            false,
            Some("sim_mei"),
            Some(&own_group_id),
            None,
        ))
        .unwrap();

    let group_messages = wait_messages(&hub, &room, |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Can I ride along?"))
    })
    .await;

    let member_reply = group_messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Got extra water"))
        .expect("group member partial quote projected");
    assert_eq!(member_reply.direction.as_deref(), Some("incoming"));
    assert_eq!(member_reply.sender_id.as_deref(), Some("sim_daniel"));
    assert_eq!(
        member_reply.created_at.as_deref(),
        Some("2023-11-14T22:13:50+00:00")
    );
    let member_quote = member_reply.quote.as_ref().expect("group member quote");
    assert_eq!(member_quote.server_id, mei_group_id);
    assert_eq!(member_quote.sender_id.as_deref(), Some("sim_mei"));
    assert_eq!(
        member_quote.partial.as_ref().map(|p| p.text.as_str()),
        Some("snacks and water")
    );

    let own_reply = group_messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Can I ride along?"))
        .expect("group incoming quote of own message projected");
    assert_eq!(own_reply.direction.as_deref(), Some("incoming"));
    assert_eq!(own_reply.sender_id.as_deref(), Some("sim_mei"));
    assert_eq!(
        own_reply.created_at.as_deref(),
        Some("2023-11-14T22:14:00+00:00")
    );
    let own_quote = own_reply.quote.as_ref().expect("own message quote");
    assert_eq!(own_quote.server_id, own_group_id);
    assert_eq!(own_quote.sender_id.as_deref(), Some("sim_personal"));
    assert!(own_quote.partial.is_none());
}
