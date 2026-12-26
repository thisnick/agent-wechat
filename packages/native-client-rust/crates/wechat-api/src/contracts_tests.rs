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
    assert!(serde_json::from_value::<NativeMessage>(serde_json::json!({"id":"m","accountId":"a","threadId":"t","serverId":9007199254740992u64,
        "senderId":null,"type":1,"direction":null,"body":null,"createdAt":null,
        "mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"1","media":[]})).is_err());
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
