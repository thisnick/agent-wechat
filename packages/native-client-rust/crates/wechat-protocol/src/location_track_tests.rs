use super::*;
use crate::client::{AccountState, DeviceProfile};

fn test_state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap(),
        uin: 10001,
        own_username: "synthetic_b".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.example.test".into(),
        short_host: "short.example.test".into(),
    }
}

#[test]
fn static_location_xml_escapes_and_roundtrips() {
    let xml = build_static_location_xml(
        31.230416,
        121.473701,
        16,
        "People's Square & Park",
        "Central \"District\"",
        Some("poi_123"),
    )
    .unwrap();
    let parsed = parse_static_location(&xml).unwrap();
    assert!((parsed.latitude - 31.230416).abs() < 1e-5);
    assert_eq!(parsed.name.as_deref(), Some("People's Square & Park"));
    assert_eq!(parsed.poi_id.as_deref(), Some("poi_123"));
    assert!(build_static_location_xml(95.0, 120.0, 16, "Bad", "Addr", None).is_err());

    let fallback = build_static_location_xml(0.0, 0.0, 50, "", "", None).unwrap();
    assert!(fallback.contains("poiname=\"Location\""));
    assert!(fallback.contains("scale=\"20\""));
}

#[test]
fn poi_list_and_track_room_roundtrip() {
    let state = test_state();
    assert_eq!(ENTER_TRACK_ROOM_PATH, "/cgi-bin/micromsg-bin/jointrackroom");
    assert!(!encode_get_poi_list(&state, 31.23, 121.47, "coffee", 1, 1)
        .unwrap()
        .is_empty());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let poi = p::message(&[
        p::bytes(1, b"Central Park"),
        p::bytes(2, b"100 Main St"),
        double(3, 121.473701),
        double(4, 31.230416),
        p::bytes(5, b"1001"),
        p::bytes(14, b"bld_999"),
    ])
    .unwrap();
    let decoded = decode_get_poi_list(
        &p::message(&[p::bytes(1, &base_ok), p::bytes(3, &poi), p::uint(5, 1)]).unwrap(),
    )
    .unwrap();
    assert_eq!(decoded.items.len(), 1);
    assert_eq!(decoded.items[0].poi_id.as_deref(), Some("bld_999"));
    assert!(decoded.is_end);

    assert_eq!(
        canonical_track_room_chatname("wxid_b", "wxid_a"),
        "wxid_awxid_b"
    );
    assert_eq!(
        canonical_track_room_chatname("wxid_a", "123@chatroom"),
        "123@chatroom"
    );
    let enter_req = p::decode(&encode_enter_track_room(&state, "synthetic_a", 0).unwrap()).unwrap();
    assert_eq!(
        opt_str(&enter_req, 2).as_deref(),
        Some("synthetic_asynthetic_b")
    );
    assert_eq!(
        decode_enter_track_room(
            &p::message(&[p::bytes(1, &base_ok), p::bytes(2, b"tr_1")]).unwrap()
        )
        .unwrap(),
        "tr_1"
    );
    assert!(!encode_refresh_track_room(
        &state,
        &RefreshTrackRoomRequest {
            track_room_id: "tr_1".into(),
            latitude: 39.9,
            longitude: 116.4,
            heading: 90.0,
            timestamp: 1_700_000_000,
            refresh_type: 1,
        },
    )
    .unwrap()
    .is_empty());
    let pos = p::message(&[double(1, 39.9), double(2, 116.4), double(3, 45.0)]).unwrap();
    let user_pos = p::message(&[p::bytes(1, b"synthetic_a"), p::bytes(2, &pos)]).unwrap();
    let refreshed = decode_refresh_track_room(
        &p::message(&[
            p::bytes(1, &base_ok),
            p::uint(2, 1),
            p::bytes(3, &user_pos),
            p::uint(5, 5),
            p::uint(7, 2),
        ])
        .unwrap(),
        "tr_1",
    )
    .unwrap();
    assert_eq!(refreshed.online_user_count, 2);
    assert_eq!(refreshed.participants[0].username, "synthetic_a");
    assert!(!encode_exit_track_room(&state, "tr_1", 1)
        .unwrap()
        .is_empty());
    assert!(
        decode_exit_track_room(&p::message(&[p::bytes(1, &base_ok), p::uint(3, 1)]).unwrap())
            .unwrap()
    );
}
