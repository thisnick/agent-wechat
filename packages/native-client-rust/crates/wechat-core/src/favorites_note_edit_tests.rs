//! Editing a note's text against a scripted server: what the edit sends, how
//! an applied edit, a version conflict (another device's and our own), a lost
//! reply, a pre-edit refresh, a post-upload rebuild, a fast-upload hit and a
//! not-sent failure end, and which favorites are refused. All data is
//! synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::collections::VecDeque;
use wechat_protocol::{
    favorites::{
        favorite_note_body_digest, favorite_note_html, parse_favorite_note, FavoriteBatch,
        FavoriteCdnFile, FavoriteEditReply, FavoriteFastUploadCheck, FavoriteFastUploadResult,
        FavoriteItemChange, FavoriteObject, FavoriteTagChange, FavoritesInfo,
        PreparedFavoriteUpload, EDIT_VERSION_CONFLICT,
    },
    protobuf as p,
};

const NOTE_ID: u32 = 7;
const SOURCE: &str = "65a89896fc06f30051299549562a4c70";
const OTHER_DEVICE: &str = "b3RoZXItZGV2aWNlLWlkLTE=";

/// One request the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Info,
    Sync(FavoriteSyncSelector),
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
    /// saved by the device that sent it, with `update_seq = 0`.
    OwnConflict,
    /// Applied (`ret == 0`) with an empty XML in the reply.
    EmptyReply,
    /// Stopped before the request reached transport.
    NotSent,
    /// The reply is lost after the request was sent.
    Lost,
    /// The server stores the edit, but the reply is lost.
    LostAfterStoring,
    /// The reply is lost, and a sync brings `xml` instead of our edit.
    LostWithServerCopy(String),
}

struct DetailEntry {
    xml: String,
    seq: u32,
}

struct Server {
    sent: Mutex<Vec<Sent>>,
    answers: Mutex<VecDeque<Answer>>,
    /// Item changes served on the next item page.
    items: Mutex<Vec<FavoriteItemChange>>,
    /// Tag changes served on the next tag page.
    tags: Mutex<Vec<FavoriteTagChange>>,
    /// Each item's XML and sequence for detail reads.
    details: Mutex<BTreeMap<u32, DetailEntry>>,
    /// When set, 8756 reports a hit with this `(file_id, aes_key)`.
    fast_upload_hit: Mutex<Option<(String, String)>>,
    /// When true, 402 omits every requested item as missing.
    omit_details: Mutex<bool>,
    /// Optional hook run during `favorites_upload`, while the account lock is
    /// released.
    on_upload: Mutex<Option<Box<dyn Fn() + Send>>>,
    next_seq: Mutex<u32>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            sent: Mutex::default(),
            answers: Mutex::default(),
            items: Mutex::default(),
            tags: Mutex::default(),
            details: Mutex::default(),
            fast_upload_hit: Mutex::default(),
            omit_details: Mutex::default(),
            on_upload: Mutex::default(),
            next_seq: Mutex::new(60),
        }
    }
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

    fn take_seq(&self) -> u32 {
        let mut seq = self.next_seq.lock().unwrap();
        let current = *seq;
        *seq += 1;
        current
    }

    fn set_detail(&self, id: u32, xml: String, seq: u32) {
        self.details
            .lock()
            .unwrap()
            .insert(id, DetailEntry { xml, seq });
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
        self.set_detail(NOTE_ID, xml, seq);
    }
}

/// The server's copy of a client's XML: the same with the elements the
/// server adds, without duplicating tag lists already carried by the client.
fn server_copy(xml: &str) -> String {
    let mut suffix = String::new();
    if !xml.contains("<taglist>") && !xml.contains("<taglist/>") {
        suffix.push_str("<taglist></taglist>");
    }
    if !xml.contains("<tagidlist>") && !xml.contains("<tagidlist/>") {
        suffix.push_str("<tagidlist></tagidlist>");
    }
    suffix.push_str("<startype>0</startype><starbizkey></starbizkey></favitem>");
    xml.replace("</favitem>", &suffix)
}

fn reply(ret: i32, xml: String, device_id: String, seq: u32) -> FavoriteEditReply {
    FavoriteEditReply {
        ret,
        xml,
        update_seq: seq,
        update_time: if seq == 0 { 0 } else { 1_800_000_000 + seq },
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
            None => {
                let seq = self.take_seq();
                let copy = server_copy(xml);
                self.set_detail(id, copy.clone(), seq);
                Ok(reply(0, copy, device_of(xml), seq))
            }
            Some(Answer::EmptyReply) => {
                let seq = self.take_seq();
                self.set_detail(id, server_copy(xml), seq);
                Ok(reply(0, String::new(), device_of(xml), seq))
            }
            Some(Answer::Refused(ret, copy, device)) => Ok(reply(ret, copy, device, 0)),
            Some(Answer::OwnConflict) => {
                let seq = self.take_seq();
                let copy = server_copy(xml);
                self.set_detail(id, copy.clone(), seq);
                Ok(reply(EDIT_VERSION_CONFLICT, copy, device_of(xml), 0))
            }
            Some(Answer::NotSent) => Err(anyhow::anyhow!("synthetic not sent")
                .context(wechat_protocol::NativeRequestNotSubmitted)),
            Some(Answer::Lost) => bail!("synthetic reply lost"),
            Some(Answer::LostAfterStoring) => {
                let seq = self.take_seq();
                self.change_note(server_copy(xml), seq);
                bail!("synthetic reply lost")
            }
            Some(Answer::LostWithServerCopy(copy)) => {
                let seq = self.take_seq();
                self.change_note(copy, seq);
                bail!("synthetic reply lost")
            }
        }
    }
    fn favorites_check_fast_upload(
        &self,
        _: &mut AccountState,
        checks: &[FavoriteFastUploadCheck],
    ) -> Result<Vec<FavoriteFastUploadResult>> {
        let ids = checks.iter().map(|check| check.data_id.clone()).collect();
        self.sent.lock().unwrap().push(Sent::Check(ids));
        let hit = self.fast_upload_hit.lock().unwrap().clone();
        Ok(checks
            .iter()
            .map(|check| match &hit {
                Some((file_id, aes_key)) => FavoriteFastUploadResult {
                    data_id: check.data_id.clone(),
                    file_id: file_id.clone(),
                    aes_key: aes_key.clone(),
                    status: 0,
                },
                None => FavoriteFastUploadResult {
                    data_id: check.data_id.clone(),
                    file_id: String::new(),
                    aes_key: String::new(),
                    status: 0,
                },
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
        if let Some(hook) = self.on_upload.lock().unwrap().take() {
            hook();
        }
        Ok(FavoriteCdnFile {
            url: "uploaded-data".into(),
            key: prepared.key_hex(),
            digest: prepared.digest.clone(),
        })
    }
    fn favorites_info(&self, _: &mut AccountState) -> Result<FavoritesInfo> {
        self.sent.lock().unwrap().push(Sent::Info);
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
        self.sent.lock().unwrap().push(Sent::Sync(selector));
        let (items, tags) = match selector {
            FavoriteSyncSelector::Items => {
                (std::mem::take(&mut *self.items.lock().unwrap()), vec![])
            }
            FavoriteSyncSelector::Tags => (vec![], std::mem::take(&mut *self.tags.lock().unwrap())),
            _ => (vec![], vec![]),
        };
        Ok(FavoriteSyncPage {
            items,
            tags,
            skipped: vec![],
            next_key: b"next".to_vec(),
            more: false,
            raw: vec![],
        })
    }
    fn favorites_batch_get(&self, _: &mut AccountState, ids: &[u32]) -> Result<FavoriteBatch> {
        self.sent.lock().unwrap().push(Sent::Details(ids.to_vec()));
        if *self.omit_details.lock().unwrap() {
            return Ok(FavoriteBatch {
                objects: vec![],
                skipped: vec![],
                missing: ids.to_vec(),
                raw: vec![],
            });
        }
        let details = self.details.lock().unwrap();
        Ok(FavoriteBatch {
            objects: ids
                .iter()
                .filter_map(|id| {
                    let entry = details.get(id)?;
                    let version = parse_favorite_note(&entry.xml).map_or(1, |note| note.version);
                    Some(FavoriteObject {
                        id: *id,
                        status: 0,
                        xml: entry.xml.clone(),
                        flag: 0,
                        update_time: 1_800_000_000 + entry.seq,
                        update_seq: entry.seq,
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

/// Add `<taglist>` and `<tagidlist>` to a note's XML.
fn with_tag(xml: &str, tag_id: u32, tag_name: &str) -> String {
    xml.replace(
        "<taglist></taglist><tagidlist></tagidlist>",
        &format!(
            "<taglist><tag>{tag_name}</tag></taglist>\
             <tagidlist><tagid>{tag_id}</tagid></tagidlist>"
        ),
    )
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
    server.set_detail(NOTE_ID, xml, 20);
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

fn own_device() -> String {
    favorite_note_device_id(&state().device.device_id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_uploads_a_new_body_and_replaces_the_whole_note() {
    let (_temporary, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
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
    let device = own_device();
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
    let body_id = edited.body_data_id.clone();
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
        server.sent()[..4],
        [
            Sent::Details(vec![NOTE_ID]),
            Sent::Check(vec![format!("{body_id}0")]),
            Sent::Upload(html.len() as u32),
            Sent::Edit(NOTE_ID, xml.clone()),
        ]
    );
    // The row holds the server's copy, its sequence and the sent version.
    let after = stored(&core);
    assert_eq!(after.content, server_copy(&xml));
    assert_eq!(
        (after.update_seq, after.update_time, after.version),
        (60, 1_800_000_060, 2)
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

    // Same device and same version (v2), but a different body dataid: still
    // refused, not mistaken for our own edit.
    let other_own = stored_note(2, &own_device(), "");
    server.answers.lock().unwrap().push_back(Answer::Refused(
        EDIT_VERSION_CONFLICT,
        other_own,
        own_device(),
    ));
    let change = core
        .edit_favorite_note("one", NOTE_ID, "different body")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.service_code),
        (FavoriteChangeOutcome::Refused, Some(EDIT_VERSION_CONFLICT))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_with_our_own_edit_stores_the_xml_and_allows_a_follow_up_edit() {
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
        (change.outcome, change.service_code, change.profile_error),
        (FavoriteChangeOutcome::Applied, None, None)
    );
    let sent_xml = server.edits().remove(0);
    // The server copy from the -435 reply was stored immediately, even with
    // update_seq = 0.
    let after = stored(&core);
    assert_eq!(after.content, server_copy(&sent_xml));
    assert_eq!(after.version, 2);

    // A follow-up edit immediately builds version 3 and succeeds.
    let second = core
        .edit_favorite_note("one", NOTE_ID, "after own conflict")
        .await
        .unwrap();
    assert_eq!(second.outcome, FavoriteChangeOutcome::Applied);
    let second_xml = server.edits()[1].clone();
    assert_eq!(parse_favorite_note(&second_xml).unwrap().version, 3);
    assert_eq!(stored(&core).version, 3);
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
async fn a_lost_reply_where_another_edit_saved_the_same_version_is_unconfirmed() {
    // Another device saved version 2 while our reply was lost.
    let other_v2 = stored_note(2, OTHER_DEVICE, "");
    let (_temporary, core, _server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![Answer::LostWithServerCopy(other_v2)],
    )
    .await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "mine")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Unconfirmed);
    assert_eq!(
        parse_favorite_note(&stored(&core).content)
            .unwrap()
            .device_id,
        OTHER_DEVICE
    );

    // Same device and same version (v3), but a different body dataid: still
    // unconfirmed.
    let same_device_other_body = stored_note(3, &own_device(), "");
    let (_temporary, core, _server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, ""),
        vec![Answer::LostWithServerCopy(same_device_other_body)],
    )
    .await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "mine again")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Unconfirmed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tagged_note_keeps_its_tags_across_an_edit_and_sync() {
    let tagged = with_tag(&stored_note(1, OTHER_DEVICE, ""), 5, "Work");
    let (_temporary, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    server.tags.lock().unwrap().push(FavoriteTagChange {
        id: 5,
        name: "Work".into(),
        deleted: false,
        seq: 1,
    });
    server.change_note(tagged, 30);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    server.sent.lock().unwrap().clear();

    let change = core
        .edit_favorite_note("one", NOTE_ID, "still tagged")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    let sent_xml = server.edits().remove(0);
    assert!(sent_xml.ends_with(
        "</datalist><taglist><tag>Work</tag></taglist>\
         <tagidlist><tagid>5</tagid></tagidlist></favitem>"
    ));
    let immediate = core.favorite("one", NOTE_ID).await.unwrap();
    assert_eq!(immediate.summary.tags.len(), 1);
    assert_eq!(immediate.summary.tags[0].id, 5);
    assert_eq!(immediate.summary.tags[0].name.as_deref(), Some("Work"));

    // Simulate the follow-up sync delivering the edited note's item change + 402.
    server.change_note(server_copy(&sent_xml), 70);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    let synced = core.favorite("one", NOTE_ID).await.unwrap();
    assert_eq!(synced.summary.tags.len(), 1);
    assert_eq!(synced.summary.tags[0].id, 5);
    assert_eq!(synced.summary.tags[0].name.as_deref(), Some("Work"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_8756_hit_skips_the_upload() {
    let (_temporary, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    *server.fast_upload_hit.lock().unwrap() = Some((
        "fast-upload-file-id".into(),
        "11223344556677889900aabbccddeeff".into(),
    ));
    let change = core
        .edit_favorite_note("one", NOTE_ID, "cached body")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    assert!(
        !server
            .sent()
            .iter()
            .any(|sent| matches!(sent, Sent::Upload(_))),
        "upload should be skipped on 8756 hit: {:?}",
        server.sent()
    );
    let xml = server.edits().remove(0);
    assert!(xml.contains("<cdn_dataurl>fast-upload-file-id</cdn_dataurl>"));
    assert!(xml.contains("<cdn_datakey>11223344556677889900aabbccddeeff</cdn_datakey>"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_with_a_body_item_and_no_text_item_can_be_edited() {
    let body_only = stored_note(1, OTHER_DEVICE, "").replace(
        "<dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\" htmlid=\"-1\">\
         <datadesc>first line\n</datadesc></dataitem>",
        "",
    );
    let (_temporary, core, server) = fixture(18, body_only, vec![]).await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "now has text")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    let xml = server.edits().remove(0);
    let parsed = parse_favorite_note(&xml).unwrap();
    assert_eq!(
        (parsed.version, parsed.body_items, parsed.text_items),
        (2, 1, 1)
    );
    assert!(xml.contains("<datadesc>now has text\n</datadesc>"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_not_sent_error_runs_no_confirm_or_sync() {
    let (_temporary, core, server) =
        fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![Answer::NotSent]).await;
    let error = core
        .edit_favorite_note("one", NOTE_ID, "never sent")
        .await
        .unwrap_err();
    assert!(error.is::<wechat_protocol::NativeRequestNotSubmitted>());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let sent = server.sent();
    assert!(!sent.iter().any(|s| matches!(s, Sent::Info | Sent::Sync(_))));
    assert_eq!(
        sent.iter()
            .filter(|s| matches!(s, Sent::Details(_)))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_reply_xml_falls_back_to_the_sent_xml() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![Answer::EmptyReply],
    )
    .await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "fallback")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.profile_error),
        (FavoriteChangeOutcome::Applied, None)
    );
    let sent_xml = server.edits().remove(0);
    let after = stored(&core);
    assert_eq!(after.content, sent_xml);
    assert_eq!(after.version, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_row_is_refreshed_before_editing_and_incomplete_rows_are_refused() {
    // Local row is Complete without tags, while the server already has a tag
    // bound by 6983 (using a new tag ID not yet in favorite.db) and the same
    // XML <version>. Pre-edit 402 + tag sync refreshes it so tags are kept.
    let (_temporary, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    server.tags.lock().unwrap().push(FavoriteTagChange {
        id: 9,
        name: "Recipes".into(),
        deleted: false,
        seq: 2,
    });
    let tagged_on_server = with_tag(&stored_note(1, OTHER_DEVICE, ""), 9, "Recipes");
    server.set_detail(NOTE_ID, tagged_on_server, 35);

    let change = core
        .edit_favorite_note("one", NOTE_ID, "fresh edit")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    let sent_xml = server.edits().remove(0);
    assert!(sent_xml.contains("<version>2</version>"));
    assert!(sent_xml.contains("<tag>Recipes</tag>"));
    assert!(sent_xml.contains("<tagid>9</tagid>"));

    // A row left NeedsUpdate by an item page is refreshed by 402 before editing.
    let (_temp2, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    server.set_detail(NOTE_ID, stored_note(2, OTHER_DEVICE, ""), 70);
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteItemChange {
            id: NOTE_ID,
            item_type: 18,
            flag: 0,
            update_time: 1_800_000_070,
            update_seq: 70,
        }],
        b"i-stale",
        &options,
    )
    .unwrap();
    assert_eq!(
        stored(&core).sync_status,
        Some(wechat_profile::FavoriteSyncStatus::NeedsUpdate)
    );
    let change = core
        .edit_favorite_note("one", NOTE_ID, "after needs update")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    assert_eq!(parse_favorite_note(&server.edits()[0]).unwrap().version, 3);

    // If the row is still not Complete after 402 (e.g., 402 omitted the item
    // or left an unknown tag unresolved), refuse with FAVORITE_DETAILS_INCOMPLETE
    // before uploading or editing.
    let (_temp3, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    *server.omit_details.lock().unwrap() = true;
    let error = core
        .edit_favorite_note("one", NOTE_ID, "blocked")
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_DETAILS_INCOMPLETE.is(&error), "{error:#}");
    assert_eq!(server.sent(), [Sent::Details(vec![NOTE_ID])]);

    // Unknown tag that is still not on the tag stream leaves the row
    // NeedsUpdate, so the edit is also refused with FAVORITE_DETAILS_INCOMPLETE.
    *server.omit_details.lock().unwrap() = false;
    let unknown_tag_xml = with_tag(&stored_note(1, OTHER_DEVICE, ""), 77, "Missing");
    server.set_detail(NOTE_ID, unknown_tag_xml, 80);
    server.sent.lock().unwrap().clear();
    let error = core
        .edit_favorite_note("one", NOTE_ID, "unknown tag")
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_DETAILS_INCOMPLETE.is(&error), "{error:#}");
    assert!(!server
        .sent()
        .iter()
        .any(|s| matches!(s, Sent::Check(_) | Sent::Upload(_) | Sent::Edit(_, _))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_changed_during_upload_is_rebuilt_or_refused_before_sending_edit() {
    // Case 1: While the upload runs (lock released), a sync updates the row to
    // version 2 with tag 5. The edit rebuilds from the fresh row, keeps the
    // single uploaded body, and sends version 3 with tag 5.
    let (_temp1, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_tags(
        &location,
        &keys,
        &[wechat_profile::FavoriteTagChange {
            id: 5,
            name: "Work".into(),
            deleted: false,
            seq: 1,
        }],
        &options,
    )
    .unwrap();
    *server.on_upload.lock().unwrap() = Some(Box::new(move || {
        let fresh = with_tag(&stored_note(2, OTHER_DEVICE, ""), 5, "Work");
        wechat_profile::apply_favorite_details(
            &location,
            &keys,
            &[wechat_profile::FavoriteDetail {
                id: NOTE_ID,
                flag: 0,
                update_time: 1_800_000_050,
                update_seq: 50,
                edit_count: 2,
                xml: fresh,
            }],
            &options,
        )
        .unwrap();
    }));
    let change = core
        .edit_favorite_note("one", NOTE_ID, "rebuilt text")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteChangeOutcome::Applied);
    assert_eq!(
        server
            .sent()
            .iter()
            .filter(|s| matches!(s, Sent::Upload(_)))
            .count(),
        1
    );
    let sent_xml = server.edits().remove(0);
    let parsed = parse_favorite_note(&sent_xml).unwrap();
    assert_eq!(parsed.version, 3);
    assert_eq!(parsed.tags, ["Work"]);
    assert_eq!(parsed.tag_ids, [5]);
    assert!(sent_xml.contains("<cdn_dataurl>uploaded-data</cdn_dataurl>"));

    // Case 2: While the upload runs, an item page marks the row NeedsUpdate.
    // Refuse with FAVORITE_DETAILS_INCOMPLETE and do not send 426.
    let (_temp2, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    *server.on_upload.lock().unwrap() = Some(Box::new(move || {
        wechat_profile::apply_favorite_item_page(
            &location,
            &keys,
            &[wechat_profile::FavoriteItemChange {
                id: NOTE_ID,
                item_type: 18,
                flag: 0,
                update_time: 1_800_000_090,
                update_seq: 90,
            }],
            b"i-mid",
            &options,
        )
        .unwrap();
    }));
    let error = core
        .edit_favorite_note("one", NOTE_ID, "mid-upload pending")
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_DETAILS_INCOMPLETE.is(&error), "{error:#}");
    assert!(server.edits().is_empty());

    // Case 3: While the upload runs, the row turns into a note with a picture.
    // Refuse with UNSUPPORTED_FAVORITE_NOTE and do not send 426.
    let (_temp3, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    *server.on_upload.lock().unwrap() = Some(Box::new(move || {
        let picture = "<dataitem datatype=\"2\" dataid=\"33333333333333333333333333333333\" \
                       datasourceid=\"x\" htmlid=\"WeNote_1\"><datafmt>jpg</datafmt></dataitem>";
        wechat_profile::apply_favorite_details(
            &location,
            &keys,
            &[wechat_profile::FavoriteDetail {
                id: NOTE_ID,
                flag: 0,
                update_time: 1_800_000_095,
                update_seq: 95,
                edit_count: 2,
                xml: stored_note(2, OTHER_DEVICE, picture),
            }],
            &options,
        )
        .unwrap();
    }));
    let error = core
        .edit_favorite_note("one", NOTE_ID, "mid-upload media")
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_NOTE.is(&error), "{error:#}");
    assert!(server.edits().is_empty());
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
    assert_eq!(server.sent(), [Sent::Details(vec![NOTE_ID])]);
    server.sent.lock().unwrap().clear();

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
