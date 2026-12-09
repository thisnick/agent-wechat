//! The ModContact and `extra_buffer` bytes here were written with a separate
//! Python protobuf encoder from the field table of the official Linux
//! 4.1.13.26 client (`ConvertModContactToContact`), not with this crate.
use super::*;
use base64::Engine;
use wechat_protocol::wire::SyncCommand;

/// "peer" as a friend (mask 0xffffffff, flags 3), nickname "Peer", gender 2,
/// region US / California / Oakland, "What's Up" "hi", source 3, an empty
/// label list, field-82/83 masks, added time 1700000000 and field controls
/// group 1 version 5 over fields 10, 11 and 12.
const MOD_CONTACT: &str = "0a060a047065657212060a0450656572280238ffffffff0f40039a010a43616c69666f726e6961a201074f616b6c616e64aa01026869c00100d80103b202025553ea03009005ffffffffffffffffff0198058002b80580e2cfaa06ca0516080112120801100518032202080a2202080b2202080c";
/// The `extra_buffer` Linux writes for [`MOD_CONTACT`]: every field it always
/// writes, empty where the record has nothing, in field order.
const EXTRA: &str = "10021800220268692a025553320a43616c69666f726e69613a074f616b6c616e6440034a0050ffffffff0f580060007a00800100880100900100980100a20100aa0100b00100b80100c00100ca0100d20100e20100ea0100f20100fa01008202009202009a0200a8028002b002ffffffff0fc80280e2cfaa06da0216080112120801100518032202080a2202080b2202080c";

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn command(id: i32, hex: &str) -> SyncCommand {
    SyncCommand {
        id,
        payload: bytes(hex),
    }
}

fn saved(core: &Core, username: &str) -> wechat_profile::Contact {
    core.profile_reader_owned("one")
        .unwrap()
        .contact(username)
        .unwrap()
}

fn column(contact: &wechat_profile::Contact, name: &str) -> Option<String> {
    match contact.raw_fields.get(name)? {
        SqlValue::Integer(value) | SqlValue::Text(value) => Some(value.clone()),
        _ => None,
    }
}

fn extra(contact: &wechat_profile::Contact) -> Vec<u8> {
    match contact.raw_fields.get("extra_buffer") {
        Some(SqlValue::Blob(value)) => base64::engine::general_purpose::STANDARD
            .decode(value)
            .unwrap(),
        other => panic!("extra_buffer {other:?}"),
    }
}

#[test]
fn a_record_replaces_the_whole_row_as_linux_writes_it() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &command(2, MOD_CONTACT), "record-1", "live")
        .unwrap();
    let contact = saved(&core, "peer");
    assert_eq!(extra(&contact), bytes(EXTRA));
    for (name, value) in [
        ("nick_name", "Peer"),
        ("remark", ""),
        ("alias", ""),
        ("description", ""),
        ("head_img_md5", ""),
        ("flag", "3"),
        ("local_type", "1"),
        ("verify_flag", "0"),
        ("delete_flag", "0"),
        ("chat_room_notify", "0"),
        ("chat_room_type", "0"),
    ] {
        assert_eq!(column(&contact, name).as_deref(), Some(value), "{name}");
    }
    // The contact read carries the profile details.
    let item = core.catalog_item("one", "contacts", "peer").unwrap();
    assert_eq!(item["gender"], "female");
    assert_eq!(
        item["region"],
        json!({"country":"US","province":"California","city":"Oakland"})
    );
    assert_eq!(item["signature"], "hi");
    assert_eq!(item["source"], json!({"code":3,"kind":"wechat_id_search"}));
    assert_eq!(item["addedAt"], "2023-11-14T22:13:20Z");
    // A row saved before this build reads as all null.
    let other = core.catalog_item("one", "contacts", "other").unwrap();
    for key in ["gender", "region", "signature", "source", "addedAt"] {
        assert_eq!(other[key], Value::Null, "{key}");
    }
}

#[test]
fn command_17_is_a_contact_record_too() {
    let (_temp, core) = super::super::groups::tests::fixture();
    core.apply_sync_command("one", &command(17, MOD_CONTACT), "record-17", "live")
        .unwrap();
    assert_eq!(extra(&saved(&core, "peer")), bytes(EXTRA));
}

#[test]
fn a_partial_flag_mask_replaces_the_flag_like_linux() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // {1: {1: "peer"}, 7: 0x200, 8: 0x200}: a mute-only mask clears the
    // friend bit, so the contact type falls to 0, as on Linux.
    core.apply_sync_command(
        "one",
        &command(2, "0a060a0470656572388004408004"),
        "mask",
        "live",
    )
    .unwrap();
    let contact = saved(&core, "peer");
    assert_eq!(column(&contact, "flag").as_deref(), Some("512"));
    assert_eq!(column(&contact, "local_type").as_deref(), Some("0"));
}

#[test]
fn int32_fields_are_written_sign_extended() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // "odd" with gender -1, level -2 and flag 4 (a stranger).
    core.apply_sync_command(
        "one",
        &command(
            2,
            "0a050a036f646428ffffffffffffffffff01d001feffffffffffffffff0138044004",
        ),
        "odd",
        "live",
    )
    .unwrap();
    let contact = saved(&core, "odd");
    assert_eq!(column(&contact, "local_type").as_deref(), Some("3"));
    let encoded: String = extra(&contact)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // f2 = -1 and f19 = -2, each as a 10-byte varint.
    assert!(encoded.starts_with("10ffffffffffffffffff01"));
    assert!(encoded.contains("9801feffffffffffffffff01"));
}

#[test]
fn a_wecom_record_replaces_the_columns_and_keeps_its_extra_buffer() {
    let (_temp, core) = super::super::groups::tests::fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &wechat_profile::ContactProjection {
            username: "w@openim".into(),
            fields: [
                ("local_type".into(), SqlValue::Integer("5".into())),
                ("extra_buffer".into(), SqlValue::Blob("CAE=".into())),
            ]
            .into_iter()
            .collect(),
        },
        &core.write_options("one", "seed").unwrap(),
    )
    .unwrap();
    // {1: {1: "w@openim"}, 2: {1: "WeCom"}, 7: 0xffffffff, 8: 1}
    core.apply_sync_command(
        "one",
        &command(
            2,
            "0a0a0a0877406f70656e696d12070a055765436f6d38ffffffff0f4001",
        ),
        "wecom",
        "live",
    )
    .unwrap();
    let contact = saved(&core, "w@openim");
    assert_eq!(column(&contact, "nick_name").as_deref(), Some("WeCom"));
    assert_eq!(column(&contact, "local_type").as_deref(), Some("5"));
    assert_eq!(extra(&contact), [0x08, 0x01]);
    // A WeCom customer-service contact keeps its own format too:
    // {1: {1: "k@kefu.openim"}, 2: {1: "Kefu"}}.
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &wechat_profile::ContactProjection {
            username: "k@kefu.openim".into(),
            fields: [("extra_buffer".into(), SqlValue::Blob("CAE=".into()))]
                .into_iter()
                .collect(),
        },
        &core.write_options("one", "seed-kefu").unwrap(),
    )
    .unwrap();
    core.apply_sync_command(
        "one",
        &command(2, "0a0f0a0d6b406b6566752e6f70656e696d12060a044b656675"),
        "kefu",
        "live",
    )
    .unwrap();
    let kefu = saved(&core, "k@kefu.openim");
    assert_eq!(column(&kefu, "nick_name").as_deref(), Some("Kefu"));
    assert_eq!(extra(&kefu), [0x08, 0x01]);
}

#[test]
fn fields_with_another_wire_type_read_as_absent_like_the_official_parser() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // {1: {1: "peer"}, 50: {1: "", 2: 0, 3: 0}, 84: {1: 0}, 89: {1: 0}}, in
    // the shapes WeChat sent in lookups. Field 84's text field 1 came as a
    // varint, and the official client stored f36 as empty text; field 50 it
    // stored as f33 = {1: ""}; an empty field 89 list as f43 = 08 00.
    core.apply_sync_command(
        "one",
        &command(2, "0a060a04706565729203060a0010001800a205020800ca05020800"),
        "wire",
        "live",
    )
    .unwrap();
    let encoded: String = extra(&saved(&core, "peer"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(encoded.contains("a20200"), "{encoded}");
    assert!(encoded.contains("8a02020a00"), "{encoded}");
    assert!(encoded.ends_with("da02020800"), "{encoded}");
}

#[test]
fn text_that_is_not_utf8_is_saved_as_received() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // {1: {1: "peer"}, 59: ff}: a description that isn't UTF-8.
    core.apply_sync_command(
        "one",
        &command(2, "0a060a0470656572da0301ff"),
        "raw",
        "live",
    )
    .unwrap();
    assert!(matches!(
        saved(&core, "peer").raw_fields.get("description"),
        Some(SqlValue::TextBytes(value)) if value == "/w=="
    ));
}

#[test]
fn a_record_with_a_malformed_nested_message_is_skipped_with_its_bytes_kept() {
    let (_temp, core) = super::super::groups::tests::fixture();
    // {1: {1: "peer"}, 50: ff}: field 50 is not a message.
    core.apply_sync_command(
        "one",
        &command(2, "0a060a0470656572920301ff"),
        "bad",
        "live",
    )
    .unwrap();
    assert!(core.store.runtime("one", "bad").unwrap().is_some());
    assert!(core
        .store
        .runtime("one", "skipped-control:bad")
        .unwrap()
        .is_some());
    assert!(core
        .store
        .runtime("one", "sync-control:bad")
        .unwrap()
        .is_some());
    // The saved row is unchanged, and nothing about the contact was marked
    // uncertain.
    assert_eq!(column(&saved(&core, "peer"), "flag").as_deref(), Some("1"));
    for key in [
        "contact-notifications-unresolved:peer",
        "contact-pinning-unresolved:peer",
        "contact-privacy-unresolved:peer",
    ] {
        assert!(core.store.runtime("one", key).unwrap().is_none(), "{key}");
    }
}

#[test]
fn contact_types_follow_the_flag_bits_and_username() {
    assert_eq!(local_type("peer", 1, false), 1);
    assert_eq!(local_type("peer@openim", 1, false), 5);
    assert_eq!(local_type("room@chatroom", 2, false), 2);
    assert_eq!(local_type("v3_x@stranger", 2, false), 4);
    assert_eq!(local_type("peer", 4, false), 3);
    assert_eq!(local_type("peer@openim", 0, false), 6);
    assert_eq!(local_type("v3_x@stranger", 0, false), 4);
    assert_eq!(local_type("self", 0, true), 1);
    assert_eq!(local_type("peer", 0x200, false), 0);
}
