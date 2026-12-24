use super::*;
use std::sync::Mutex;
use wechat_protocol::protobuf as p;

const ADDRESS: &str = "http://snsvideo.c2c.wechat.com/synthetic/";
/// Enough of a JPEG for its type to be recognised.
const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0, 0x10];

/// WeChat's side: keeps one description and one image for "peer".
#[derive(Default)]
struct NotesServer {
    description: Mutex<String>,
    image: Mutex<Option<Vec<u8>>>,
    received: Mutex<Vec<u8>>,
    /// Offset and size of each piece.
    pieces: Mutex<Vec<(u64, usize)>>,
    /// Runs once WeChat has the whole image, before its reply arrives.
    when_saved: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Refuse the piece that starts at this offset.
    refuse_at: Option<u64>,
    /// Save a description, but lose the reply.
    lose_reply: bool,
}

impl crate::upstream::Upstream for NotesServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(&self, _: &mut AccountState, request: &ContactRpc) -> Result<Vec<u8>> {
        let fields = p::decode(&request.body)?;
        match request.cgi {
            681 => {
                let list = p::decode(p::data(&fields, 1)?)?;
                let item = p::decode(p::data(&list, 2)?)?;
                assert_eq!(p::scalar(&item, 1)?, 54);
                let change = p::decode(&p::unbuffer(p::data(&item, 2)?)?)?;
                assert_eq!(p::data(&change, 1)?, b"peer");
                *self.description.lock().unwrap() =
                    String::from_utf8(p::data(&change, 2)?.to_vec())?;
                ensure!(!self.lose_reply, "synthetic lost reply");
                Ok(super::super::tests::accepted_oplog())
            }
            575 => {
                let offset = p::scalar(&fields, 4)?;
                if self.refuse_at == Some(offset) {
                    return p::message(&[p::bytes(1, &p::int32(1, -1))]);
                }
                let piece = p::unbuffer(p::data(&fields, 6)?)?;
                let mut received = self.received.lock().unwrap();
                assert_eq!(received.len() as u64, offset);
                received.extend_from_slice(&piece);
                self.pieces.lock().unwrap().push((offset, piece.len()));
                let mut reply = vec![
                    p::bytes(1, &p::int32(1, 0)),
                    p::uint(2, received.len() as u64),
                ];
                if received.len() as u64 == p::scalar(&fields, 3)? {
                    *self.image.lock().unwrap() = Some(std::mem::take(&mut received));
                    reply.push(p::bytes(5, ADDRESS.as_bytes()));
                    if let Some(then) = self.when_saved.lock().unwrap().take() {
                        then();
                    }
                }
                p::message(&reply)
            }
            576 => {
                *self.image.lock().unwrap() = None;
                p::message(&[p::bytes(1, &p::int32(1, 0))])
            }
            other => bail!("unexpected request {other}"),
        }
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        assert_eq!(ids, ["peer"]);
        let mut record = super::super::tests::full_peer_record("Old name");
        record.extend(p::bytes(59, self.description.lock().unwrap().as_bytes()));
        let address = self
            .image
            .lock()
            .unwrap()
            .as_ref()
            .map_or(String::new(), |image| format!("{ADDRESS}{}", image.len()));
        record.extend(p::bytes(60, address.as_bytes()));
        p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &record),
            p::uint(4, 0),
        ])
    }
    fn download_contact_remark_image(
        &self,
        _: &mut AccountState,
        address: &str,
    ) -> Result<Vec<u8>> {
        assert!(address.starts_with(ADDRESS));
        self.image
            .lock()
            .unwrap()
            .clone()
            .context("contact_remark_image_unavailable")
    }
}

fn serve(server: NotesServer) -> (tempfile::TempDir, Arc<Core>, Arc<NotesServer>) {
    let (temp, mut core) = super::super::super::groups::tests::fixture();
    let server = Arc::new(server);
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    (temp, core, server)
}

async fn describe(core: &Arc<Core>, text: Option<&str>) -> Result<Operation> {
    let version = core.contact_privacy("one", "peer")?["version"]
        .as_str()
        .unwrap()
        .to_owned();
    let update = ContactUpdate {
        description: Some(text.map(str::to_owned)),
        expected_version: version,
        ..Default::default()
    };
    let key = uuid::Uuid::new_v4().to_string();
    let contacts = core.contact_account("one");
    let op = contacts.update(&key, "peer", update).await?;
    // Contact changes run one at a time, so this waits for it to finish.
    drop(core.lock_operation("one", "group_recall").await?);
    Ok(core.store.contact_mutation("one", &op.id)?.operation)
}

/// The contact after its queued lookup ran.
async fn refreshed(core: &Arc<Core>) -> Value {
    core.refresh_contact_remarks("one", true, None).unwrap();
    let contact = core.contact_account("one").get("peer").await.unwrap();
    assert!(contact.get("remarkPending").is_none());
    contact
}

/// A picture that encodes to more than one piece.
fn noise() -> Vec<u8> {
    let mut value = 1u32;
    let picture = image::RgbImage::from_fn(600, 600, |_, _| {
        value = value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        image::Rgb([(value >> 24) as u8, (value >> 16) as u8, (value >> 8) as u8])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_description_is_saved_from_wechats_copy_and_cleared() {
    let (_temp, core, server) = serve(NotesServer::default());
    let done = describe(&core, Some("  Met in Lisbon\r\nlikes tea "))
        .await
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["action"], "update_description");
    assert_eq!(done.result["description"], "Met in Lisbon\nlikes tea");
    assert_eq!(done.result["changed"], true);
    let pending = core.contact_account("one").get("peer").await.unwrap();
    assert_eq!(pending["remarkPending"], true);
    assert!(pending["description"].is_null());
    let contact = refreshed(&core).await;
    assert_eq!(contact["description"], "Met in Lisbon\nlikes tea");
    // The remark in the same record is saved too, not lost.
    assert_eq!(contact["remark"], "Old name");

    let done = describe(&core, Some(" ")).await.unwrap();
    assert!(done.result["description"].is_null());
    assert_eq!(*server.description.lock().unwrap(), "");
    assert!(refreshed(&core).await["description"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_description_whose_reply_was_lost_is_looked_up() {
    let (_temp, core, _server) = serve(NotesServer {
        lose_reply: true,
        ..Default::default()
    });
    describe(&core, Some("Met in Lisbon")).await.unwrap();
    assert_eq!(refreshed(&core).await["description"], "Met in Lisbon");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_description_is_refused_before_anything_is_sent() {
    let (_temp, core, server) = serve(NotesServer::default());
    let long = "a".repeat(wechat_protocol::MAX_CONTACT_DESCRIPTION_BYTES + 1);
    for text in [long.as_str(), "bell\u{7}"] {
        let error = describe(&core, Some(text)).await.unwrap_err();
        assert!(codes::INVALID_CONTACT_INPUT.is(&error), "{error:#}");
    }
    let contacts = core.contact_account("one");
    let update = ContactUpdate {
        description: Some(Some("text".into())),
        starred: Some(true),
        ..Default::default()
    };
    let error = contacts.update("key", "peer", update).await.unwrap_err();
    assert!(codes::ONE_CONTACT_CHANGE_PER_REQUEST.is(&error));
    assert_eq!(*server.description.lock().unwrap(), "");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remark_image_is_uploaded_in_pieces_read_and_removed() {
    let (_temp, core, server) = serve(NotesServer::default());
    let contacts = core.contact_account("one");
    let missing = contacts.remark_image("peer").await.unwrap_err();
    assert!(codes::CONTACT_REMARK_IMAGE_NOT_SET.is(&missing));

    let contact = contacts.set_remark_image("peer", noise()).await.unwrap();
    assert_eq!(contact["remarkPending"], true);
    let pieces = server.pieces.lock().unwrap().clone();
    assert!(pieces.len() > 1, "{pieces:?}");
    let limit = wechat_protocol::CONTACT_REMARK_IMAGE_PIECE_BYTES;
    assert_eq!(pieces[..2], [(0, limit), (limit as u64, pieces[1].1)]);
    let sent = server.image.lock().unwrap().clone().unwrap();
    assert!(sent.starts_with(&JPEG[..3]));

    let contact = refreshed(&core).await;
    let revision = contact["remarkImageRevision"].as_str().unwrap();
    // The address opens the image for anyone, so it isn't shown.
    assert!(!contact.to_string().contains(ADDRESS));
    let image = contacts.remark_image("peer").await.unwrap();
    assert_eq!((image.bytes, image.revision.as_str()), (sent, revision));
    assert_eq!(image.media_type, "image/jpeg");

    contacts.remove_remark_image("peer").await.unwrap();
    assert!(refreshed(&core).await["remarkImageRevision"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_piece_stops_the_upload_and_checks_wechats_copy() {
    let (_temp, core, server) = serve(NotesServer {
        image: Mutex::new(Some(JPEG.to_vec())),
        refuse_at: Some(wechat_protocol::CONTACT_REMARK_IMAGE_PIECE_BYTES as u64),
        ..Default::default()
    });
    let contacts = core.contact_account("one");
    let error = contacts
        .set_remark_image("peer", noise())
        .await
        .unwrap_err();
    assert!(
        codes::CONTACT_REMARK_IMAGE_UPDATE_FAILED.is(&error),
        "{error:#}"
    );
    assert_eq!(server.pieces.lock().unwrap().len(), 1);
    // The lookup queued anyway shows the image WeChat still has.
    assert!(refreshed(&core).await["remarkImageRevision"].is_string());
    assert_eq!(contacts.remark_image("peer").await.unwrap().bytes, JPEG);

    let error = contacts
        .set_remark_image("peer", b"text".to_vec())
        .await
        .unwrap_err();
    assert!(codes::INVALID_CONTACT_REMARK_IMAGE.is(&error), "{error:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_saved_while_the_session_is_replaced_is_still_looked_up() {
    let (_temp, core, server) = serve(NotesServer::default());
    let owner = core.clone();
    *server.when_saved.lock().unwrap() = Some(Box::new(move || {
        let mut state = owner.account_state("one").unwrap();
        state.session_key = vec![9; state.session_key.len()];
        let plain = serde_json::to_vec(&state).unwrap();
        let sealed = owner.vault.seal("one", "account-state", &plain).unwrap();
        owner
            .store
            .put_runtime("one", "account-state", &sealed)
            .unwrap();
    }));
    let contacts = core.contact_account("one");
    let error = contacts
        .set_remark_image("peer", noise())
        .await
        .unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    let contact = contacts.get("peer").await.unwrap();
    assert_eq!(contact["remarkPending"], true);
    assert!(refreshed(&core).await["remarkImageRevision"].is_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wecom_contact_is_refused_before_anything_is_sent() {
    // The server fails on any request that isn't for "peer".
    let (_temp, core, server) = serve(NotesServer::default());
    let contacts = core.contact_account("one");
    let id = "member@openim";
    let update = ContactUpdate {
        description: Some(Some("text".into())),
        expected_version: "v".into(),
        ..Default::default()
    };
    for error in [
        contacts.set_remark_image(id, noise()).await.unwrap_err(),
        contacts.remove_remark_image(id).await.unwrap_err(),
        contacts.update("key", id, update).await.unwrap_err(),
    ] {
        assert!(codes::ORDINARY_CONTACT_REQUIRED.is(&error), "{error:#}");
    }
    assert!(server.pieces.lock().unwrap().is_empty());
}
