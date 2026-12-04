//! An image send releases the account while its upload and readback bytes move,
//! and rechecks authorization after each transfer, as file and video sends do.
use super::super::tests::{accepted_media_state, file_plan, saved_plan};
use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize},
    mpsc, Condvar, Mutex,
};
use wechat_protocol::media::{DownloadedMedia, PreparedUpload};
use wechat_protocol::media_send::{MediaSendResult, SendStatus};

/// The transfer a test keeps open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    Upload,
    /// The first variant read back after the upload.
    Readback,
}

/// What changes on the account while the held transfer is open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// A push replaces the cookie; the authorization stays the same.
    Cookie,
    Keys,
    Epoch,
    Logout,
}

/// A CDN that keeps one image transfer open until the test releases it, and
/// an upstream that accepts the message.
struct HeldCdn {
    hold: Hold,
    started: mpsc::Sender<Hold>,
    held: AtomicBool,
    released: (Mutex<bool>, Condvar),
    /// The image every uploaded variant reads back as.
    stored: Vec<u8>,
    uploads: AtomicUsize,
    downloads: AtomicUsize,
    /// The cookie each submission was sent with.
    submitted: Mutex<Vec<Vec<u8>>>,
}
impl HeldCdn {
    /// Wait for the test's release if this is the first transfer it holds.
    fn wait(&self, transfer: Hold) -> Result<()> {
        if transfer != self.hold || self.held.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.started.send(transfer)?;
        let (lock, signal) = &self.released;
        let (released, _) = signal
            .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(15), |released| {
                !*released
            })
            .unwrap();
        ensure!(*released, "synthetic transfer timed out");
        Ok(())
    }
    fn release(&self) {
        *self.released.0.lock().unwrap() = true;
        self.released.1.notify_all();
    }
    fn uploaded(&self, quality: MediaQuality, name: &str) -> UploadedMedia {
        UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("held-{name}"),
                aes_key: vec![1; 16],
                quality,
                expected_bytes: Some(self.stored.len() as u64),
                expected_md5: None,
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: self.stored.len() as u32,
            md5: "0".repeat(32),
            sha256: digest(&self.stored),
            file_name: "photo.png".into(),
            width: Some(2),
            height: Some(2),
        }
    }
}
struct HeldTransport(Arc<HeldCdn>);
impl MediaTransport for HeldTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        self.0.wait(Hold::Readback)?;
        Ok(DownloadedMedia {
            md5: "0".repeat(32),
            sha256: digest(&self.0.stored),
            bytes: self.0.stored.clone(),
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        })
    }
    fn upload(
        &self,
        _: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        bail!("unexpected upload")
    }
    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.wait(Hold::Upload)?;
        Ok(UploadedImage {
            original: Some(self.0.uploaded(MediaQuality::Original, "original")),
            standard: self.0.uploaded(MediaQuality::Standard, "standard"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumbnail"),
        })
    }
    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        bail!("unexpected upload")
    }
}
impl Upstream for Arc<HeldCdn> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        Ok(Box::new(HeldTransport(self.clone())))
    }
    fn submit_media(
        &self,
        state: &mut wechat_protocol::AccountState,
        _: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        self.submitted.lock().unwrap().push(state.cookie.clone());
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some("4611686018427387905".into()),
            client_id_matches: Some(true),
        })
    }
}

fn png(size: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(size, size, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x ^ y) * 13) as u8])
    }))
    .write_to(&mut out, image::ImageFormat::Png)
    .unwrap();
    out.into_inner()
}

/// A queued image send on a connected account whose CDN holds `hold` open.
fn image_send(
    hold: Hold,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<HeldCdn>,
    mpsc::Receiver<Hold>,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let (started, starts) = mpsc::channel();
    let cdn = Arc::new(HeldCdn {
        hold,
        started,
        held: AtomicBool::new(false),
        released: (Mutex::new(false), Condvar::new()),
        stored: png(2),
        uploads: AtomicUsize::new(0),
        downloads: AtomicUsize::new(0),
        submitted: Mutex::new(vec![]),
    });
    let core = Core::with_upstream(store, None, Arc::new(cdn.clone())).unwrap();
    core.save_state("one", &accepted_media_state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let source = core
        .upload_source("one", "photo.png", "image/png", &png(64))
        .unwrap();
    let mut plan = file_plan();
    plan.request.kind = MediaKind::Image;
    plan.request.source_id = source.id;
    let id = "image-send".to_string();
    let payload = core
        .vault
        .seal(
            "one",
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan).unwrap(),
        )
        .unwrap();
    core.store
        .create_media_job(
            "one",
            &id,
            &format!("send:{id}"),
            &"0".repeat(64),
            "send",
            &json!({}),
            &payload,
        )
        .unwrap();
    (dir, core, cdn, starts, id)
}

/// Run the job's worker and wait until the CDN holds its transfer open.
async fn start_held(
    core: &Arc<Core>,
    id: &str,
    starts: mpsc::Receiver<Hold>,
) -> tokio::task::JoinHandle<Result<()>> {
    let local = core.clone();
    let job = id.to_string();
    let worker = tokio::spawn(async move { local.run_media_worker("one", &job).await });
    tokio::task::spawn_blocking(move || starts.recv_timeout(Duration::from_secs(5)).unwrap())
        .await
        .unwrap();
    worker
}

/// Make `change` while the transfer is open. It is written without the
/// account writer, so the fence tests check the recheck on their own;
/// `image_transfers_release_the_account_writer` checks the writer.
fn change_account(core: &Core, change: Change) {
    match change {
        Change::Cookie | Change::Keys => {
            let mut state = core.account_state("one").unwrap();
            if change == Change::Cookie {
                state.cookie = vec![7, 8, 9];
            } else {
                state.request_key[0] ^= 1;
            }
            core.save_state("one", &state).unwrap();
        }
        Change::Epoch => core
            .store
            .put_runtime("one", "logout-epoch", b"new-login-epoch")
            .unwrap(),
        Change::Logout => {
            let stamp = chrono::Utc::now().to_rfc3339();
            core.store
                .begin_logout(
                    &wechat_store::Operation {
                        id: "logout-test".into(),
                        account_id: "one".into(),
                        kind: "logout".into(),
                        state: "queued".into(),
                        result: json!({}),
                        created_at: stamp.clone(),
                        updated_at: stamp,
                    },
                    b"new-logout-epoch",
                )
                .unwrap();
        }
    }
}

/// The job ended for review at `phase` after an authorization change, kept the
/// upload's receipt, and sent nothing.
fn assert_fenced(core: &Core, cdn: &HeldCdn, id: &str, phase: &str, change: Change) {
    let row = core.store.media_job("one", id).unwrap();
    assert_eq!(row.state, "needs_review", "{change:?}");
    assert_eq!(row.phase, phase, "{change:?}");
    assert_eq!(
        row.error_code.as_deref(),
        Some("media_authorization_changed"),
        "{change:?}"
    );
    assert!(core.store.retry_media_job("one", id).is_err(), "{change:?}");
    assert!(saved_plan(core, id).uploaded_image.is_some(), "{change:?}");
    assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1, "{change:?}");
    assert!(cdn.submitted.lock().unwrap().is_empty(), "{change:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_transfers_release_the_account_writer() {
    for hold in [Hold::Upload, Hold::Readback] {
        let (_dir, core, cdn, starts, id) = image_send(hold);
        let worker = start_held(&core, &id, starts).await;
        // Another change on the same account can take the account writer while
        // the bytes move. The timeout only guards against a hang: on the old code
        // the writer was never released during the transfer.
        let writer = tokio::time::timeout(Duration::from_secs(5), core.lock_account("one"))
            .await
            .expect("the image transfer holds the account writer")
            .unwrap();
        drop(writer);
        cdn.release();
        worker.await.unwrap().unwrap();
        let row = core.store.media_job("one", &id).unwrap();
        assert_eq!(row.state, "accepted", "{hold:?}");
        assert_eq!(
            row.data["result"]["verifiedSha256"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1, "{hold:?}");
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), 3, "{hold:?}");
        assert_eq!(cdn.submitted.lock().unwrap().len(), 1, "{hold:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorization_change_during_an_image_upload_ends_the_job() {
    for change in [Change::Keys, Change::Epoch, Change::Logout, Change::Cookie] {
        let (_dir, core, cdn, starts, id) = image_send(Hold::Upload);
        let worker = start_held(&core, &id, starts).await;
        change_account(&core, change);
        cdn.release();
        worker.await.unwrap().unwrap();
        if change == Change::Cookie {
            // The send goes on with the pushed cookie and does not save the
            // state it began with over it.
            assert_eq!(core.store.media_job("one", &id).unwrap().state, "accepted");
            assert_eq!(*cdn.submitted.lock().unwrap(), [vec![7, 8, 9]]);
            assert_eq!(core.account_state("one").unwrap().cookie, [7, 8, 9]);
            continue;
        }
        assert_fenced(&core, &cdn, &id, "uploading", change);
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), 0, "{change:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorization_change_during_an_image_readback_ends_the_job() {
    for change in [Change::Keys, Change::Epoch, Change::Logout] {
        let (_dir, core, cdn, starts, id) = image_send(Hold::Readback);
        let worker = start_held(&core, &id, starts).await;
        change_account(&core, change);
        cdn.release();
        worker.await.unwrap().unwrap();
        assert_fenced(&core, &cdn, &id, "readback", change);
        // No later variant is read back.
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), 1, "{change:?}");
    }
}
