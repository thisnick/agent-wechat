use super::*;
use crate::pagination::CatalogQuery;
use crate::Core;
use std::sync::Arc;

#[test]
fn name_keys_prefer_stored_pinyin_and_ignore_case_and_spaces() {
    // Values in the server's shape: lowercase full pinyin, uppercase initials.
    assert_eq!(
        name_keys(Some("昊罡"), Some("hao gang"), Some("HG")),
        vec!["haogang", "hg"]
    );
    // No stored pinyin: derived from the name.
    assert_eq!(
        name_keys(Some("昊罡"), None, Some("")),
        vec!["haogang", "hg"]
    );
    // Only the empty column is derived.
    assert_eq!(
        name_keys(Some("昊罡 Li"), Some("haogangli"), None),
        vec!["haogangli", "hgli"]
    );
    assert!(name_keys(None, Some("haogang"), Some("HG")).is_empty());
    // A name without Hanzi derives nothing, so "ma" can't match "Team Alpha".
    assert!(name_keys(Some("Team Alpha"), None, None).is_empty());
    assert_eq!(
        name_keys(Some("Alpha Team"), Some("AlphaTeam"), None),
        vec!["alphateam"]
    );
}

/// A profile with contacts and groups the search tests read.
fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [43u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let db = rusqlite::Connection::open(profile.join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let contacts = [
        (1, "wxid_01", "昊罡", Some("haogang"), Some("HG"), None),
        (2, "wxid_02", "Robert", Some("Robert"), Some("ROBERT"), None),
        (3, "wxid_03", "陈明", None, None, None),
        (4, "wxid_04", "Dana", Some("Dana"), Some("DANA"), None),
        (
            5,
            "wxid_05",
            "Eve",
            Some("Eve"),
            Some("EVE"),
            Some("met at PyCon"),
        ),
        // A polyphonic surname: the server reads 单 as shan here.
        (6, "wxid_06", "单雄", Some("shanxiong"), Some("SX"), None),
    ];
    for (id, username, nickname, full, initials, description) in contacts {
        db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,\
             pin_yin_initial,description) VALUES(?1,?2,1,1,0,?3,?4,?5,?6)",
            rusqlite::params![id, username, nickname, full, initials, description],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE contact SET remark='张伟',remark_quan_pin='zhangwei',remark_pin_yin_initial='ZW' \
         WHERE username='wxid_02'",
        [],
    )
    .unwrap();
    // `extra_buffer` field 30 (wire type 2) holding the label list "1,2":
    // tag (30 << 3 | 2) = 242 is the varint F2 01, per the protobuf encoding.
    db.execute(
        "UPDATE contact SET extra_buffer=?1 WHERE username='wxid_04'",
        [vec![0xf2u8, 0x01, 0x03, b'1', b',', b'2']],
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact_label(label_id_,label_name_,sort_order_) \
         VALUES(1,'同事',0),(2,'Climbing',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,\
         pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) \
         VALUES(10,'g_01@chatroom',2,2,0,'项目组','xiangmuzu','XMZ','工作','gongzuo','GZ'),\
         (11,'g_02@chatroom',2,2,0,'测试群',NULL,NULL,NULL,NULL,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO chat_room(id,username,owner) \
         VALUES(1,'g_01@chatroom','wxid_01'),(2,'g_02@chatroom','wxid_01')",
        [],
    )
    .unwrap();
    drop(db);
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    (temp, Core::new(store, None).unwrap())
}

fn found(core: &Core, kind: &str, search: &str) -> Vec<String> {
    let page = core
        .catalog_page(
            "a",
            kind,
            None,
            &CatalogQuery {
                search: Some(search.into()),
                ..Default::default()
            },
        )
        .unwrap();
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn contacts_match_pinyin_labels_and_description() {
    let (_temp, core) = fixture();
    // Initials and full-pinyin substrings of a stored nickname pinyin.
    for search in ["hg", "HG", "haogang", "haog", "gang"] {
        assert_eq!(found(&core, "contacts", search), ["wxid_01"], "{search}");
    }
    // Remark pinyin; the nickname still matches as before.
    for search in ["zw", "zhangwei", "robert"] {
        assert_eq!(found(&core, "contacts", search), ["wxid_02"], "{search}");
    }
    // No stored pinyin: derived at query time.
    for search in ["chenming", "cm"] {
        assert_eq!(found(&core, "contacts", search), ["wxid_03"], "{search}");
    }
    // Stored pinyin wins over the derived reading.
    assert_eq!(found(&core, "contacts", "shan"), ["wxid_06"]);
    assert!(found(&core, "contacts", "danxiong").is_empty());
    // Label names, and description.
    for search in ["climb", "同事"] {
        assert_eq!(found(&core, "contacts", search), ["wxid_04"], "{search}");
    }
    assert_eq!(found(&core, "contacts", "pycon"), ["wxid_05"]);
    // Terms are ANDed and may match different fields.
    assert_eq!(found(&core, "contacts", "hg wxid_01"), ["wxid_01"]);
    assert!(found(&core, "contacts", "hg pycon").is_empty());
    assert!(found(&core, "contacts", "zzqx").is_empty());
}

#[test]
fn groups_match_name_pinyin() {
    let (_temp, core) = fixture();
    for search in ["xmz", "xiangmu", "项目", "gz", "gongzuo"] {
        assert_eq!(
            found(&core, "groups", search),
            ["g_01@chatroom"],
            "{search}"
        );
    }
    // No stored pinyin: derived at query time.
    for search in ["csq", "ceshi"] {
        assert_eq!(
            found(&core, "groups", search),
            ["g_02@chatroom"],
            "{search}"
        );
    }
    assert!(found(&core, "groups", "zzqx").is_empty());
    // Group pinyin does not leak into the contact search.
    assert!(found(&core, "contacts", "xmz").is_empty());
}

#[test]
fn fold_search_text_folds_full_width_ascii_and_ideographic_spaces() {
    assert_eq!(fold_search_text("ＰＤＦ　１２３"), "pdf 123");
    assert_eq!(
        catalog_search_terms(Some("季度报告　ＰＤＦ　１２３")),
        vec!["季度报告", "pdf", "123"]
    );
    let item = serde_json::json!({"id": "m1", "body": "请查收季度报告 PDF 123"});
    assert!(catalog_item_matches(
        &item,
        &[],
        &catalog_search_terms(Some("季度报告　ＰＤＦ １２３"))
    ));
}

#[test]
fn full_width_contact_and_group_extra_keys_match_both_full_width_and_ascii_queries() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture-fw");
    let password = [44u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let db = rusqlite::Connection::open(profile.join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,\
         pin_yin_initial,description,extra_buffer) VALUES(1,'wxid_fw',1,1,0,'Alex','Alex','ALEX',\
         'room Ａ１',?1)",
        [vec![0xf2u8, 0x01, 0x01, b'1']],
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact_label(label_id_,label_name_,sort_order_) VALUES(1,'ＶＩＰ',0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,\
         pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) \
         VALUES(2,'g_fw@chatroom',2,2,0,'ＰＤＦ组','ＰＤＦ','P','ＲＥＭ工作','ＲＥＭ','R')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO chat_room(id,username,owner) VALUES(1,'g_fw@chatroom','wxid_fw')",
        [],
    )
    .unwrap();
    drop(db);
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();

    for q in ["ＶＩＰ", "vip", "Ａ１", "a1"] {
        assert_eq!(found(&core, "contacts", q), ["wxid_fw"], "contacts {q}");
    }
    for q in ["ＰＤＦ组", "pdf组", "ＲＥＭ", "rem"] {
        assert_eq!(found(&core, "groups", q), ["g_fw@chatroom"], "groups {q}");
    }
}
