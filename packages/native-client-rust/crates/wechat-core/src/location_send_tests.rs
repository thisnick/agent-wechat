//! Location pins sent through CGI 522: one submission per key, our own type-48
//! row once accepted, and the echo from another device merged into it.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::super::*;
use crate::LocationSendRequest;
use wechat_protocol::protobuf as p;

const OWN: &str = "synthetic_self";
/// Written by hand: the pin the request below must send.
const PIN: &str = "<msg><location x=\"37.774900\" y=\"-122.419400\" scale=\"16\" label=\"1 Main St\" poiname=\"Ferry &amp; Pier\" maptype=\"0\"/></msg>";

struct PinUpstream {
    accept: bool,
    sent: Mutex<Vec<(String, String)>>,
}

impl crate::upstream::Upstream for PinUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn send_location(
        &self,
        _: &mut AccountState,
        destination: &str,
        content: &str,
        _: u32,
        _: u32,
    ) -> Result<wechat_protocol::wire::TextSendResult> {
        self.sent
            .lock()
            .unwrap()
            .push((destination.into(), content.into()));
        Ok(wechat_protocol::wire::TextSendResult {
            accepted: self.accept,
            outer_code: 0,
            item_code: Some(if self.accept { 0 } else { -1 }),
            server_message_id: self.accept.then(|| "8000000000000000048".into()),
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
}

fn fixture(accept: bool) -> (tempfile::TempDir, Arc<Store>, Arc<Core>, Arc<PinUpstream>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let upstream = Arc::new(PinUpstream {
        accept,
        sent: Mutex::new(vec![]),
    });
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
    core.create_account("one").unwrap();
    let mut accepted = state();
    accepted.database_password = vec![7; 32];
    accepted.key_info = vec![8; 32];
    accepted.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(&[1; 16])),
        p::bytes(2, &p::buffer(&[2; 16])),
    ])
    .unwrap();
    core.test_managed_profile("one", &accepted).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, store, core, upstream)
}

fn pin(latitude: f64, name: &str) -> LocationSendRequest {
    LocationSendRequest::Location {
        thread_id: "peer".into(),
        latitude,
        longitude: -122.4194,
        coordinate_system: Default::default(),
        name: name.into(),
        address: Some("1 Main St".into()),
    }
}

async fn settled(store: &Store, id: &str) -> SendIntent {
    for _ in 0..1000 {
        let send = store.send("one", id).unwrap();
        if send.state == "failed" || send.local_message_id.is_some() {
            return send;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the send did not settle");
}

#[tokio::test]
async fn a_pin_is_sent_once_and_saved_to_our_own_history() {
    let (_temporary, store, core, upstream) = fixture(true);
    let first = core
        .send_location("one", "pin-key", pin(37.7749, "Ferry & Pier"))
        .await
        .unwrap();
    // The same pin replays, also when its numbers carry digits that are not sent.
    let replay = core
        .send_location("one", "pin-key", pin(37.774_900_01, " Ferry & Pier "))
        .await
        .unwrap();
    assert_eq!(first.id, replay.id);
    for other in [pin(37.7750, "Ferry & Pier"), pin(37.7749, "Elsewhere")] {
        let error = core
            .send_location("one", "pin-key", other)
            .await
            .unwrap_err();
        assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&error), "{error:#}");
    }
    let sent = settled(&store, &first.id).await;
    assert_eq!(sent.state, "accepted");
    assert_eq!(
        *upstream.sent.lock().unwrap(),
        [("peer".to_owned(), PIN.to_owned())]
    );

    let id = sent.local_message_id.unwrap();
    let message = core.message("one", &id).unwrap();
    assert_eq!(message["type"], 48);
    assert_eq!(message["direction"], "outgoing");
    assert_eq!(message["location"]["latitude"], 37.7749);
    assert_eq!(message["location"]["longitude"], -122.4194);
    assert_eq!(message["location"]["name"], "Ferry & Pier");
    assert_eq!(message["location"]["address"], "1 Main St");

    // The echo of the same message adds no second row.
    let created = u32::try_from(
        chrono::DateTime::parse_from_rfc3339(message["createdAt"].as_str().unwrap())
            .unwrap()
            .timestamp(),
    )
    .unwrap();
    let echo = add(
        48,
        OWN,
        "peer",
        PIN.as_bytes(),
        8_000_000_000_000_000_048,
        created,
    );
    core.apply_sync_command("one", &echo, "pin-echo", "live")
        .unwrap();
    let page = core.messages("one", "peer", Some(10), None).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], id.as_str());
}

// The reference pair is an outside one, see `coordinates_tests.rs`.
#[tokio::test]
async fn a_pin_in_mainland_china_is_sent_as_gcj02_and_read_back_as_given() {
    use crate::LocationCoordinateSystem as System;
    let (_temporary, store, core, upstream) = fixture(true);
    let at = |latitude, longitude, coordinate_system| LocationSendRequest::Location {
        thread_id: "peer".into(),
        latitude,
        longitude,
        coordinate_system,
        name: "Palace".into(),
        address: None,
    };
    for (key, request) in [
        ("gps", at(39.911954, 116.377817, System::Wgs84)),
        ("map", at(39.913345, 116.384047, System::Gcj02)),
    ] {
        let send = core.send_location("one", key, request).await.unwrap();
        let sent = settled(&store, &send.id).await;
        let message = core
            .message("one", &sent.local_message_id.unwrap())
            .unwrap();
        let place = &message["location"];
        let near =
            |field: &str, expected: f64| (place[field].as_f64().unwrap() - expected).abs() < 3e-6;
        assert!(near("latitude", 39.911954) && near("longitude", 116.377817));
        assert!(near("wechatLatitude", 39.913345) && near("wechatLongitude", 116.384047));
        assert_eq!(place["coordinateSystem"], "wgs84");
    }
    let sent = upstream.sent.lock().unwrap();
    assert!(sent[0].1.contains("x=\"39.91334") && sent[0].1.contains("y=\"116.38404"));
    // Numbers given as GCJ-02 are sent as they are.
    assert!(sent[1].1.contains("x=\"39.913345\" y=\"116.384047\""));
}

#[tokio::test]
async fn a_refused_pin_fails_and_a_bad_one_is_never_queued() {
    let (_temporary, store, core, upstream) = fixture(false);
    let refused = core
        .send_location("one", "refused", pin(37.7749, "Pier"))
        .await
        .unwrap();
    let refused = settled(&store, &refused.id).await;
    assert_eq!(refused.state, "failed");
    assert_eq!(refused.error_code.as_deref(), Some("service_rejected"));
    assert_eq!(refused.service_code, Some(-1));
    assert!(refused.local_message_id.is_none());
    let to = |chat: &str| {
        let LocationSendRequest::Location {
            latitude,
            longitude,
            coordinate_system,
            name,
            address,
            ..
        } = pin(1.0, "Pier");
        LocationSendRequest::Location {
            thread_id: chat.into(),
            latitude,
            longitude,
            coordinate_system,
            name,
            address,
        }
    };
    for bad in [
        pin(90.5, "Pier"),
        pin(f64::NAN, "Pier"),
        pin(1.0, " "),
        pin(1.0, "a\nb"),
        to(""),
        to("two words"),
    ] {
        let error = core.send_location("one", "bad", bad).await.unwrap_err();
        assert!(codes::INVALID_LOCATION_REQUEST.is(&error), "{error:#}");
    }
    assert!(store.send_by_key("one", "bad").is_err());
    assert_eq!(upstream.sent.lock().unwrap().len(), 1);
}
