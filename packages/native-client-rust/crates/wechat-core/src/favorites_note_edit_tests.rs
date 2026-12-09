//! Editing a note's text against a scripted server: what the edit sends, how
//! an applied edit, a version conflict (another device's and our own) and a
//! lost reply end, and which favorites are refused before anything is sent.
//! All data is synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::collections::VecDeque;
use wechat_protocol::{
    favorites::{
        favorite_note_body_digest, favorite_note_html, parse_favorite_note, FavoriteBatch,
        FavoriteCdnFile, FavoriteEditReply, FavoriteFastUploadCheck, FavoriteFastUploadResult,
        FavoriteItemChange, FavoriteObject, FavoritesInfo, PreparedFavoriteUpload,
        EDIT_VERSION_CONFLICT,
    },
    protobuf as p,
};

const NOTE_ID: u32 = 7;
const SOURCE: &str = "65a89896fc06f30051299549562a4c70";
const OTHER_DEVICE: &str = "b3RoZXItZGV2aWNlLWlkLTE=";

/// One request the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Check(Vec<String>),
    Upload(u32),
    Edit(u32, String),
    Details(Vec<u32>),
}

/// How the server answers the next edit; with none left, it stores it.
enum Answer {
    /// Refused with this result; the reply carries this server copy and
    /// device.
    Refused(i32, String, String),
    /// Refused with a version conflict whose server copy is the edit itself,
    /// saved by the device that sent it.
    OwnConflict,
    /// The reply is lost after the request was sent.
    Lost,
    /// The server stores the edit, but the reply is lost.
    LostAfterStoring,
}

#[derive(Default)]
struct Server {
    sent: Mutex<Vec<Sent>>,
    answers: Mutex<VecDeque<Answer>>,
    /// Item changes served on the next item page.
    items: Mutex<Vec<FavoriteItemChange>>,
    /// Each item's XML for detail reads.
    details: Mutex<BTreeMap<u32, String>>,
}

impl Server {
    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    fn edits(&self) -> Vec<String> {
        self.sent()
            .into_iter()
            .filter_map(|sent| match sent {
                Sent::Edit(_, xml) => Some(xml),
                _ => None,
            })
            .collect()
    }

    /// Serve `xml` as the note's new detail on the next sync.
    fn change_note(&self, xml: String, seq: u32) {
        self.items.lock().unwrap().push(FavoriteItemChange {
            id: NOTE_ID,
            kind: 18,
            flag: 0,
            update_time: seq,
            update_seq: seq,
        });
        self.details.lock().unwrap().insert(NOTE_ID, xml);
    }
}

/// The server's copy of a client's XML: the same with the elements the
/// server adds.
fn server_copy(xml: &str) -> String {
    xml.replace(
        "</favitem>",
        "<taglist></taglist><tagidlist></tagidlist><startype>0</startype>\
         <starbizkey></starbizkey></favitem>",
    )
}

fn reply(ret: i32, xml: String, device_id: String) -> FavoriteEditReply {
    FavoriteEditReply {
        ret,
        xml,
        update_seq: 60,
        update_time: 1_800_000_060,
        device_id,
        failed_file_ids: vec![],
        raw: vec![],
    }
}

/// The `<deviceid>` of a client's XML.
fn device_of(xml: &str) -> String {
    parse_favorite_note(xml).unwrap().device_id
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_edit(
        &self,
        _: &mut AccountState,
        id: u32,
        xml: &str,
    ) -> Result<FavoriteEditReply> {
        self.sent
            .lock()
            .unwrap()
            .push(Sent::Edit(id, xml.to_owned()));
        let answer = self.answers.lock().unwrap().pop_front();
        match answer {
            None => Ok(reply(0, server_copy(xml), device_of(xml))),
            Some(Answer::Refused(ret, copy, device)) => Ok(reply(ret, copy, device)),
            Some(Answer::OwnConflict) => Ok(reply(
                EDIT_VERSION_CONFLICT,
                server_copy(xml),
                device_of(xml),
            )),
            Some(Answer::Lost) => bail!("synthetic reply lost"),
            Some(Answer::LostAfterStoring) => {
                self.change_note(server_copy(xml), 40);
                bail!("synthetic reply lost")
            }
        }
    }
    /// No body file is on the CDN yet.
    fn favorites_check_fast_upload(
        &self,
        _: &mut AccountState,
        checks: &[FavoriteFastUploadCheck],
    ) -> Result<Vec<FavoriteFastUploadResult>> {
        let ids = checks.iter().map(|check| check.data_id.clone()).collect();
        self.sent.lock().unwrap().push(Sent::Check(ids));
        Ok(checks
            .iter()
            .map(|check| FavoriteFastUploadResult {
                data_id: check.data_id.clone(),
                file_id: String::new(),
                aes_key: String::new(),
                status: 0,
            })
            .collect())
    }
    fn favorites_upload(
        &self,
        _: &mut AccountState,
        prepared: &PreparedFavoriteUpload,
    ) -> Result<FavoriteCdnFile> {
        self.sent
            .lock()
            .unwrap()
            .push(Sent::Upload(prepared.digest.size));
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
                    let xml = details.get(id)?.clone();
                    let version = parse_favorite_note(&xml).map_or(1, |note| note.version);
                    Some(FavoriteObject {
                        id: *id,
                        status: 0,
                        xml,
                        flag: 0,
                        update_time: 30,
                        update_seq: 30 + version,
                        edit_count: version,
                    })
                })
                .collect(),
            skipped: vec![],
            missing: vec![],
            raw: vec![],
        })
    }
}

/// A stored text note in the server's form, saved by `device` at `version`,
/// with `extra` data items after its text item.
fn stored_note(version: u32, device: &str, extra: &str) -> String {
    server_copy(&format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>{version}</version>\
         <deviceid>{device}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"{SOURCE}\">\
         <fromusr>synthetic_self</fromusr><createtime>1800000000</createtime></source>\
         <datalist><dataitem datatype=\"8\" dataid=\"0123456789abcdef0123456789abcdef\" \
         datasourceid=\"{SOURCE}\" htmlid=\"WeNoteHtmlFile\"><datafmt>.htm</datafmt>\
         <datatitle>0123456789abcdef0123456789abcdef.htm</datatitle><datadesc>12B</datadesc>\
         <cdn_dataurl>old-file</cdn_dataurl><cdn_datakey>00112233445566778899aabbccddeeff</cdn_datakey>\
         <head256md5>1</head256md5><fullmd5>1</fullmd5><fullsize>12</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\" htmlid=\"-1\">\
         <datadesc>first line\n</datadesc></dataitem>{extra}</datalist></favitem>"
    ))
}

/// A core whose profile holds favorite `NOTE_ID` of `kind` with `xml`.
async fn fixture(
    kind: i32,
    xml: String,
    answers: Vec<Answer>,
) -> (tempfile::TempDir, Arc<Core>, Arc<Server>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let server = Arc::new(Server::default());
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
    server.items.lock().unwrap().push(FavoriteItemChange {
        id: NOTE_ID,
        kind,
        flag: 0,
        update_time: 20,
        update_seq: 20,
    });
    server.details.lock().unwrap().insert(NOTE_ID, xml);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Login)
        .await
        .unwrap();
    server.sent.lock().unwrap().clear();
    *server.answers.lock().unwrap() = answers.into();
    (temporary, core, server)
}

fn stored(core: &Core) -> wechat_profile::FavoriteItem {
    core.profile_reader("one")
        .unwrap()
        .favorite_item(NOTE_ID)
        .unwrap()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_uploads_a_new_body_and_replaces_the_whole_note() {
    let (_temporary, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let before = stored(&core);
    let text = "first line\nsecond & last";
    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (change.id, change.outcome, change.service_code),
        (NOTE_ID, FavoriteChangeOutcome::Applied, None)
    );
    assert_eq!(change.profile_error, None);
    let html = favorite_note_html(text);
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let xml = server.edits().remove(0);
    let edited = parse_favorite_note(&xml).unwrap();
    let device = favorite_note_device_id(&state().device.device_id).unwrap();
    // The same source, this device, one more version, no server elements.
    assert_eq!(
        (
            edited.version,
            edited.device_id.as_str(),
            edited.source_id.as_str(),
            edited.created_at
        ),
        (2, device.as_str(), SOURCE, 1_800_000_000)
    );
    assert!(!xml.contains("taglist") && !xml.contains("startype"));
    // A new body file and text item, each with a new data ID.
    let body_id = xml.split("dataid=\"").nth(1).unwrap()[..32].to_owned();
    assert_ne!(body_id, "0123456789abcdef0123456789abcdef");
    assert!(!xml.contains("fedcba9876543210fedcba9876543210"));
    assert!(xml.contains(&format!(
        "<datadesc>{}B</datadesc><cdn_dataurl>uploaded-data</cdn_dataurl>",
        html.len()
    )));
    assert!(xml.contains(&format!("<fullmd5>{}</fullmd5>", digest.full_md5)));
    assert!(xml.ends_with(
        "htmlid=\"-1\"><datadesc>first line\nsecond &amp; last\n</datadesc></dataitem>\
         </datalist></favitem>"
    ));
    assert_eq!(
        server.sent()[..3],
        [
            Sent::Check(vec![format!("{body_id}0")]),
            Sent::Upload(html.len() as u32),
            Sent::Edit(NOTE_ID, xml.clone()),
        ]
    );
    // The row holds the server's copy, its sequence and one more edit.
    let after = stored(&core);
    assert_eq!(after.content, server_copy(&xml));
    assert_eq!(
        (after.update_seq, after.update_time, after.version),
        (60, 1_800_000_060, before.version + 1)
    );

    // A second edit is made from the first one's result.
    core.edit_favorite_note("one", NOTE_ID, "third")
        .await
        .unwrap();
    let second = parse_favorite_note(&server.edits()[1]).unwrap();
    assert_eq!(second.version, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_with_another_device_is_refused_and_nothing_is_stored() {
    let newer = stored_note(2, OTHER_DEVICE, "");
    let answer = Answer::Refused(EDIT_VERSION_CONFLICT, newer, OTHER_DEVICE.into());
    let (_temporary, core, server) =
        fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![answer]).await;
    let before = stored(&core);
    let change = core
        .edit_favorite_note("one", NOTE_ID, "mine")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.service_code),
        (FavoriteChangeOutcome::Refused, Some(EDIT_VERSION_CONFLICT))
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(stored(&core).content, before.content);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_with_our_own_edit_counts_as_applied() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![Answer::OwnConflict],
    )
    .await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "mine")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.service_code),
        (FavoriteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_refusal_is_reported_with_its_code() {
    let answer = Answer::Refused(-399, String::new(), String::new());
    let (_temporary, core, _server) =
        fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![answer]).await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "mine")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.service_code),
        (FavoriteChangeOutcome::Refused, Some(-399))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_is_checked_with_one_sync() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![Answer::Lost, Answer::LostAfterStoring],
    )
    .await;
    // The sync shows no change: unconfirmed, and nothing was stored.
    let change = core
        .edit_favorite_note("one", NOTE_ID, "lost")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Unconfirmed);
    assert_eq!(
        parse_favorite_note(&stored(&core).content).unwrap().version,
        1
    );

    // Lost again, but the server stored it and the sync brings it: applied.
    let change = core
        .edit_favorite_note("one", NOTE_ID, "lost again")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    assert_eq!(stored(&core).content, server_copy(&server.edits()[1]));
    assert!(server.sent().contains(&Sent::Details(vec![NOTE_ID])));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_stored_note_of_plain_text_is_edited() {
    let picture = "<dataitem datatype=\"2\" dataid=\"33333333333333333333333333333333\" \
                   datasourceid=\"x\" htmlid=\"WeNote_1\"><datafmt>jpg</datafmt></dataitem>";
    let (_temporary, core, server) =
        fixture(18, stored_note(1, OTHER_DEVICE, picture), vec![]).await;
    let error = core
        .edit_favorite_note("one", NOTE_ID, "x")
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_NOTE.is(&error), "{error:#}");
    let error = core.edit_favorite_note("one", 99, "x").await.unwrap_err();
    assert!(codes::FAVORITE_NOT_FOUND.is(&error), "{error:#}");
    let error = core
        .edit_favorite_note("one", NOTE_ID, "\n")
        .await
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_TEXT.is(&error), "{error:#}");
    assert!(server.sent().is_empty());

    let text = "<favitem type=\"1\"><desc>plain</desc><source sourcetype=\"6\" sourceid=\"t\">\
                <fromusr>synthetic_self</fromusr></source></favitem>";
    let (_temporary, core, server) = fixture(1, text.into(), vec![]).await;
    let error = core
        .edit_favorite_note("one", NOTE_ID, "x")
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_NOT_A_NOTE.is(&error), "{error:#}");
    assert!(server.sent().is_empty());
}
