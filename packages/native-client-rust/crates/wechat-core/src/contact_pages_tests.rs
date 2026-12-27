//! Contact lists read through `catalog_page` and `catalog_item`. The expected
//! values in `contact_pages.json` were recorded by running this file against
//! the reader that loaded the whole contact table for every page (#1560), so
//! these tests hold the lighter reads to its order, filters, search matches,
//! fields and tombstones.
use crate::{CatalogQuery, Core};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use wechat_error::{codes, ErrorCode};

const PASSWORD: [u8; 32] = [42; 32];

/// Friends with remarks, labels, stars and blocks, people who aren't friends,
/// people with unreadable flags, and rows the list leaves out.
const PEOPLE: &str = "
INSERT INTO contact_label(label_id_,label_name_,sort_order_) VALUES(1,'Work',0),(2,'家人',1),(3,'VIP Team',2);
CREATE TEMP TABLE people(id,username,local_type,flag,delete_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,quan_pin,pin_yin_initial,alias,description,extra_buffer);
INSERT INTO people VALUES
 (1,'wx_zhang',1,3,0,NULL,NULL,NULL,'张伟','zhangwei','ZW','zw_alias','Project lead PDF',x'1001220568656c6c6f5001f20103312c33'),
 (2,'wx_elodie',1,67,0,'Élodie',NULL,NULL,'Elo','Elo','E',NULL,'Design partner',x'10022a02434e5001f2010132'),
 (3,'wx_blocked',1,11,0,'老陈',NULL,NULL,'陈明','chenming','CM','chen_id',NULL,x'10015001'),
 (4,'wx_symbol',1,3,0,NULL,NULL,NULL,'#123 Support',NULL,NULL,NULL,NULL,NULL),
 (5,'wx_non',0,0,0,NULL,NULL,NULL,'Outsider','Outsider','O','out_1',NULL,NULL),
 (6,'wx_non_blockbit',0,8,0,NULL,NULL,NULL,'Dan',NULL,NULL,NULL,NULL,NULL),
 (7,'wx_unknown',0,NULL,0,NULL,NULL,NULL,'History Person',NULL,NULL,NULL,NULL,NULL),
 (8,'wx_unknown_negative',0,-1,0,NULL,NULL,NULL,'Fay',NULL,NULL,NULL,NULL,NULL),
 (9,'wx_unknown_wide',0,4294967296,0,NULL,NULL,NULL,'Hal',NULL,NULL,NULL,NULL,NULL),
 (10,'wx_friend_wide',1,4294967305,0,NULL,NULL,NULL,'Gus',NULL,NULL,NULL,NULL,NULL),
 (11,'wx_deleted',1,3,1,NULL,NULL,NULL,'Gone',NULL,NULL,NULL,NULL,NULL),
 (12,'wx_removed',3,0,0,NULL,NULL,NULL,'Removed Member',NULL,NULL,NULL,NULL,NULL),
 (13,'wx_removed_4',4,2,0,NULL,NULL,NULL,'Also Removed',NULL,NULL,NULL,NULL,NULL),
 (14,'room@chatroom',2,3,0,'',NULL,NULL,'Chat Room',NULL,NULL,NULL,NULL,NULL),
 (15,'wx_bare',1,3,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
 (16,'wx_bad_extra',1,3,0,'  ','','','  Spaced  ','','',' ',' ',x'ffff'),
 (17,'kefu@openim',5,3,0,NULL,NULL,NULL,'客服','kefu','KF',NULL,NULL,NULL),
 (18,'own_account',1,3,0,NULL,NULL,NULL,'Me',NULL,NULL,NULL,NULL,NULL);
INSERT INTO contact(id,username,local_type,flag,delete_flag,verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,quan_pin,pin_yin_initial,alias,description,extra_buffer)
 SELECT id,username,local_type,flag,delete_flag,0,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,quan_pin,pin_yin_initial,alias,description,extra_buffer FROM people;
";
const NAMES: &str = "INSERT INTO name2id(rowid,username) SELECT id,username FROM contact;";

struct Fixture {
    _temp: tempfile::TempDir,
    profile: PathBuf,
    core: Arc<Core>,
}

impl Fixture {
    /// `extra` runs after the people are saved, such as [`NAMES`].
    fn new(extra: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &PASSWORD).unwrap();
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let fixture = Self {
            _temp: temp,
            profile,
            core,
        };
        fixture.write(&format!("{PEOPLE}{extra}"));
        fixture
    }

    fn write(&self, sql: &str) {
        let db = Connection::open(self.profile.join("db_storage/contact/contact.db")).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), PASSWORD.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(
            "PRAGMA cipher_compatibility=4; PRAGMA cipher_page_size=4096; PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        db.execute_batch(sql).unwrap();
    }

    fn page(&self, q: &CatalogQuery) -> anyhow::Result<Value> {
        self.core.catalog_page("a", "contacts", None, q)
    }

    /// Every item of a list read two at a time, without its profile version.
    fn walk(&self, q: &CatalogQuery) -> Vec<Value> {
        let mut q = q.clone();
        let mut items = Vec::new();
        loop {
            let page = self.page(&q).unwrap();
            items.extend(page["items"].as_array().unwrap().iter().map(unversioned));
            match page["nextCursor"].as_str() {
                Some(next) => q.cursor = Some(next.into()),
                None => return items,
            }
        }
    }
}

fn unversioned(item: &Value) -> Value {
    let mut item = item.clone();
    let version = item.as_object_mut().unwrap().remove("version").unwrap();
    assert!(version.is_string());
    item
}

fn ids(items: &[Value]) -> Vec<&str> {
    items.iter().map(|i| i["id"].as_str().unwrap()).collect()
}

fn query(relation: &str) -> CatalogQuery {
    CatalogQuery {
        relation: Some(relation.into()),
        limit: Some(2),
        ..Default::default()
    }
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/contact_pages.json")).unwrap()
}

/// The usernames each list gives, by a name for its filters.
fn lists(fixture: &Fixture) -> BTreeMap<String, Value> {
    let mut lists = BTreeMap::new();
    for relation in ["friend", "non_contact", "unknown", "all"] {
        for blocked in [None, Some(true), Some(false)] {
            let q = CatalogQuery {
                blocked,
                ..query(relation)
            };
            let name = format!("{relation} blocked={blocked:?}");
            lists.insert(name, json!(ids(&fixture.walk(&q))));
        }
    }
    for search in [
        "zhangwei",
        "zw",
        "ZW_",
        "laochen",
        "lc",
        "chenming",
        "家人",
        "vip ＰＤＦ",
        "work vip",
        "out_1",
        "wx_ e",
        "elodie",
        "élo",
        "design",
        "spaced",
        "kf",
        "history",
        "   ",
        "nobody",
        "Chat Room",
        "Gone",
    ] {
        let q = CatalogQuery {
            search: Some(search.into()),
            ..query("all")
        };
        lists.insert(format!("search={search}"), json!(ids(&fixture.walk(&q))));
    }
    let by_kind = CatalogQuery {
        thread_kind: Some("direct".into()),
        ..query("all")
    };
    lists.insert("kind=direct".into(), json!(ids(&fixture.walk(&by_kind))));
    lists
}

/// A friends list whose first page was read before its people changed.
fn continued(fixture: &Fixture) -> Value {
    let first = fixture.page(&query("friend")).unwrap();
    let mut q = query("friend");
    q.limit = Some(50);
    q.cursor = Some(first["nextCursor"].as_str().unwrap().into());
    fixture.write(
        "UPDATE contact SET nick_name='Edited' WHERE username='wx_bare';
         UPDATE contact SET flag=0 WHERE username='wx_zhang';
         UPDATE contact SET delete_flag=1 WHERE username='wx_symbol';
         DELETE FROM contact WHERE username='wx_bad_extra';
         DELETE FROM name2id WHERE username='wx_bad_extra';
         INSERT INTO name2id(rowid,username) VALUES(100,'wx_aaa_late');
         INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name)
          VALUES(100,'wx_aaa_late',1,3,0,'AAA Late');",
    );
    let page = fixture.page(&q).unwrap();
    assert!(page["nextCursor"].is_null());
    assert_eq!(page["asOfEventCursor"], first["asOfEventCursor"]);
    assert_eq!(page["viewExpiresAt"], first["viewExpiresAt"]);
    // The page describes the profile its view was read from; each item, the
    // profile it was read from.
    assert_eq!(page["sourceGeneration"], first["sourceGeneration"]);
    let items = page["items"].as_array().unwrap();
    for item in items {
        assert_eq!(
            item["version"] == first["sourceGeneration"],
            item["deleted"] == true,
            "{item}"
        );
    }
    json!(items.iter().map(unversioned).collect::<Vec<_>>())
}

#[test]
fn lists_and_single_contacts_match_the_recorded_reads() {
    // With the official client's name index, without it, and with a partial one.
    for names in [
        NAMES,
        "",
        "INSERT INTO name2id(rowid,username) SELECT id,username FROM contact WHERE id<9;",
    ] {
        let fixture = Fixture::new(names);
        let expected = recorded();
        assert_eq!(json!(lists(&fixture)), expected["lists"]);
        let everyone = fixture.walk(&query("all"));
        assert_eq!(json!(everyone), expected["items"]);
        for contact in &everyone {
            let id = contact["id"].as_str().unwrap();
            let single = fixture.core.catalog_item("a", "contacts", id).unwrap();
            assert_eq!(unversioned(&single), *contact);
        }
        for absent in [
            "wx_deleted",
            "wx_removed",
            "room@chatroom",
            "wx_nobody",
            "bad\0id",
        ] {
            let error = fixture
                .core
                .catalog_item("a", "contacts", absent)
                .unwrap_err();
            assert_eq!(ErrorCode::of(&error), Some(codes::NOT_FOUND), "{absent}");
        }
        assert_eq!(continued(&fixture), expected["continued"]);
    }
}

#[test]
fn a_cursor_belongs_to_its_filters_and_a_search_view_keeps_its_members() {
    let fixture = Fixture::new(NAMES);
    let first = fixture.page(&query("friend")).unwrap();
    let cursor = first["nextCursor"].as_str().map(str::to_owned);
    for q in [
        query("all"),
        CatalogQuery {
            blocked: Some(false),
            ..query("friend")
        },
        CatalogQuery {
            search: Some("x".into()),
            ..query("friend")
        },
    ] {
        let q = CatalogQuery {
            cursor: cursor.clone(),
            ..q
        };
        let error = fixture.page(&q).unwrap_err();
        assert_eq!(ErrorCode::of(&error), Some(codes::INVALID_CURSOR));
    }
    let search = CatalogQuery {
        search: Some("e".into()),
        ..query("all")
    };
    let expected = fixture.walk(&search);
    let first = fixture.page(&search).unwrap();
    fixture.write("UPDATE contact SET remark='Zzz',nick_name='Zzz',description=NULL,alias=NULL");
    let rest = fixture.walk(&CatalogQuery {
        cursor: first["nextCursor"].as_str().map(str::to_owned),
        ..search
    });
    assert_eq!(ids(&rest), ids(&expected)[2..]);
    assert!(rest.iter().all(|item| item["displayName"] == "Zzz"));
}

/// Without the name index a username can have two rows. That damage stays with
/// its own contact: the lists around it are still read.
#[test]
fn a_contact_saved_twice_does_not_fail_a_list() {
    let fixture = Fixture::new(
        "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name) VALUES
          (30,'wx_non',0,0,0,'Outsider again'),(31,'room@chatroom',2,3,0,'Room again');
         INSERT INTO chat_room(id,username,owner,ext_buffer) VALUES
          (14,'room@chatroom','own_account',x''),(32,'other@chatroom','own_account',x'');",
    );
    let people = fixture.walk(&query("all"));
    assert!(ids(&people).contains(&"wx_non"));
    assert!(ids(&people).contains(&"wx_zhang"));
    let groups = fixture
        .core
        .catalog_page("a", "groups", None, &CatalogQuery::default())
        .unwrap();
    let mut groups = ids(groups["items"].as_array().unwrap());
    groups.sort_unstable();
    assert_eq!(groups, ["other@chatroom", "room@chatroom"]);
}

/// An unreadable row fails a read that touches it. A continued page doesn't
/// fail, so it reads its own rows and not the rest of the table.
#[test]
fn a_continued_page_reads_only_its_own_rows() {
    let fixture = Fixture::new(NAMES);
    let first = fixture.page(&query("friend")).unwrap();
    fixture.write("INSERT INTO contact(id,username,local_type,flag) VALUES(101,x'ff',1,3)");
    assert!(fixture.page(&query("friend")).is_err());
    let next = CatalogQuery {
        cursor: first["nextCursor"].as_str().map(str::to_owned),
        ..query("friend")
    };
    assert_eq!(
        fixture.page(&next).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(fixture
        .core
        .catalog_item("a", "contacts", "wx_zhang")
        .is_ok());
}
