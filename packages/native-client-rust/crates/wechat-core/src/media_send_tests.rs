//! Image, file and video sends and media downloads release the account lock
//! while their bytes move. An image send rechecks authorization after each
//! transfer, as file and video sends do.
use super::super::concurrency_tests::{channels_mp4, queue_download_plan};
use super::super::tests::{accepted_media_state, file_plan, saved_plan};
use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize},
    mpsc, Condvar, Mutex, OnceLock, Weak,
};
use wechat_protocol::media::{DownloadReceipt, DownloadedMedia, PreparedUpload};
use wechat_protocol::media_send::{MediaSendResult, SendStatus};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_store::describe_counts;

/// The transfer a test keeps open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::media) enum Hold {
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

/// A CDN that tries the account lock from inside every transfer and can keep
/// one transfer open until the test releases it, and an upstream that accepts
/// the message.
pub(in crate::media) struct HeldCdn {
    /// The core whose account lock each transfer tries.
    core: OnceLock<Weak<Core>>,
    /// Who held the account lock when a transfer tried it.
    lock_held: Mutex<Vec<String>>,
    hold: Option<Hold>,
    started: mpsc::Sender<Hold>,
    held: AtomicBool,
    released: (Mutex<bool>, Condvar),
    /// The bytes every upload reads back as and every download returns.
    stored: Vec<u8>,
    pub(in crate::media) uploads: AtomicUsize,
    /// How many sends still find the CDN unreachable before they upload anything.
    pub(in crate::media) unreachable: AtomicUsize,
    /// How many CDN readback downloads still fail with `transport_unavailable`.
    pub(in crate::media) failing_downloads: AtomicUsize,
    /// How many CDN uploads still fail with `transport_unavailable`.
    pub(in crate::media) failing_uploads: AtomicUsize,
    /// How many message submissions still fail with `transport_unavailable`.
    pub(in crate::media) failing_submits: AtomicUsize,
    /// Total calls to `submit_media`, including failed ones.
    pub(in crate::media) submit_calls: AtomicUsize,
    downloads: AtomicUsize,
    /// Downloads written to a sink as they arrive.
    streams: AtomicUsize,
    /// The cookie each submission was sent with.
    pub(in crate::media) submitted: Mutex<Vec<Vec<u8>>>,
    /// The client ID and set of each submission.
    pub(in crate::media) sent:
        Mutex<Vec<(String, Option<wechat_protocol::media_send::MediaGroup>)>>,
}
impl HeldCdn {
    /// Try the account lock as another task would, and note who holds it if it
    /// is taken. Then wait for the test's release if this is the first
    /// transfer it holds.
    fn transfer(&self, transfer: Hold, call: &str) -> Result<()> {
        let core = self.core.get().and_then(Weak::upgrade).expect("core");
        if let Some(holder) = core.account_lock_holder("one") {
            self.lock_held
                .lock()
                .unwrap()
                .push(format!("account lock taken during {call}: {holder}"));
        }
        self.wait(transfer)
    }
    fn wait(&self, transfer: Hold) -> Result<()> {
        if self.hold != Some(transfer) || self.held.swap(true, Ordering::SeqCst) {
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
    pub(in crate::media) fn release(&self) {
        *self.released.0.lock().unwrap() = true;
        self.released.1.notify_all();
    }
    fn downloaded(&self, descriptor: &MediaDescriptor) -> DownloadedMedia {
        DownloadedMedia {
            md5: "0".repeat(32),
            sha256: digest(&self.stored),
            bytes: self.stored.clone(),
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        }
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
        self.0.transfer(Hold::Readback, "download")?;
        let ok = self
            .0
            .failing_downloads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        Ok(self.0.downloaded(descriptor))
    }
    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        self.0.streams.fetch_add(1, Ordering::SeqCst);
        self.0.transfer(Hold::Readback, "download_to")?;
        let ok = self
            .0
            .failing_downloads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        let (bytes, receipt) = self.0.downloaded(descriptor).into_parts();
        std::io::Write::write_all(sink, &bytes)?;
        Ok(receipt)
    }
    fn upload(
        &self,
        _: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.transfer(Hold::Upload, "upload")?;
        let ok = self
            .0
            .failing_uploads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        Ok(self.0.uploaded(MediaQuality::File, "file"))
    }
    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.transfer(Hold::Upload, "upload_image")?;
        let ok = self
            .0
            .failing_uploads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        Ok(UploadedImage {
            original: Some(self.0.uploaded(MediaQuality::Original, "original")),
            standard: self.0.uploaded(MediaQuality::Standard, "standard"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumbnail"),
        })
    }
    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.transfer(Hold::Upload, "upload_image")?;
        let ok = self
            .0
            .failing_uploads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        Ok(UploadedImage {
            original: None,
            standard: self.0.uploaded(MediaQuality::Standard, "standard"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumbnail"),
        })
    }
    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.transfer(Hold::Upload, "upload_video")?;
        let ok = self
            .0
            .failing_uploads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        Ok(UploadedVideo {
            video: self.0.uploaded(MediaQuality::Video, "video"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "video-thumbnail"),
            original: None,
        })
    }
}
/// Public HTTP, as link thumbnails use it, trying the account lock as the CDN
/// does.
struct HeldHttp(Arc<HeldCdn>);
impl HttpTransport for HeldHttp {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        let response = self
            .0
            .transfer(Hold::Readback, "public HTTP")
            .map(|()| HttpResponse {
                status: 200,
                headers: vec![],
                body: self.0.stored.clone(),
            });
        Box::pin(async move { response })
    }
}
impl Upstream for Arc<HeldCdn> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(HeldHttp(self.clone())))
    }
    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        let reached = self
            .unreachable
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(reached, codes::TRANSPORT_UNAVAILABLE);
        Ok(Box::new(HeldTransport(self.clone())))
    }
    fn submit_media(
        &self,
        state: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        self.submit_calls.fetch_add(1, Ordering::SeqCst);
        let ok = self
            .failing_submits
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err();
        ensure!(ok, codes::TRANSPORT_UNAVAILABLE);
        self.submitted.lock().unwrap().push(state.cookie.clone());
        self.sent
            .lock()
            .unwrap()
            .push((submission.client_id.to_owned(), submission.group));
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some("4611686018427387905".into()),
            client_id_matches: Some(true),
        })
    }
}

pub(in crate::media) fn png(size: u32) -> Vec<u8> {
    picture(size, image::ImageFormat::Png)
}
fn picture(size: u32, format: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(size, size, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x ^ y) * 13) as u8])
    }))
    .write_to(&mut out, format)
    .unwrap();
    out.into_inner()
}

/// A connected account whose CDN returns `stored` and holds `hold` open, if
/// given.
pub(in crate::media) fn connected(
    hold: Option<Hold>,
    stored: Vec<u8>,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<HeldCdn>,
    mpsc::Receiver<Hold>,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let (started, starts) = mpsc::channel();
    let cdn = Arc::new(HeldCdn {
        core: OnceLock::new(),
        lock_held: Mutex::new(vec![]),
        hold,
        started,
        held: AtomicBool::new(false),
        released: (Mutex::new(false), Condvar::new()),
        stored,
        uploads: AtomicUsize::new(0),
        unreachable: AtomicUsize::new(0),
        failing_downloads: AtomicUsize::new(0),
        failing_uploads: AtomicUsize::new(0),
        failing_submits: AtomicUsize::new(0),
        submit_calls: AtomicUsize::new(0),
        downloads: AtomicUsize::new(0),
        streams: AtomicUsize::new(0),
        submitted: Mutex::new(vec![]),
        sent: Mutex::new(vec![]),
    });
    let core = Core::with_upstream(store, None, Arc::new(cdn.clone())).unwrap();
    assert!(cdn.core.set(Arc::downgrade(&core)).is_ok());
    core.save_state("one", &accepted_media_state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (dir, core, cdn, starts)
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
    media_send(MediaKind::Image, Some(hold))
}

/// A queued send of `kind` on a connected account whose CDN holds `hold` open,
/// if given. A video is sent as uploaded, with its own thumbnail.
fn media_send(
    kind: MediaKind,
    hold: Option<Hold>,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<HeldCdn>,
    mpsc::Receiver<Hold>,
    String,
) {
    let (dir, core, cdn, starts) = connected(hold, png(2));
    let (name, mime, bytes) = match kind {
        MediaKind::Image => ("photo.png", "image/png", png(64)),
        MediaKind::Video => (
            "clip.mp4",
            "video/mp4",
            b"\0\0\0\x18ftypisomsynthetic".to_vec(),
        ),
        _ => ("notes.txt", "text/plain", b"synthetic file".to_vec()),
    };
    let source = core.upload_source("one", name, mime, &bytes).unwrap();
    let mut plan = file_plan();
    plan.request.kind = kind;
    plan.request.source_id = source.id;
    if kind == MediaKind::Video {
        let thumbnail = picture(32, image::ImageFormat::Jpeg);
        let thumbnail = core
            .upload_source("one", "thumb.jpg", "image/jpeg", &thumbnail)
            .unwrap();
        plan.request.thumbnail_source_id = Some(thumbnail.id);
        plan.request.play_seconds = Some(1);
    }
    let id = "media-send".to_string();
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
    // Only a hang guard: a loaded test run can take seconds to reach the transfer.
    tokio::task::spawn_blocking(move || starts.recv_timeout(Duration::from_secs(20)).unwrap())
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
        // A standard send uploads and reads back its standard copy and thumbnail, no original.
        assert_eq!(
            row.data["result"]["verifiedSha256"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1, "{hold:?}");
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), 2, "{hold:?}");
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

/// No transfer found the account lock taken when it tried it.
fn assert_lock_free(core: &Core, cdn: &HeldCdn, what: &str) {
    let held = cdn.lock_held.lock().unwrap();
    assert!(
        held.is_empty(),
        "{what}: {}; acquisitions by caller: {}",
        held.join("; "),
        describe_counts(&core.account_lock_acquisitions())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_leave_the_account_lock_free_while_their_bytes_move() {
    // Uploads, then readbacks: a file streams its upload back, a standard image
    // reads its standard copy and thumbnail whole and a video streams its video
    // and thumbnail.
    for (kind, downloads, streams) in [
        (MediaKind::Image, 2, 0),
        (MediaKind::File, 1, 1),
        (MediaKind::Video, 2, 2),
    ] {
        let (_dir, core, cdn, _starts, id) = media_send(kind, None);
        core.clone().run_media_worker("one", &id).await.unwrap();
        let row = core.store.media_job("one", &id).unwrap();
        assert_eq!(row.state, "accepted", "{kind:?}: {:?}", row.error_code);
        assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1, "{kind:?}");
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), downloads, "{kind:?}");
        assert_eq!(cdn.streams.load(Ordering::SeqCst), streams, "{kind:?}");
        assert_lock_free(&core, &cdn, &format!("{kind:?} send"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_leave_the_account_lock_free_while_their_bytes_move() {
    let cdn_plan = |quality| DownloadPlan::Cdn {
        descriptor: MediaDescriptor {
            file_id: "synthetic-download".into(),
            aes_key: vec![1; 16],
            quality,
            expected_bytes: None,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        },
    };
    let link_thumbnail = DownloadPlan::LinkThumbnail {
        source: crate::links::LinkThumbnail::Http("https://example.com/thumb.png".into()),
    };
    // An image is read whole, a file and a video stream to a private file, and
    // a link thumbnail comes over public HTTP. Chat-history items and link
    // thumbnails kept on the CDN take the same transfer as the image.
    for (kind, variant, plan, stored, streams) in [
        (
            "image",
            "standard",
            cdn_plan(MediaQuality::Standard),
            png(2),
            0,
        ),
        (
            "file",
            "original",
            cdn_plan(MediaQuality::File),
            b"file".to_vec(),
            1,
        ),
        (
            "video",
            "normal",
            cdn_plan(MediaQuality::Video),
            channels_mp4(7),
            1,
        ),
        ("image", "thumbnail", link_thumbnail, png(2), 0),
    ] {
        let what = format!("{kind} {variant} download");
        let (_dir, core, cdn, _starts) = connected(None, stored);
        let id = queue_download_plan(&core, 0, kind, variant, plan);
        core.clone().run_media_worker("one", &id).await.unwrap();
        let row = core.store.media_job("one", &id).unwrap();
        assert_eq!(row.state, "available", "{what}: {:?}", row.error_code);
        assert_eq!(cdn.downloads.load(Ordering::SeqCst), 1, "{what}");
        assert_eq!(cdn.streams.load(Ordering::SeqCst), streams, "{what}");
        assert_lock_free(&core, &cdn, &what);
    }
}

#[test]
fn finish_media_send_records_service_code_on_rejection_and_keeps_native_receipt() {
    let (_dir, core, _cdn, _starts, id) = media_send(MediaKind::Image, None);
    core.finish_media_send(
        "one",
        &id,
        MediaSendResult {
            status: SendStatus::Rejected,
            service_code: -24,
            server_message_id: None,
            client_id_matches: Some(true),
        },
    )
    .unwrap();
    let job = core.media_job("one", &id).unwrap();
    assert_eq!(job.state, "failed");
    assert_eq!(job.result["serviceCode"], -24);
    assert_eq!(job.result["nativeReceipt"]["serviceCode"], -24);
    assert_eq!(job.result["nativeReceipt"]["status"], "rejected");

    let (_dir2, core2, _cdn2, _starts2, id2) = media_send(MediaKind::File, None);
    core2
        .finish_media_send(
            "one",
            &id2,
            MediaSendResult {
                status: SendStatus::Rejected,
                service_code: 0,
                server_message_id: None,
                client_id_matches: Some(true),
            },
        )
        .unwrap();
    let job2 = core2.media_job("one", &id2).unwrap();
    assert_eq!(job2.state, "failed");
    assert!(job2.result.get("serviceCode").is_none());
}

/// A voice note for a ClawBot chat is uploaded before it is sent; one for any
/// other chat travels in the send itself.
#[test]
fn only_a_clawbot_voice_note_is_uploaded_first() {
    for (thread, uploads) in [("bot@weclaw", 1), ("peer", 0)] {
        let (_dir, core, cdn, _starts, id) = media_send(MediaKind::File, None);
        let row = core.store.media_job("one", &id).unwrap();
        let sealed = core
            .vault
            .open_record("one", &format!("media-job:{id}"), &row.payload)
            .unwrap();
        let mut plan: SendPlan = serde_json::from_slice(&sealed).unwrap();
        plan.request.kind = MediaKind::Voice;
        plan.request.thread_id = thread.into();
        plan.voice.push(VoicePart {
            client_id: "note".into(),
            encoded: b"\x02#!SILK_V3 synthetic".to_vec(),
            duration_ms: 1000,
            status: send::VOICE_NOTE_PREPARED.into(),
            server_id: None,
        });
        core.save_send_plan("one", &id, &plan).unwrap();
        core.perform_media_send("one", &id).unwrap();
        assert_eq!(cdn.uploads.load(Ordering::SeqCst), uploads, "{thread}");
        assert_eq!(cdn.sent.lock().unwrap().len(), 1, "{thread}");
    }
}
