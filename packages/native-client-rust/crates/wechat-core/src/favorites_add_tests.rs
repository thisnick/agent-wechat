//! Adding chat messages to Favorites against a scripted server: what is sent
//! for each kind of message and chat, what the profile keeps, and how a
//! repeat, a refusal and a lost reply are handled. All data is synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use crate::MediaVariant;
use std::collections::VecDeque;
use wechat_protocol::{
    favorites::{
        FavoriteAddReply, FavoriteAddRequest, FavoriteBatch, FavoriteCdnFile,
        FavoriteFastUploadCheck, FavoriteFastUploadResult, FavoriteFileType, FavoriteItemChange,
        FavoriteObject, FavoriteTouchReply, FavoritesInfo, PreparedFavoriteUpload,
    },
    protobuf as p,
};

const OWN: &str = "synthetic_self";

/// One request the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Add(FavoriteAddRequest),
    Touch(u32),
    Details(Vec<u32>),
    /// The data IDs a fast-upload check named.
    Check(Vec<String>),
    /// An upload: file type, file key and plaintext size.
    Upload(FavoriteFileType, String, u32),
}

/// How the server answers the next add; with none left, it adds it as 5.
enum Answer {
    /// Refused with this result and ID.
    Refused(i32, u32),
    /// The reply is lost after the request was sent.
    Lost,
    /// The request stops before it is handed to transport.
    NotSubmitted,
    /// The server holds the request until the gate opens, then adds it as 5.
    Wait(Arc<Gate>),
}

/// A gate the scripted server waits at until the test opens it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    opened: std::sync::Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.opened.wait(open).unwrap();
        }
    }

    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

#[derive(Default)]
struct Server {
    sent: Mutex<Vec<Sent>>,
    answers: Mutex<VecDeque<Answer>>,
    /// Item changes served on the next item page.
    items: Mutex<Vec<FavoriteItemChange>>,
    /// Each item's XML for detail reads.
    details: Mutex<BTreeMap<u32, String>>,
    /// When set, the fast-upload check finds every file.
    find_all: AtomicBool,
}

impl Server {
    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    fn adds(&self) -> Vec<FavoriteAddRequest> {
        self.sent()
            .into_iter()
            .filter_map(|sent| match sent {
                Sent::Add(request) => Some(request),
                _ => None,
            })
            .collect()
    }
}

fn add_reply(ret: i32, id: u32) -> FavoriteAddReply {
    FavoriteAddReply {
        ret,
        id,
        update_seq: 50,
        used_bytes: 100,
        version: 1,
        failed_file_ids: vec![],
        raw: vec![],
    }
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_add(
        &self,
        _: &mut AccountState,
        request: &FavoriteAddRequest,
    ) -> Result<FavoriteAddReply> {
        self.sent.lock().unwrap().push(Sent::Add(request.clone()));
        let answer = self.answers.lock().unwrap().pop_front();
        match answer {
            // Added as favorite 5.
            None => Ok(add_reply(0, 5)),
            Some(Answer::Wait(gate)) => {
                gate.wait();
                Ok(add_reply(0, 5))
            }
            Some(Answer::Refused(ret, id)) => Ok(add_reply(ret, id)),
            Some(Answer::Lost) => bail!("synthetic reply lost"),
            Some(Answer::NotSubmitted) => Err(anyhow::anyhow!("synthetic stop")
                .context(wechat_protocol::NativeRequestNotSubmitted)),
        }
    }
    fn favorites_touch(
        &self,
        _: &mut AccountState,
        id: u32,
        update_time: u32,
    ) -> Result<FavoriteTouchReply> {
        self.sent.lock().unwrap().push(Sent::Touch(id));
        Ok(FavoriteTouchReply {
            ret: 0,
            update_seq: 51,
            update_time,
            raw: vec![],
        })
    }
    /// Thumbnails (data IDs ending in 1) are found; data files are not,
    /// unless every file is to be found.
    fn favorites_check_fast_upload(
        &self,
        _: &mut AccountState,
        checks: &[FavoriteFastUploadCheck],
    ) -> Result<Vec<FavoriteFastUploadResult>> {
        let ids: Vec<String> = checks.iter().map(|check| check.data_id.clone()).collect();
        self.sent.lock().unwrap().push(Sent::Check(ids));
        Ok(checks
            .iter()
            .map(|check| {
                let found = check.data_id.ends_with('1') || self.find_all.load(Ordering::Acquire);
                FavoriteFastUploadResult {
                    data_id: check.data_id.clone(),
                    file_id: if found {
                        "found-thumb".into()
                    } else {
                        String::new()
                    },
                    aes_key: if found {
                        "found-key".into()
                    } else {
                        String::new()
                    },
                    status: 0,
                }
            })
            .collect())
    }
    fn favorites_upload(
        &self,
        _: &mut AccountState,
        prepared: &PreparedFavoriteUpload,
    ) -> Result<FavoriteCdnFile> {
        self.sent.lock().unwrap().push(Sent::Upload(
            prepared.file_type,
            prepared.file_key.clone(),
            prepared.digest.size,
        ));
        Ok(FavoriteCdnFile {
            url: "uploaded-data".into(),
            key: prepared.key_hex(),
            digest: prepared.digest.clone(),
        })
    }
    fn favorites_info(&self, _: &mut AccountState) -> Result<FavoritesInfo> {
        Ok(FavoritesInfo {
            used_bytes: 1,
            total_bytes: 2,
            new_note_upload: false,
            raw: vec![],
        })
    }
    fn favorites_sync_page(
        &self,
        _: &mut AccountState,
        selector: FavoriteSyncSelector,
        _: &[u8],
        _: FavoriteSyncScene,
    ) -> Result<FavoriteSyncPage> {
        let items = match selector {
            FavoriteSyncSelector::Items => std::mem::take(&mut *self.items.lock().unwrap()),
            _ => vec![],
        };
        Ok(FavoriteSyncPage {
            items,
            tags: vec![],
            skipped: vec![],
            next_key: b"next".to_vec(),
            more: false,
            raw: vec![],
        })
    }
    fn favorites_batch_get(&self, _: &mut AccountState, ids: &[u32]) -> Result<FavoriteBatch> {
        self.sent.lock().unwrap().push(Sent::Details(ids.to_vec()));
        let details = self.details.lock().unwrap();
        Ok(FavoriteBatch {
            objects: ids
                .iter()
                .filter_map(|id| {
                    Some(FavoriteObject {
                        id: *id,
                        status: 0,
                        xml: details.get(id)?.clone(),
                        flag: 0,
                        update_time: 30,
                        update_seq: 30,
                        edit_count: 1,
                    })
                })
                .collect(),
            skipped: vec![],
            missing: vec![],
            raw: vec![],
        })
    }
}

fn fixture(answers: Vec<Answer>) -> (tempfile::TempDir, Arc<Core>, Arc<Server>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let server = Arc::new(Server {
        answers: Mutex::new(answers.into()),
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
    (temporary, core, server)
}

/// Store one message and return its API ID.
fn message(core: &Core, kind: u32, from: &str, to: &str, body: &str, server_id: u64) -> String {
    core.apply_sync_command(
        "one",
        &add(kind, from, to, body.as_bytes(), server_id, 300),
        "x",
        "live",
    )
    .unwrap();
    let thread = if from == OWN { to } else { from };
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages(&wechat_profile::MessageQuery {
            chat: Some(thread.into()),
            own_username: Some(OWN.into()),
            limit: Some(50),
            ..Default::default()
        })
        .unwrap()
        .items;
    let row = rows
        .iter()
        .find(|row| row.server_message_id.as_deref() == Some(&server_id.to_string()))
        .unwrap();
    crate::message_id(&row.id).unwrap()
}

fn source_rows(core: &Core, source_id: &str) -> Vec<wechat_profile::FavoriteSourceRow> {
    core.profile_reader("one")
        .unwrap()
        .favorite_source_rows(source_id)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_received_text_is_added_and_a_repeat_moves_its_time() {
    let (_temporary, core, server) = fixture(vec![]);
    let id = message(&core, 1, "peer", OWN, "hello & bye", 700);
    let added = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        (added.id, added.outcome, added.service_code),
        (Some(5), FavoriteChangeOutcome::Applied, None)
    );
    let favorite = added.favorite.unwrap();
    assert_eq!(favorite.summary.description.as_deref(), Some("hello & bye"));
    assert_eq!(favorite.summary.source.source_id.as_deref(), Some("700"));
    let rows = source_rows(&core, "700");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, 5);
    assert_eq!(
        rows[0].upload_status,
        Some(wechat_profile::FavoriteUploadStatus::Uploaded)
    );
    let request = &server.adds()[0];
    assert_eq!((request.item_type, request.source_type), (1, 21));
    assert_eq!(request.source_id, "700");
    assert!(request.client_id.starts_with(&rows[0].local_id.to_string()));
    assert!(request.xml.starts_with(
        "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version><desc>hello &amp; bye</desc>\
         <source sourcetype=\"21\" sourceid=\"700\"><fromusr>peer</fromusr>\
         <tousr>synthetic_self</tousr><realchatname>peer</realchatname><msgid>700</msgid>"
    ));

    let again = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        (again.id, again.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );
    assert_eq!(server.sent().last(), Some(&Sent::Touch(5)));
    assert_eq!(server.adds().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sent_and_group_messages_get_the_official_source() {
    let (_temporary, core, server) = fixture(vec![]);
    let sent = message(&core, 1, OWN, "peer", "mine", 701);
    core.add_favorite("one", &sent).await.unwrap();
    let request = &server.adds()[0];
    assert_eq!(request.source_id, "peer#701");
    assert!(request.xml.contains(
        "<fromusr>peer</fromusr><tousr>peer</tousr><realchatname>synthetic_self</realchatname>"
    ));

    let group = message(&core, 1, "room@chatroom", OWN, "member:\nhi all", 702);
    core.add_favorite("one", &group).await.unwrap();
    let request = &server.adds()[1];
    assert_eq!(
        (request.source_type, request.source_id.as_str()),
        (22, "702")
    );
    assert!(request.xml.contains("<desc>hi all</desc>"));
    assert!(request.xml.contains(
        "<fromusr>room@chatroom</fromusr><tousr>synthetic_self</tousr><realchatname>member</realchatname>"
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_and_locations_are_added() {
    let (_temporary, core, server) = fixture(vec![]);
    let link = message(
        &core,
        49,
        "peer",
        OWN,
        "<msg><appmsg appid=\"wx1234\" sdkver=\"0\"><title>T</title><des>D</des><type>5</type>\
         <url>https://example.com/a</url><thumburl>https://example.com/t.jpg</thumburl></appmsg></msg>",
        703,
    );
    let added = core.add_favorite("one", &link).await.unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
    let request = &server.adds()[0];
    assert_eq!(request.item_type, 5);
    assert!(request
        .xml
        .contains("<appid>wx1234</appid><link>https://example.com/a</link>"));
    assert!(request
        .xml
        .contains("<datalist><dataitem datatype=\"5\" dataid=\""));
    assert!(request.xml.contains(
        "<weburlitem><pagetitle>T</pagetitle><pagedesc>D</pagedesc><clean_url>https://example.com/a</clean_url>\
         <pagethumb_url>https://example.com/t.jpg</pagethumb_url><appmsgshareitem/></weburlitem>"
    ));
    let link = added.favorite.unwrap().link.unwrap();
    assert_eq!(link.url.as_deref(), Some("https://example.com/a"));

    let place = message(
        &core,
        48,
        "peer",
        OWN,
        "<msg><location x=\"31.230416\" y=\"121.473701\" scale=\"15\" label=\"Road\" poiname=\"Park\"/></msg>",
        704,
    );
    core.add_favorite("one", &place).await.unwrap();
    let request = &server.adds()[1];
    assert_eq!(request.item_type, 6);
    assert!(request.xml.ends_with(
        "<locitem><lng>121.47370100000001</lng><lat>31.230416000000002</lat><scale>15</scale>\
         <label>Road</label><poiname>Park</poiname></locitem></favitem>"
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_messages_are_refused_before_anything_is_sent() {
    let (_temporary, core, server) = fixture(vec![]);
    let voice = message(&core, 34, "peer", OWN, "<msg><voicemsg/></msg>", 705);
    let error = core.add_favorite("one", &voice).await.unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE.is(&error));
    let file = message(
        &core,
        49,
        "peer",
        OWN,
        "<msg><appmsg><title>f</title><type>6</type></appmsg></msg>",
        706,
    );
    let error = core.add_favorite("one", &file).await.unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE.is(&error));
    for missing in ["msg_bm90LWpzb24", "nonsense"] {
        let error = core.add_favorite("one", missing).await.unwrap_err();
        assert!(codes::MESSAGE_NOT_FOUND.is(&error), "{error:#}");
    }
    assert!(server.sent().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unsent_add_is_sent_again_with_the_same_client_id() {
    let (_temporary, core, server) = fixture(vec![Answer::Refused(-1, 0), Answer::NotSubmitted]);
    let id = message(&core, 1, "peer", OWN, "hello", 700);
    let refused = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        (refused.id, refused.outcome, refused.service_code),
        (None, FavoriteChangeOutcome::Refused, Some(-1))
    );
    assert!(refused.favorite.is_none());
    assert_eq!(
        source_rows(&core, "700")[0].upload_status,
        Some(wechat_profile::FavoriteUploadStatus::Failed)
    );
    let stopped = core.add_favorite("one", &id).await.unwrap_err();
    assert!(stopped.is::<wechat_protocol::NativeRequestNotSubmitted>());
    let added = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
    let adds = server.adds();
    assert_eq!(adds.len(), 3);
    assert!(adds.iter().all(|request| *request == adds[0]));
    assert_eq!(source_rows(&core, "700").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_is_checked_with_one_sync() {
    let (_temporary, core, server) = fixture(vec![Answer::Lost, Answer::Lost]);
    let id = message(&core, 1, "peer", OWN, "hello", 700);
    // The sync shows nothing: unconfirmed, and the row stays pending.
    let unconfirmed = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        (unconfirmed.id, unconfirmed.outcome),
        (None, FavoriteChangeOutcome::Unconfirmed)
    );
    let pending = source_rows(&core, "700");
    assert_eq!((pending.len(), pending[0].id), (1, 0));

    // The repeat is lost too, but the favorite has arrived by sync.
    server.items.lock().unwrap().push(FavoriteItemChange {
        id: 9,
        kind: 1,
        flag: 0,
        update_time: 30,
        update_seq: 30,
    });
    let stored = server.adds()[0]
        .xml
        .replace("</favitem>", "<taglist></taglist></favitem>");
    server.details.lock().unwrap().insert(9, stored);
    let applied = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        (applied.id, applied.outcome),
        (Some(9), FavoriteChangeOutcome::Applied)
    );
    assert_eq!(
        applied
            .favorite
            .unwrap()
            .summary
            .source
            .source_id
            .as_deref(),
        Some("700")
    );
    let adds = server.adds();
    assert_eq!(adds.len(), 2);
    assert_eq!(adds[0], adds[1]);
    assert!(server.sent().contains(&Sent::Details(vec![9])));

    // Adding once more moves the synced favorite's time.
    core.add_favorite("one", &id).await.unwrap();
    assert_eq!(server.sent().last(), Some(&Sent::Touch(9)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_is_uploaded_to_favorites_before_it_is_added() {
    let (_temporary, core, server) = fixture(vec![]);
    let id = cached_picture(&core, 710);
    let data = vec![7u8; 4000];
    let thumb = vec![9u8; 300];
    let added = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
    let request = &server.adds()[0];
    assert_eq!(request.item_type, 2);
    let data_id = request.xml.split("dataid=\"").nth(1).unwrap()[..32].to_owned();
    let data_digest = wechat_protocol::favorites::FavoriteFileDigest::of(&data).unwrap();
    let thumb_digest = wechat_protocol::favorites::FavoriteFileDigest::of(&thumb).unwrap();
    let key = wechat_protocol::favorites::favorite_file_key(&data_id, &data_digest.full_md5, false);
    let sent = server.sent();
    assert_eq!(
        sent[..2],
        [
            Sent::Check(vec![format!("{data_id}0"), format!("{data_id}1")]),
            Sent::Upload(FavoriteFileType::Image, key, 4000),
        ]
    );
    let expected =
        "<thumbfullsize>300</thumbfullsize><cdn_dataurl>uploaded-data</cdn_dataurl><cdn_datakey>";
    assert!(request.xml.contains(expected), "{}", request.xml);
    assert!(request.xml.contains(&format!(
        "<cdn_thumburl>found-thumb</cdn_thumburl><cdn_thumbkey>found-key</cdn_thumbkey>\
         <head256md5>{}</head256md5><fullmd5>{}</fullmd5><thumbhead256md5>{}</thumbhead256md5>\
         <thumbfullmd5>{}</thumbfullmd5><fullsize>4000</fullsize></dataitem>",
        data_digest.head256md5,
        data_digest.full_md5,
        thumb_digest.head256md5,
        thumb_digest.full_md5
    )));

    // Adding it again only moves its time: nothing is uploaded.
    core.add_favorite("one", &id).await.unwrap();
    assert_eq!(server.sent().last(), Some(&Sent::Touch(5)));
    assert_eq!(server.sent().len(), sent.len() + 1);
}

#[test]
fn a_video_length_comes_from_its_playlength() {
    assert_eq!(
        media::video_seconds("<msg><videomsg playlength=\"12\" length=\"4000\"/></msg>"),
        12
    );
    assert_eq!(media::video_seconds("<msg><videomsg/></msg>"), 0);
    assert_eq!(media::video_seconds("not xml"), 0);
}

/// A cached picture message with its data and thumbnail stored.
fn cached_picture(core: &Core, server_id: u64) -> String {
    let id = message(
        core,
        3,
        "peer",
        OWN,
        "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-standard' \
         length='4000' cdnthumburl='synthetic-thumb' cdnthumbaeskey='09090909090909090909090909090909' \
         cdnthumblength='300'/></msg>",
        server_id,
    );
    for asset in core.media_assets("one", &id).unwrap() {
        let (bytes, variant) = if asset.variant == MediaVariant::Thumbnail {
            (vec![9u8; 300], MediaVariant::Thumbnail)
        } else {
            (vec![7u8; 4000], asset.variant)
        };
        let _ = core.cache_asset("one", &asset.id, &bytes, "image/jpeg", Some(variant), None);
    }
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_the_server_did_not_find_are_uploaded_again_for_the_same_client_id() {
    let (_temporary, core, server) = fixture(vec![Answer::Refused(
        wechat_protocol::favorites::ADD_MISSING_FILES,
        0,
    )]);
    let id = cached_picture(&core, 711);
    let refused = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(
        refused.service_code,
        Some(wechat_protocol::favorites::ADD_MISSING_FILES)
    );
    let uploads = |sent: &[Sent]| {
        sent.iter()
            .filter(|sent| matches!(sent, Sent::Upload(..)))
            .count()
    };
    assert_eq!(uploads(&server.sent()), 1);
    // The reply named no files, so every file is looked up and uploaded
    // again before the same add is repeated.
    let added = core.add_favorite("one", &id).await.unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
    let sent = server.sent();
    assert_eq!(uploads(&sent), 2);
    let checks = sent
        .iter()
        .filter(|sent| matches!(sent, Sent::Check(_)))
        .count();
    assert_eq!(checks, 2);
    let adds = server.adds();
    assert_eq!(adds.len(), 2);
    assert_eq!(adds[0].client_id, adds[1].client_id);
    // The first upload's key is not reused: each upload has a new key.
    assert_ne!(adds[0].xml, adds[1].xml);
    assert!(adds[1]
        .xml
        .contains("<cdn_dataurl>uploaded-data</cdn_dataurl>"));
    assert!(adds[1]
        .xml
        .contains("<cdn_thumburl>found-thumb</cdn_thumburl>"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_adds_of_one_message_make_one_favorite() {
    let (_temporary, core, server) = fixture(vec![]);
    let id = message(&core, 1, "peer", OWN, "hello", 700);
    let (first, second) =
        tokio::join!(core.add_favorite("one", &id), core.add_favorite("one", &id));
    assert_eq!(first.unwrap().id, Some(5));
    assert_eq!(second.unwrap().id, Some(5));
    assert_eq!(server.adds().len(), 1);
    assert!(server.sent().contains(&Sent::Touch(5)));
    assert_eq!(source_rows(&core, "700").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_on_its_own_is_added_from_the_account_and_a_repeat_moves_its_time() {
    let (_temporary, core, server) = fixture(vec![]);
    let added = core.add_favorite_text("one", "hello").await.unwrap();
    assert_eq!(
        (added.id, added.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );
    // The MD5 of "hello", computed outside this crate.
    let source_id = "5d41402abc4b2a76b9719d911017c592";
    let request = &server.adds()[0];
    assert_eq!((request.item_type, request.source_type), (1, 6));
    assert_eq!(request.source_id, source_id);
    assert!(request.xml.starts_with(&format!(
        "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version><desc>hello</desc>\
         <source sourcetype=\"6\" sourceid=\"{source_id}\"><fromusr>synthetic_self</fromusr>\
         <createtime>"
    )));
    assert!(request.xml.ends_with("</createtime></source></favitem>"));
    let rows = source_rows(&core, source_id);
    assert_eq!(rows.len(), 1);
    assert!(request.client_id.starts_with(&rows[0].local_id.to_string()));

    let again = core.add_favorite_text("one", "hello").await.unwrap();
    assert_eq!(
        (again.id, again.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );
    assert_eq!(server.sent().last(), Some(&Sent::Touch(5)));
    assert_eq!(server.adds().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_text_or_text_with_nul_is_refused_before_anything_is_sent() {
    let (_temporary, core, server) = fixture(vec![]);
    for text in ["", "a\0b"] {
        let error = core.add_favorite_text("one", text).await.unwrap_err();
        assert!(codes::INVALID_FAVORITE_TEXT.is(&error), "{error:#}");
    }
    assert!(server.sent().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_add_the_caller_stops_waiting_for_still_holds_the_add_lock() {
    let gate = Arc::new(Gate::default());
    let (_temporary, core, server) = fixture(vec![Answer::Wait(gate.clone())]);
    let id = message(&core, 1, "peer", OWN, "hello", 700);
    let add = |core: Arc<Core>, id: String| {
        tokio::spawn(async move { core.add_favorite("one", &id).await })
    };
    let first = add(core.clone(), id.clone());
    // The first add's request has reached the server, which holds it.
    while server.adds().is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // The caller stops waiting, as a client that disconnects does.
    first.abort();
    let _ = first.await;
    let second = add(core.clone(), id.clone());
    // Give a second add the chance to run beside the first, as it would if
    // the lock had been let go.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(server.adds().len(), 1);
    gate.open();
    let second = second.await.unwrap().unwrap();
    assert_eq!(
        (second.id, second.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );
    assert_eq!(server.adds().len(), 1);
    assert_eq!(server.sent().last(), Some(&Sent::Touch(5)));
    assert_eq!(source_rows(&core, "700").len(), 1);
}

#[path = "favorites_add_note_tests.rs"]
mod note;
