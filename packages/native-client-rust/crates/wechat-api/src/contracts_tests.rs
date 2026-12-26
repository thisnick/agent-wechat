use super::*;

/// The generated TypeScript without doc comments and with whitespace
/// collapsed, so shape checks do not depend on documentation.
fn typescript_shapes() -> String {
    let mut text = typescript();
    while let Some(start) = text.find("/**") {
        let end = text[start..].find("*/").expect("closed doc comment") + start + 2;
        text.replace_range(start..end, "");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn thread_mute_contract_preserves_unknown_and_boolean_preferences() {
    let mut thread = serde_json::json!({"id":"peer","accountId":"one","peerId":"peer","kind":"direct","displayName":null,"unreadCount":0,"readStateVersion":"v","history":{}});
    assert!(serde_json::from_value::<NativeThread>(thread.clone())
        .unwrap()
        .muted
        .is_none());
    for value in [Value::Null, Value::Bool(false), Value::Bool(true)] {
        thread["muted"] = value.clone();
        let parsed: NativeThread = serde_json::from_value(thread.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap()["muted"], value);
    }
    thread["muted"] = serde_json::json!("false");
    assert!(serde_json::from_value::<NativeThread>(thread).is_err());
    assert!(typescript().contains("muted?: boolean | null"));
}

#[test]
fn thread_pin_contract_preserves_unknown_and_requires_a_boolean_desired_state() {
    let mut thread = serde_json::json!({"id":"peer","accountId":"one","peerId":"peer","kind":"direct","displayName":null,"unreadCount":0,"readStateVersion":"v","history":{}});
    assert!(serde_json::from_value::<NativeThread>(thread.clone())
        .unwrap()
        .pinned
        .is_none());
    for value in [Value::Null, Value::Bool(false), Value::Bool(true)] {
        thread["pinned"] = value.clone();
        let parsed: NativeThread = serde_json::from_value(thread.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap()["pinned"], value);
    }
    for value in [serde_json::json!("false"), serde_json::json!(1)] {
        thread["pinned"] = value;
        assert!(serde_json::from_value::<NativeThread>(thread.clone()).is_err());
    }
    for pinned in [false, true] {
        let input: NativeThreadPinRequest =
            serde_json::from_value(serde_json::json!({"pinned":pinned})).unwrap();
        assert_eq!(input.pinned, pinned);
    }
    for input in [
        serde_json::json!({}),
        serde_json::json!({"pinned":null}),
        serde_json::json!({"pinned":"false"}),
        serde_json::json!({"pinned":true,"toggle":true}),
    ] {
        assert!(serde_json::from_value::<NativeThreadPinRequest>(input).is_err());
    }
    let generated = typescript_shapes();
    assert!(generated.contains("pinned?: boolean | null"));
    assert!(generated.contains("NativeThreadPinRequest = { pinned: boolean, }"));
}

#[test]
fn peer_classification_contract_is_additive_and_keeps_unknown_values() {
    let mut contact = serde_json::json!({"id":"peer","username":"peer","displayName":null,"nickname":null,"remark":null,"alias":null,"relation":"unknown"});
    assert!(serde_json::from_value::<NativeContact>(contact.clone())
        .unwrap()
        .classification
        .is_none());
    contact["classification"] = serde_json::json!({"category":"business","namespace":"wechat","businessType":0,"businessKind":"official_account","openIm":null});
    let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
    assert_eq!(parsed.classification.unwrap().business_type, Some(0));
    contact["classification"]["category"] = serde_json::json!("unknown");
    contact["classification"]["businessType"] = Value::Null;
    let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
    assert_eq!(
        parsed.classification.unwrap().category,
        wechat_core::PeerCategory::Unknown
    );
    contact["classification"]["businessType"] = serde_json::json!("0");
    assert!(serde_json::from_value::<NativeContact>(contact).is_err());
    assert!(typescript().contains("classification?: PeerClassification"));
}

#[test]
fn contact_gender_and_wecom_details_are_typed() {
    let mut contact = serde_json::json!({"id":"p@openim","username":"p@openim","displayName":null,"nickname":null,"remark":null,"alias":null,"relation":"non_contact","gender":"female",
        "classification":{"category":"openim","namespace":"openim","businessType":null,"businessKind":null,"openIm":{"appId":null,"wordingId":null,"wordings":[],"applications":[],
        "customInfo":[{"title":"Phone","text":"+1 555 0100","iconUrl":null,"action":{"type":1,"url":null,"tel":"+15550100","mailTo":null,"name":null,"pagePath":null},"imageUrls":[]}],
        "channelsUsername":"finder-example"}}});
    let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
    assert_eq!(parsed.gender, Some(wechat_core::ContactGender::Female));
    let openim = parsed.classification.unwrap().open_im.unwrap();
    assert_eq!(openim.custom_info[0].action.as_ref().unwrap().kind, Some(1));
    contact["gender"] = serde_json::json!("other");
    assert!(serde_json::from_value::<NativeContact>(contact).is_err());
    let generated = typescript();
    assert!(generated.contains("gender: ContactGender | null"));
    assert!(generated.contains("groupId?: string"));
}

#[test]
fn wire_contract_rejects_numeric_remote_ids_and_bad_scope_shapes() {
    let payload = serde_json::json!({
        "id": "m",
        "accountId": "a",
        "threadId": "t",
        "serverId": 9007199254740992u64,
        "senderId": null,
        "type": 1,
        "direction": null,
        "body": null,
        "createdAt": null,
        "mentions": {"state": "unknown", "userIds": [], "self": null, "all": null, "source": null},
        "version": "1",
        "media": []
    });
    assert!(serde_json::from_value::<NativeMessage>(payload).is_err());
}

#[test]
fn recall_notice_is_optional_nullable_and_keeps_text() {
    for value in [
        serde_json::json!({"observedAt":"2026-10-23T00:00:00Z"}),
        serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":null}),
        serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":"Server notice"}),
    ] {
        assert!(serde_json::from_value::<NativeRecallInfo>(value).is_ok());
    }
    assert!(serde_json::from_value::<NativeRecallInfo>(
        serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":42})
    )
    .is_err());
    let generated = typescript();
    assert!(generated.contains("replacementText?: string | null"));
    assert!(!generated.contains("originalSenderId"));
    assert!(!generated.contains("originalDirection"));
}

#[test]
fn deleted_members_preserve_position_without_fabricated_resources() {
    let page = serde_json::json!({"items":[{"id":"gone","deleted":true,"version":"2"}],"nextCursor":null,"coverage":{},"sourceGeneration":"g"});
    assert!(checked::<NativePage<NativeMessage>>(page).is_ok());
    let streaming = serde_json::json!({"items":[],"nextCursor":"c1","coverage":{},"sourceGeneration":"g","scanComplete":false});
    let parsed: NativePage<NativeMessage> = serde_json::from_value(streaming).unwrap();
    assert_eq!(parsed.scan_complete, Some(false));
    assert!(typescript().contains("scanComplete?: boolean"));
    assert!(serde_json::from_value::<NativeTombstone>(
        serde_json::json!({"id":"x","deleted":false,"version":"1"})
    )
    .is_err());
}

#[test]
fn quoted_sender_name_is_optional_and_preserved_in_contracts() {
    let mut value = serde_json::json!({"serverId":"123","type":1,"senderId":"123456@openim"});
    let without_name: NativeQuoteReference = serde_json::from_value(value.clone()).unwrap();
    assert!(serde_json::to_value(without_name)
        .unwrap()
        .get("senderName")
        .is_none());
    value["senderName"] = serde_json::json!("Example member");
    let with_name: NativeQuoteReference = serde_json::from_value(value).unwrap();
    assert_eq!(
        serde_json::to_value(with_name).unwrap()["senderName"],
        "Example member"
    );
    assert!(typescript().contains("senderName?: string"));
}

#[test]
fn generated_contract_uses_lossless_strings_and_nullable_metadata() {
    let generated = typescript_shapes();
    assert!(generated.contains("NATIVE_MAX_SOURCE_BYTES = 536870912 as const"));
    assert!(generated.contains("NATIVE_MAX_ORDINARY_SOURCE_BYTES = 26214383 as const"));
    assert!(generated.contains("NATIVE_MAX_VIDEO_SOURCE_BYTES = 536870912 as const"));
    assert!(generated.contains("videoQuality?: VideoSendQuality"));
    assert!(generated.contains("imageQuality?: ImageSendQuality"));
    assert!(generated.contains("serverId: string | null"));
    assert!(generated.contains("unreadCount: number | null"));
    assert!(generated.contains("type NativePage<T>"));
    assert!(generated.contains("quote?: QuoteSendReference"));
    assert!(
        generated.contains("type QuoteSendReference = { messageId?: string, serverId?: string,")
    );
}

#[test]
fn text_mentions_contract_has_optional_fields_without_accepting_raw_source() {
    for mentions in [
        serde_json::json!({"userIds":["member_a"]}),
        serde_json::json!({"all":true}),
    ] {
        let body =
            serde_json::json!({"threadId":"room@chatroom","text":"Hello","mentions":mentions});
        let parsed: NativeTextSendRequest = serde_json::from_value(body.clone()).unwrap();
        parsed.mentions.as_ref().unwrap().validate().unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), body);
    }
    for invalid in [
        serde_json::json!({"userIds":"a"}),
        serde_json::json!({"all":"true"}),
        serde_json::json!({"userIds":["a"],"source":"xml"}),
    ] {
        assert!(serde_json::from_value::<NativeTextSendRequest>(
            serde_json::json!({"threadId":"room@chatroom","text":"Hello","mentions":invalid})
        )
        .is_err());
    }
    let generated = typescript();
    assert!(generated.contains("mentions?: TextMentions"));
    assert!(generated.contains("userIds?: Array<string>"));
    assert!(generated.contains("all?: boolean"));
}

#[test]
fn text_send_contract_accepts_either_or_both_quote_ids_and_rejects_untrusted_content() {
    for quote in [
        serde_json::json!({"messageId":"opaque/source","serverId":"18446744073709551615"}),
        serde_json::json!({"messageId":"opaque/source"}),
        serde_json::json!({"serverId":"18446744073709551615"}),
    ] {
        let request = serde_json::json!({"threadId":"peer","text":"Reply","quote":quote});
        let parsed: NativeTextSendRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), request);
    }
    let plain = serde_json::json!({"threadId":"peer","text":"Reply"});
    let parsed: NativeTextSendRequest = serde_json::from_value(plain.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), plain);
    for quote in [
        serde_json::json!({"messageId":"source","serverId":9007199254740993u64}),
        serde_json::json!({"messageId":42}),
        serde_json::json!({"serverId":42}),
        serde_json::json!({"messageId":"source","serverId":"42","content":"caller text"}),
        serde_json::json!({"serverId":"42","content":"caller text"}),
    ] {
        let invalid = serde_json::json!({"threadId":"peer","text":"Reply","quote":quote});
        assert!(serde_json::from_value::<NativeTextSendRequest>(invalid).is_err());
    }
    let schema =
        serde_json::to_value(schemars::schema_for!(wechat_core::QuoteSendReference)).unwrap();
    assert_eq!(schema["additionalProperties"], false);
    assert!(schema.get("required").is_none());
    assert!(schema["properties"]["messageId"].is_object());
    assert!(schema["properties"]["serverId"].is_object());
}

mod read_contract_tests {
    use super::*;

    #[test]
    fn location_and_security_are_additive_and_round_trip() {
        let mut value = serde_json::json!({"id":"pin","accountId":"a","threadId":"t","serverId":"42",
            "senderId":"u","type":48,"direction":"incoming","body":"[Location]",
            "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
        let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert!(old.location.is_none());
        assert!(old.security.is_none());
        value["security"] = serde_json::json!({"foldReduce":1,"blockRange":0,"riskFileFlag":0});
        let with_security: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(with_security).unwrap()["security"],
            value["security"]
        );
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
}
