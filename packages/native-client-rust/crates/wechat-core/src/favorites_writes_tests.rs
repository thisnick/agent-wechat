//! Favorites changes against a scripted server: what is sent, what the profile
//! keeps, and how a lost reply, a refused request, a logout during the
//! request and a failed local write are handled. All data is synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::collections::VecDeque;
use wechat_protocol::{
    favorites::{FavoriteChangeResult, FavoriteTagChange},
    protobuf as p, Service, ServiceRejected,
};

/// One request the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Delete(Vec<u32>),
    Bind(Vec<FavoriteTagBinding>),
    Rename(Vec<FavoriteTagRename>),
    DeleteTags(Vec<u32>),
    /// One page of the tag stream was read.
    TagPage,
}

/// How the server answers the next request.
enum Answer {
    /// Every requested ID gets this result.
    Each(i32),
    /// The reply carries no result for any ID.
    Silent,
    /// These tags come back with a zero result for each ID.
    Tags(Vec<FavoriteTagChange>),
    /// The reply is lost after the request was sent.
    Lost,
    /// The whole request is refused with this service code.
    Rejected(i32),
    /// The request stops before it is handed to transport.
    NotSubmitted,
    /// The account is logged out while the request is in flight.
    LogoutDuring,
    /// Profile writes are switched off while the request is in flight, so the
    /// change is applied but cannot be stored.
    DropWriteBinding,
}

#[derive(Default)]
struct Server {
    sent: Mutex<Vec<Sent>>,
    answers: Mutex<VecDeque<Answer>>,
    /// Tag stream pages, served in order; then a page with no commands.
    tag_pages: Mutex<VecDeque<FavoriteSyncPage>>,
    store: Mutex<Option<Arc<Store>>>,
}

impl Server {
    fn answer(&self, sent: Sent, ids: &[u32]) -> Result<FavoriteChangeReply> {
        self.sent.lock().unwrap().push(sent);
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Answer::Each(0));
        let each = |ret: Option<i32>| -> Vec<FavoriteChangeResult> {
            ids.iter()
                .map(|id| FavoriteChangeResult { id: *id, ret })
                .collect()
        };
        let (results, tags) = match answer {
            Answer::Each(ret) => (each(Some(ret)), vec![]),
            Answer::Silent => (each(None), vec![]),
            Answer::Tags(tags) => (each(Some(0)), tags),
            Answer::Lost => bail!("synthetic reply lost"),
            Answer::Rejected(code) => {
                return Err(ServiceRejected::new(Service::Favorites, code).into())
            }
            Answer::NotSubmitted => {
                return Err(anyhow::anyhow!("synthetic stop")
                    .context(wechat_protocol::NativeRequestNotSubmitted))
            }
            Answer::LogoutDuring => {
                let store = self.store.lock().unwrap().clone().unwrap();
                store
                    .put_runtime("one", "logout-epoch", b"newer-epoch")
                    .unwrap();
                (each(Some(0)), vec![])
            }
            Answer::DropWriteBinding => {
                let store = self.store.lock().unwrap().clone().unwrap();
                store.clear_runtime("one", "profile-write-binding").unwrap();
                (each(Some(0)), vec![])
            }
        };
        Ok(FavoriteChangeReply {
            results,
            tags,
            raw: vec![],
        })
    }

    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_delete(&self, _: &mut AccountState, ids: &[u32]) -> Result<FavoriteChangeReply> {
        self.answer(Sent::Delete(ids.to_vec()), ids)
    }
    fn favorites_bind_tags(
        &self,
        _: &mut AccountState,
        bindings: &[FavoriteTagBinding],
    ) -> Result<FavoriteChangeReply> {
        self.answer(Sent::Bind(bindings.to_vec()), &[])
    }
    fn favorites_rename_tags(
        &self,
        _: &mut AccountState,
        renames: &[FavoriteTagRename],
    ) -> Result<FavoriteChangeReply> {
        let ids: Vec<u32> = renames.iter().map(|rename| rename.id).collect();
        self.answer(Sent::Rename(renames.to_vec()), &ids)
    }
    fn favorites_delete_tags(
        &self,
        _: &mut AccountState,
        ids: &[u32],
    ) -> Result<FavoriteChangeReply> {
        self.answer(Sent::DeleteTags(ids.to_vec()), ids)
    }
    fn favorites_add(
        &self,
        _: &mut AccountState,
        item: &wechat_protocol::favorites::FavoriteAddItem,
    ) -> Result<u32> {
        let kind = match item {
            wechat_protocol::favorites::FavoriteAddItem::Text { .. } => "text",
            wechat_protocol::favorites::FavoriteAddItem::Link { .. } => "link",
        };
        self.sent
            .lock()
            .unwrap()
            .push(Sent::Delete(vec![match kind {
                "text" => 1,
                _ => 5,
            }]));
        Ok(777)
    }
    fn favorites_sync_page(
        &self,
        _: &mut AccountState,
        selector: FavoriteSyncSelector,
        _: &[u8],
        _: FavoriteSyncScene,
    ) -> Result<FavoriteSyncPage> {
        assert_eq!(selector, FavoriteSyncSelector::Tags);
        self.sent.lock().unwrap().push(Sent::TagPage);
        let page = self.tag_pages.lock().unwrap().pop_front();
        Ok(page.unwrap_or(FavoriteSyncPage {
            items: vec![],
            tags: vec![],
            skipped: vec![],
            next_key: b"end".to_vec(),
            more: false,
            raw: vec![],
        }))
    }
}

fn favitem(id: u32, tags: &[u32]) -> String {
    let tags: String = tags.iter().map(|t| format!("<tagid>{t}</tagid>")).collect();
    format!("<favitem type=\"1\"><desc>text {id}</desc><tagidlist>{tags}</tagidlist></favitem>")
}

/// An account with tags 7 "work" and 8 "home", item 1 tagged 7 and item 2
/// tagged 7 and 8.
fn fixture(answers: Vec<Answer>) -> (tempfile::TempDir, Arc<Core>, Arc<Server>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let server = Arc::new(Server {
        answers: Mutex::new(answers.into()),
        store: Mutex::new(Some(store.clone())),
        ..Server::default()
    });
    let core = Core::with_upstream(store.clone(), None, server.clone()).unwrap();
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
    core.ensure_profile_database(
        "one",
        "synthetic",
        wechat_profile::FAVORITE_DATABASE,
        wechat_profile::apply_initialize_favorites,
    )
    .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "synthetic").unwrap();
    let tag = |id, name: &str| wechat_profile::FavoriteTagChange {
        id,
        name: name.into(),
        deleted: false,
        seq: id,
    };
    let tags = [tag(7, "work"), tag(8, "home")];
    wechat_profile::apply_favorite_tag_page(&location, &keys, &tags, b"t", &options).unwrap();
    let items: Vec<_> = [1, 2]
        .map(|id| wechat_profile::FavoriteItemChange {
            id,
            item_type: 1,
            flag: 0,
            update_time: 10,
            update_seq: 10,
        })
        .into();
    wechat_profile::apply_favorite_item_page(&location, &keys, &items, b"i", &options).unwrap();
    let details: Vec<_> = [(1, vec![7]), (2, vec![7, 8])]
        .into_iter()
        .map(|(id, tags)| wechat_profile::FavoriteDetail {
            id,
            flag: 0,
            update_time: 10,
            update_seq: 10,
            edit_count: 1,
            xml: favitem(id, &tags),
        })
        .collect();
    wechat_profile::apply_favorite_details(&location, &keys, &details, &options).unwrap();
    (temporary, core, server)
}

fn stored_tags(core: &Core) -> Vec<(u32, String, u64)> {
    core.favorite_tags("one")
        .unwrap()
        .tags
        .into_iter()
        .map(|tag| (tag.id, tag.name, tag.item_count))
        .collect()
}

fn applied(id: u32) -> FavoriteChange {
    FavoriteChange {
        id,
        outcome: FavoriteChangeOutcome::Applied,
        service_code: None,
        profile_error: None,
    }
}

/// Mark the account connected with a sync already running, so a requested
/// sync is queued (and visible) instead of started.
fn hold_sync(core: &Core) {
    core.push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
    let mut memory = core.favorite_runs.lock().unwrap();
    memory.accounts.entry("one".into()).or_default().running = true;
}

/// Take the sync queued since [`hold_sync`], if any.
fn queued_sync(core: &Core) -> Option<FavoriteSyncScene> {
    core.favorite_runs
        .lock()
        .unwrap()
        .accounts
        .get_mut("one")?
        .queued
        .take()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_delete_removes_the_favorite() {
    let (_temporary, core, server) = fixture(vec![]);
    let deleted = core.delete_favorite("one", 2).await.unwrap();
    assert_eq!(deleted, applied(2));
    assert!(codes::FAVORITE_NOT_FOUND.is(&core.favorite("one", 2).unwrap_err()));
    assert_eq!(
        stored_tags(&core),
        [(7, "work".into(), 1), (8, "home".into(), 0)]
    );
    assert_eq!(server.sent(), [Sent::Delete(vec![2])]);
    // A repeat, or an unknown favorite, is refused before anything is sent.
    for id in [2, 99] {
        let missing = core.delete_favorite("one", id).await.unwrap_err();
        assert!(codes::FAVORITE_NOT_FOUND.is(&missing));
    }
    assert_eq!(server.sent().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unanswered_delete_keeps_the_favorite() {
    let (_temporary, core, server) = fixture(vec![Answer::Each(-3), Answer::Silent]);
    let refused = core.delete_favorite("one", 1).await.unwrap();
    assert_eq!(
        refused,
        FavoriteChange {
            id: 1,
            outcome: FavoriteChangeOutcome::Refused,
            service_code: Some(-3),
            profile_error: None,
        }
    );
    let silent = core.delete_favorite("one", 1).await.unwrap();
    assert_eq!(silent.outcome, FavoriteChangeOutcome::Unconfirmed);
    assert!(core.favorite("one", 1).is_ok());
    assert_eq!(server.sent().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_is_uncertain_writes_nothing_and_is_not_retried() {
    let (_temporary, core, server) = fixture(vec![Answer::Lost]);
    let lost = core.delete_favorite("one", 1).await.unwrap_err();
    assert!(codes::FAVORITE_CHANGE_UNCERTAIN.is(&lost));
    assert!(core.favorite("one", 1).is_ok());
    assert_eq!(server.sent(), [Sent::Delete(vec![1])]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unsent_request_keeps_its_own_error() {
    let (_temporary, core, server) = fixture(vec![Answer::Rejected(-1), Answer::NotSubmitted]);
    let rejected = core.delete_favorite("one", 1).await.unwrap_err();
    assert!(codes::FAVORITE_CHANGE_REJECTED.is(&rejected));
    let stopped = core.delete_favorite("one", 1).await.unwrap_err();
    assert!(stopped.is::<wechat_protocol::NativeRequestNotSubmitted>());
    assert_eq!(core.delete_favorite("one", 1).await.unwrap(), applied(1));
    assert_eq!(server.sent().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_during_the_request_writes_nothing_and_is_uncertain() {
    let (_temporary, core, _server) = fixture(vec![Answer::LogoutDuring]);
    let error = core.delete_favorite("one", 1).await.unwrap_err();
    assert!(codes::FAVORITE_CHANGE_UNCERTAIN.is(&error));
    assert!(core.favorite("one", 1).is_ok());
}

fn name(text: &str) -> FavoriteTagName {
    FavoriteTagName::Name(text.into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_change_sends_every_tag_at_once_and_stores_created_tags() {
    let created = FavoriteTagChange {
        id: 9,
        name: "新的".into(),
        deleted: false,
        seq: 30,
    };
    let (_temporary, core, server) = fixture(vec![Answer::Tags(vec![created])]);
    let change = core
        .update_favorite_tags(
            "one",
            1,
            vec![name("home"), name("新的"), name("other"), name("home")],
            vec![FavoriteTagName::Id(7)],
        )
        .await
        .unwrap();
    let edit = |id, text: &str, action, outcome| FavoriteTagEdit {
        id,
        name: text.into(),
        action,
        outcome,
    };
    use FavoriteChangeOutcome::{Applied, Unconfirmed};
    use FavoriteTagAction::{Add, Remove};
    assert_eq!(
        change,
        FavoriteTagsChange {
            id: 1,
            tags: vec![
                edit(Some(8), "home", Add, Applied),
                edit(Some(9), "新的", Add, Applied),
                edit(None, "other", Add, Unconfirmed),
                edit(Some(7), "work", Remove, Applied),
            ],
            profile_error: None,
        }
    );
    let binding = |tag, text: &str, operation| FavoriteTagBinding {
        item: 1,
        tag,
        name: text.into(),
        operation,
    };
    // New names are looked up on the tag stream before they are created.
    assert_eq!(
        server.sent(),
        [
            Sent::TagPage,
            Sent::Bind(vec![
                binding(8, "home", FavoriteTagOperation::Bind),
                binding(0, "新的", FavoriteTagOperation::Bind),
                binding(0, "other", FavoriteTagOperation::Bind),
                binding(7, "work", FavoriteTagOperation::Unbind),
            ])
        ]
    );
    // The created tag is stored now; the item's own tag list follows with
    // the next sync, so its links are unchanged.
    assert_eq!(
        stored_tags(&core),
        [
            (7, "work".into(), 2),
            (8, "home".into(), 1),
            (9, "新的".into(), 0)
        ]
    );
    // Repeating the change adds the stored tag instead of creating another.
    core.update_favorite_tags("one", 1, vec![name("新的")], vec![])
        .await
        .unwrap();
    assert_eq!(
        server.sent().last(),
        Some(&Sent::Bind(vec![binding(
            9,
            "新的",
            FavoriteTagOperation::Bind
        )]))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_tag_changes_are_refused_before_anything_is_sent() {
    let (_temporary, core, server) = fixture(vec![]);
    let long = "标".repeat(TAG_NAME_LIMIT + 1);
    let cases: [(
        Vec<FavoriteTagName>,
        Vec<FavoriteTagName>,
        wechat_error::ErrorCode,
    ); 6] = [
        (vec![], vec![], codes::INVALID_FAVORITE_TAG),
        (vec![name(&long)], vec![], codes::INVALID_FAVORITE_TAG),
        (vec![name("")], vec![], codes::INVALID_FAVORITE_TAG),
        (
            vec![name("work")],
            vec![FavoriteTagName::Id(7)],
            codes::INVALID_FAVORITE_TAG,
        ),
        (vec![], vec![name("missing")], codes::FAVORITE_TAG_NOT_FOUND),
        (
            vec![FavoriteTagName::Id(99)],
            vec![],
            codes::FAVORITE_TAG_NOT_FOUND,
        ),
    ];
    for (index, (add, remove, code)) in cases.into_iter().enumerate() {
        let error = core
            .update_favorite_tags("one", 1, add, remove)
            .await
            .unwrap_err();
        assert!(code.is(&error), "case {index}: {error:#}");
    }
    let missing = core
        .update_favorite_tags("one", 99, vec![name("work")], vec![])
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_NOT_FOUND.is(&missing));
    let rename = core
        .rename_favorite_tag("one", 7, String::new())
        .await
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_TAG.is(&rename));
    let unknown = core.delete_favorite_tag("one", 99).await.unwrap_err();
    assert!(codes::FAVORITE_TAG_NOT_FOUND.is(&unknown));
    // Another stored tag already has the name.
    let taken = core
        .rename_favorite_tag("one", 7, "home".into())
        .await
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_TAG.is(&taken));
    // Only the rename read the tag stream; nothing was changed.
    assert_eq!(server.sent(), [Sent::TagPage]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_tag_name_created_earlier_is_found_on_the_tag_stream_and_reused() {
    let (_temporary, core, server) = fixture(vec![]);
    // An earlier request created tag 9 but its reply was lost.
    let page = FavoriteSyncPage {
        items: vec![],
        tags: vec![FavoriteTagChange {
            id: 9,
            name: "新的".into(),
            deleted: false,
            seq: 30,
        }],
        skipped: vec![],
        next_key: b"t2".to_vec(),
        more: false,
        raw: vec![],
    };
    server.tag_pages.lock().unwrap().push_back(page);
    let change = core
        .update_favorite_tags("one", 1, vec![name("新的")], vec![])
        .await
        .unwrap();
    assert_eq!(change.tags[0].id, Some(9));
    assert_eq!(change.tags[0].outcome, FavoriteChangeOutcome::Applied);
    let bind = FavoriteTagBinding {
        item: 1,
        tag: 9,
        name: "新的".into(),
        operation: FavoriteTagOperation::Bind,
    };
    assert_eq!(server.sent(), [Sent::TagPage, Sent::Bind(vec![bind])]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_applied_change_is_reported_even_when_storing_it_fails() {
    let (_temporary, core, server) = fixture(vec![Answer::DropWriteBinding]);
    let change = core.delete_favorite("one", 1).await.unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    assert_eq!(
        change.profile_error.as_deref(),
        Some(codes::PROFILE_WRITES_NOT_ENABLED.as_str())
    );
    assert!(core.favorite("one", 1).is_ok());
    // Without profile writes, the next change is refused before it is sent.
    let refused = core.delete_favorite("one", 2).await.unwrap_err();
    assert!(codes::PROFILE_WRITES_NOT_ENABLED.is(&refused));
    assert_eq!(server.sent(), [Sent::Delete(vec![1])]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_request_that_was_sent_starts_a_sync() {
    let (_temporary, core, _server) = fixture(vec![Answer::NotSubmitted, Answer::Lost]);
    hold_sync(&core);
    assert!(core.delete_favorite("one", 99).await.is_err());
    assert_eq!(queued_sync(&core), None);
    assert!(core.delete_favorite("one", 1).await.is_err());
    assert_eq!(queued_sync(&core), None);
    assert!(core.delete_favorite("one", 1).await.is_err());
    assert_eq!(queued_sync(&core), Some(FavoriteSyncScene::Notified));
    assert!(core.delete_favorite("one", 1).await.is_ok());
    assert_eq!(queued_sync(&core), Some(FavoriteSyncScene::Notified));
}

/// WeChat deletes a tag renamed to the name it already has (seen live), so a
/// repeated rename must not reach it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_a_tag_to_its_current_name_sends_nothing() {
    let (_temporary, core, server) = fixture(vec![]);
    let before = stored_tags(&core);
    let change = core
        .rename_favorite_tag("one", 7, "work".into())
        .await
        .unwrap();
    assert_eq!(change, applied(7));
    assert_eq!(server.sent(), [Sent::TagPage]);
    assert_eq!(queued_sync(&core), None);
    assert_eq!(stored_tags(&core), before);
}

/// A tag renamed elsewhere is compared by its name on the server: the stored
/// name is stale until the tag stream is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_compares_the_name_on_the_tag_stream() {
    let (_temporary, core, server) = fixture(vec![]);
    server
        .tag_pages
        .lock()
        .unwrap()
        .push_back(FavoriteSyncPage {
            items: vec![],
            tags: vec![FavoriteTagChange {
                id: 7,
                name: "play".into(),
                deleted: false,
                seq: 50,
            }],
            skipped: vec![],
            next_key: b"renamed".to_vec(),
            more: false,
            raw: vec![],
        });
    let change = core
        .rename_favorite_tag("one", 7, "play".into())
        .await
        .unwrap();
    assert_eq!(change, applied(7));
    assert_eq!(server.sent(), [Sent::TagPage]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_and_deleting_tags_store_what_the_server_confirms() {
    let renamed = FavoriteTagChange {
        id: 7,
        name: "office".into(),
        deleted: false,
        seq: 40,
    };
    let (_temporary, core, server) = fixture(vec![Answer::Tags(vec![renamed]), Answer::Each(5)]);
    let change = core
        .rename_favorite_tag("one", 7, "office".into())
        .await
        .unwrap();
    assert_eq!(change, applied(7));
    let refused = core.delete_favorite_tag("one", 8).await.unwrap();
    assert_eq!(
        (refused.outcome, refused.service_code),
        (FavoriteChangeOutcome::Refused, Some(5))
    );
    assert_eq!(
        core.delete_favorite_tag("one", 8).await.unwrap(),
        applied(8)
    );
    assert_eq!(stored_tags(&core), [(7, "office".into(), 2)]);
    assert_eq!(
        server.sent(),
        [
            Sent::TagPage,
            Sent::Rename(vec![FavoriteTagRename {
                id: 7,
                name: "office".into()
            }]),
            Sent::DeleteTags(vec![8]),
            Sent::DeleteTags(vec![8]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_favorite_validates_and_submits_once() {
    let (_tmp, core, _server) = fixture(vec![]);
    assert!(core
        .add_favorite("one", FavoriteAddInput::Text { text: "   ".into() },)
        .await
        .is_err());
    assert!(core
        .add_favorite(
            "one",
            FavoriteAddInput::Link {
                title: "bad".into(),
                url: "javascript:alert(1)".into(),
            },
        )
        .await
        .is_err());

    let added = core
        .add_favorite(
            "one",
            FavoriteAddInput::Link {
                title: "Docs".into(),
                url: "https://example.com".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.id, 777);
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
}
