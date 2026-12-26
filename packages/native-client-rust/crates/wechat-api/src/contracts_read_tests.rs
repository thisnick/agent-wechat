use super::*;
#[test]
fn location_is_additive_and_names_its_coordinate_system() {
    let mut value = serde_json::json!({"id":"pin","accountId":"a","threadId":"t","serverId":"42",
        "senderId":"u","type":48,"direction":"incoming","body":"[Location]",
        "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
    let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert!(old.location.is_none());
    value["location"] = serde_json::json!({"latitude":12.5,"longitude":-45.25,"wechatLatitude":12.5,"wechatLongitude":-45.25,"name":"Example park","address":null,"scale":-2,"mapType":"supplied","poiId":null,"coordinateSystem":"wgs84"});
    let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["location"],
        value["location"]
    );
    value["location"]["coordinateSystem"] = serde_json::json!("unknown");
    assert!(serde_json::from_value::<NativeMessage>(value).is_err());
}
#[test]
fn chat_history_is_additive_and_round_trips_nested_items() {
    let mut value = serde_json::json!({"id":"fwd","accountId":"a","threadId":"t","serverId":"42",
        "senderId":"u","type":49,"appMessageType":19,"direction":"incoming","body":"[Chat History] Team",
        "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
    let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert!(old.chat_history.is_none());
    value["chatHistory"] = serde_json::json!({"title":"Team","truncated":false,"items":[
        {"id":"0","kind":"image","dataType":2,"senderName":"Alice","advertisedByteLength":2048},
        {"id":"1","kind":"chat_history","dataType":17,"title":"Inner","items":[{"id":"1_0","kind":"text","dataType":1,"text":"hi"}]},
        {"id":"2","kind":"chat_history","dataType":17,"unavailable":"depth_limit"}]});
    let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["chatHistory"],
        value["chatHistory"]
    );
    value["chatHistory"]["items"][0]["kind"] = serde_json::json!("hologram");
    assert!(serde_json::from_value::<NativeMessage>(value).is_err());
}
#[test]
fn message_contract_keeps_embedded_quote_content_without_an_original_local_id() {
    let value = serde_json::json!({"id":"reply","accountId":"a","threadId":"t","serverId":"42",
        "senderId":"u","type":49,"appMessageType":57,"direction":"incoming","body":"Current comment",
        "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[],
        "quote":{"serverId":"18446744073709551615","type":49,"state":"embedded","senderId":"other",
            "direction":"incoming","appMessageType":5,"embeddedText":"[Link] Article\nhttps://example.com/article","embeddedImage":false}});
    let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    let result = serde_json::to_value(parsed).unwrap();
    assert_eq!(result["quote"], value["quote"]);
    assert!(result["quote"].get("id").is_none());
    let mut suppressed = value;
    suppressed["quote"] =
        serde_json::json!({"serverId":"18446744073709551615","type":49,"state":"recalled"});
    let parsed: NativeMessage = serde_json::from_value(suppressed).unwrap();
    let result = serde_json::to_value(parsed).unwrap();
    assert_eq!(result["body"], "Current comment");
    assert_eq!(result["quote"]["state"], "recalled");
    assert!(result["quote"]["embeddedText"].is_null());
}
#[test]
fn thread_read_rejects_retired_message_selection_instead_of_broadening_it() {
    assert!(serde_json::from_value::<NativeReadRequest>(
        serde_json::json!({"expectedVersion":"v"})
    )
    .is_ok());
    for field in ["messageIds", "throughMessageId"] {
        let mut value = serde_json::json!({"expectedVersion":"v"});
        value[field] = serde_json::json!("retired-boundary");
        assert!(serde_json::from_value::<NativeReadRequest>(value).is_err());
    }
}
#[test]
fn message_security_is_additive_and_round_trips() {
    let mut value = serde_json::json!({"id":"link","accountId":"a","threadId":"t","serverId":"42",
        "senderId":"u","type":49,"appMessageType":5,"direction":"incoming","body":"[Link] Clip",
        "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
    let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert!(old.security.is_none());
    value["security"] = serde_json::json!({"foldReduce":1,"blockRange":0,"riskFileFlag":0});
    let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["security"],
        value["security"]
    );
}
