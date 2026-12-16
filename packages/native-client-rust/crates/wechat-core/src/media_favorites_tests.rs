use super::super::concurrency_tests::wait_for_job;
use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use crate::Store;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    sync::{atomic::AtomicUsize, Condvar, Mutex},
};
use wechat_profile::{FavoriteDetail, FavoriteItemChange};
use wechat_protocol::{
    favorites::{
        favorite_file_key, FavoriteDownloadDescriptor, FAVORITE_DOWNLOAD_FILETYPE_DATA,
        FAVORITE_DOWNLOAD_FILETYPE_V4, FAVORITE_DOWNLOAD_FILETYPE_VIDEO,
        FAVORITE_MEDIA_EXPIRED_CODES, FAVORITE_V4_THRESHOLD,
    },
    media::{DownloadReceipt, DownloadedMedia, PreparedUpload},
    protobuf as p,
    transport::TransportError,
    Service, ServiceRejected,
};

pub(super) const KEY: &str = "0123456789abcdef0123456789abcdef";

#[derive(Clone)]
pub(super) enum ScriptedReply {
    Bytes(Vec<u8>),
    /// Stream a synthetic MP4 (`mp4 = true`) or raw file of `len` bytes without
    /// buffering multiple copies.
    LargeSynthetic {
        len: u64,
        mp4: bool,
    },
    CdnCode(i32),
    HttpStatus(u16),
    ProcessingError,
    NetworkError,
}

#[derive(Default)]
pub(super) struct ScriptedFavCdn {
    replies: Mutex<BTreeMap<String, VecDeque<ScriptedReply>>>,
    seen: Mutex<Vec<FavoriteDownloadDescriptor>>,
    calls: AtomicUsize,
    streamed_calls: AtomicUsize,
    memory_calls: AtomicUsize,
    gate: Arc<(Mutex<bool>, Condvar)>,
    started: Mutex<Option<std::sync::mpsc::Sender<String>>>,
}

impl ScriptedFavCdn {
    pub(super) fn new() -> Arc<Self> {
        let cdn = Arc::new(Self::default());
        *cdn.gate.0.lock().unwrap() = true;
        cdn
    }

    pub(super) fn push(&self, file_id: &str, reply: ScriptedReply) {
        self.replies
            .lock()
            .unwrap()
            .entry(file_id.into())
            .or_default()
            .push_back(reply);
    }

    pub(super) fn hold(&self) -> std::sync::mpsc::Receiver<String> {
        *self.gate.0.lock().unwrap() = false;
        let (tx, rx) = std::sync::mpsc::channel();
        *self.started.lock().unwrap() = Some(tx);
        rx
    }

    pub(super) fn release(&self) {
        *self.gate.0.lock().unwrap() = true;
        self.gate.1.notify_all();
    }

    pub(super) fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn streamed_call_count(&self) -> usize {
        self.streamed_calls.load(Ordering::SeqCst)
    }

    pub(super) fn memory_call_count(&self) -> usize {
        self.memory_calls.load(Ordering::SeqCst)
    }

    pub(super) fn take_seen(&self) -> Vec<FavoriteDownloadDescriptor> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

struct ScriptedFavTransport(Arc<ScriptedFavCdn>);

impl Upstream for Arc<ScriptedFavCdn> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        Ok(Box::new(ScriptedFavTransport(self.clone())))
    }
}

impl ScriptedFavTransport {
    fn serve(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn Write + Send),
    ) -> Result<DownloadReceipt> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        self.0.seen.lock().unwrap().push(descriptor.clone());
        if let Some(tx) = self.0.started.lock().unwrap().as_ref() {
            let _ = tx.send(descriptor.file_id.clone());
        }
        let (lock, signal) = &*self.0.gate;
        let (open, _) = signal
            .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(15), |open| !*open)
            .unwrap();
        ensure!(*open, "scripted favorite CDN gate timed out");
        let reply = self
            .0
            .replies
            .lock()
            .unwrap()
            .get_mut(&descriptor.file_id)
            .and_then(VecDeque::pop_front)
            .context("unexpected favorite download file_id")?;
        match reply {
            ScriptedReply::CdnCode(code) => {
                Err(ServiceRejected::new(Service::CdnDownload, code).into())
            }
            ScriptedReply::HttpStatus(status) => {
                Err(anyhow::Error::new(wechat_protocol::CdnHttpStatus {
                    status,
                }))
            }
            ScriptedReply::ProcessingError => Err(anyhow::Error::new(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "No space left on device",
            ))),
            ScriptedReply::NetworkError => Err(anyhow::Error::new(TransportError::Disconnected)),
            ScriptedReply::Bytes(bytes) => {
                progress(bytes.len() as u64, Some(bytes.len() as u64))?;
                sink.write_all(&bytes)?;
                Ok(DownloadReceipt {
                    byte_length: bytes.len() as u64,
                    md5: hex_string(&wechat_protocol::crypto::md5(&bytes)),
                    sha256: digest(&bytes),
                    requested_quality: MediaQuality::File,
                    substituted_filetype: None,
                    picture_format: None,
                    advertised_size_matches: descriptor
                        .expected_bytes
                        .map(|n| n == bytes.len() as u64),
                })
            }
            ScriptedReply::LargeSynthetic { len, mp4 } => {
                let mut hashing = plain::HashingWriter::new(sink);
                let mut written = 0u64;
                if mp4 {
                    let header = synthetic_mp4_header(len);
                    hashing.write_all(&header)?;
                    written += header.len() as u64;
                }
                let block = vec![0x41u8; 256 * 1024];
                while written < len {
                    let take = ((len - written) as usize).min(block.len());
                    hashing.write_all(&block[..take])?;
                    written += take as u64;
                }
                let (_, byte_length, md5, sha256) = hashing.finish();
                progress(byte_length, Some(byte_length))?;
                Ok(DownloadReceipt {
                    byte_length,
                    md5,
                    sha256,
                    requested_quality: MediaQuality::LargeFile,
                    substituted_filetype: None,
                    picture_format: None,
                    advertised_size_matches: descriptor.expected_bytes.map(|n| n == byte_length),
                })
            }
        }
    }
}

impl MediaTransport for ScriptedFavTransport {
    fn download(
        &self,
        _: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        bail!("unused")
    }
    fn upload(
        &self,
        _: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        bail!("unused")
    }
    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        bail!("unused")
    }
    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        bail!("unused")
    }
    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        bail!("unused")
    }
    fn download_favorite(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        self.0.memory_calls.fetch_add(1, Ordering::SeqCst);
        let mut bytes = Vec::new();
        let receipt = self.serve(descriptor, progress, &mut bytes)?;
        Ok(DownloadedMedia {
            bytes,
            requested_quality: receipt.requested_quality,
            substituted_filetype: receipt.substituted_filetype,
            picture_format: receipt.picture_format,
            md5: receipt.md5,
            sha256: receipt.sha256,
            advertised_size_matches: receipt.advertised_size_matches,
        })
    }
    fn download_favorite_to(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn Write + Send),
    ) -> Result<DownloadReceipt> {
        self.0.streamed_calls.fetch_add(1, Ordering::SeqCst);
        self.serve(descriptor, progress, sink)
    }
}

pub(super) fn synthetic_jpeg() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 4)
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

pub(super) fn synthetic_png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 4)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn synthetic_mp4_header(total_len: u64) -> Vec<u8> {
    // 20-byte `ftypisom` + 12-byte `moov` (payload > 0) + 8-byte `mdat` header = 40 bytes.
    let mut out = Vec::with_capacity(40);
    out.extend_from_slice(&20u32.to_be_bytes());
    out.extend_from_slice(b"ftypisom");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"isom");
    out.extend_from_slice(&12u32.to_be_bytes());
    out.extend_from_slice(b"moov");
    out.extend_from_slice(&[0u8; 4]);
    let mdat_size = u32::try_from(total_len - 32).unwrap();
    out.extend_from_slice(&mdat_size.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out
}

pub(super) fn synthetic_mp4(total_len: usize) -> Vec<u8> {
    let mut out = synthetic_mp4_header(total_len as u64);
    out.resize(total_len, 0x33);
    out
}

pub(super) fn large_synthetic_md5(len: u64, mp4: bool) -> String {
    use md5::Digest;
    let mut h = md5::Md5::new();
    let mut written = 0u64;
    if mp4 {
        let header = synthetic_mp4_header(len);
        h.update(&header);
        written += header.len() as u64;
    }
    let block = vec![0x41u8; 256 * 1024];
    while written < len {
        let take = ((len - written) as usize).min(block.len());
        h.update(&block[..take]);
        written += take as u64;
    }
    format!("{:x}", h.finalize())
}

fn accepted_state() -> wechat_protocol::AccountState {
    wechat_protocol::AccountState {
        schema: 1,
        device: wechat_protocol::DeviceProfile {
            device_id: vec![b'A'; 16],
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 7,
        own_username: "synthetic_self".into(),
        cookie: vec![1; 15],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap(),
        key_info: vec![8; 32],
        database_password: vec![7; 32],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

pub(super) fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<ScriptedFavCdn>) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    let cdn = ScriptedFavCdn::new();
    let core = Core::with_upstream(store.clone(), None, Arc::new(cdn.clone())).unwrap();
    core.create_account("one").unwrap();
    let accepted = accepted_state();
    core.test_managed_profile("one", &accepted).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    core.ensure_profile_database(
        "one",
        "init-favorites-test",
        wechat_profile::FAVORITE_DATABASE,
        wechat_profile::apply_initialize_favorites,
    )
    .unwrap();
    (tmp, core, cdn)
}

pub(super) fn seed_favorite(core: &Core, id: u32, item_type: i32, xml: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core
        .write_options("one", &format!("seed-fav-{id}"))
        .unwrap();
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[FavoriteItemChange {
            id,
            item_type,
            flag: 0,
            update_time: 1_700_000_000 + id,
            update_seq: id,
        }],
        &id.to_le_bytes(),
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[FavoriteDetail {
            id,
            flag: 0,
            update_time: 1_700_000_000 + id,
            update_seq: id,
            edit_count: 1,
            xml: xml.into(),
        }],
        &options,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lists_copies_auto_download_rules_missing_key_and_unknown_ids() {
    let (_tmp, core, _cdn) = fixture();
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_body\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>htm</datafmt><datatitle>d_body.htm</datatitle>\
           <cdn_dataurl>fav-body</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>42</fullsize>\
         </dataitem>\
         <dataitem datatype=\"1\" dataid=\"d_text\" htmlid=\"-1\"><datadesc>hello</datadesc></dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_img_small\" htmlid=\"WeNote_1\">\
           <datafmt>png</datafmt><cdn_dataurl>fav-img-s</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>5242880</fullsize><cdn_thumburl>fav-img-s-t</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullsize>512</thumbfullsize>\
         </dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_img_big\" htmlid=\"WeNote_2\">\
           <datafmt>png</datafmt><cdn_dataurl>fav-img-b</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>5242881</fullsize><cdn_thumburl>fav-img-b-t</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullsize>512</thumbfullsize>\
         </dataitem>\
         <dataitem datatype=\"4\" dataid=\"d_vid\" htmlid=\"WeNote_3\">\
           <datafmt>mp4</datafmt><cdn_dataurl>fav-vid</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullsize>1024</fullsize><cdn_thumburl>fav-vid-t</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullsize>256</thumbfullsize>\
         </dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_file\" htmlid=\"WeNote_4\">\
           <datatitle>spec.pdf</datatitle><datafmt>pdf</datafmt>\
           <cdn_dataurl>fav-file</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey><fullsize>2048</fullsize>\
         </dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_nocdn\"><datatitle>empty.bin</datatitle></dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_nokey\"><cdn_dataurl>fav-nokey</cdn_dataurl><fullsize>128</fullsize></dataitem>\
         </datalist></favitem>"
    );
    seed_favorite(&core, 10, 18, &xml);

    // Unknown favorite and unknown dataId return declared 404 codes.
    assert!(
        codes::FAVORITE_NOT_FOUND.is(&core.favorite_item_assets("one", 999, "d_body").unwrap_err())
    );
    assert!(codes::FAVORITE_ITEM_NOT_FOUND
        .is(&core.favorite_item_assets("one", 10, "missing").unwrap_err()));

    // Text item and item without CDN data list nothing.
    assert!(core
        .favorite_item_assets("one", 10, "d_text")
        .unwrap()
        .is_empty());
    assert!(core
        .favorite_item_assets("one", 10, "d_nocdn")
        .unwrap()
        .is_empty());

    // Picture <= 5 MiB: thumbnail + original, both autoDownloadAllowed = true.
    let small_img = core.favorite_item_assets("one", 10, "d_img_small").unwrap();
    assert_eq!(small_img.len(), 2);
    assert_eq!(
        small_img
            .iter()
            .map(|a| (
                a.kind,
                a.variant,
                a.auto_download_allowed,
                a.favorite_id,
                a.message_id.clone(),
                a.item_id.clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                MediaKind::Image,
                MediaVariant::Thumbnail,
                Some(true),
                Some(10),
                None,
                Some("d_img_small".into())
            ),
            (
                MediaKind::Image,
                MediaVariant::Original,
                Some(true),
                Some(10),
                None,
                Some("d_img_small".into())
            ),
        ]
    );

    // Picture > 5 MiB: thumbnail autoDownloadAllowed = true, original = false.
    let big_img = core.favorite_item_assets("one", 10, "d_img_big").unwrap();
    assert_eq!(
        big_img
            .iter()
            .map(|a| (a.variant, a.auto_download_allowed))
            .collect::<Vec<_>>(),
        vec![
            (MediaVariant::Thumbnail, Some(true)),
            (MediaVariant::Original, Some(false))
        ]
    );

    // Video: thumbnail (auto true) + original (auto false).
    let vid = core.favorite_item_assets("one", 10, "d_vid").unwrap();
    assert_eq!(
        vid.iter()
            .map(|a| (a.kind, a.variant, a.auto_download_allowed))
            .collect::<Vec<_>>(),
        vec![
            (MediaKind::Video, MediaVariant::Thumbnail, Some(true)),
            (MediaKind::Video, MediaVariant::Original, Some(false)),
        ]
    );

    // File and note body: original only, auto false.
    let file = core.favorite_item_assets("one", 10, "d_file").unwrap();
    assert_eq!(file.len(), 1);
    assert_eq!(
        (
            file[0].kind,
            file[0].variant,
            file[0].auto_download_allowed,
            file[0].filename.as_deref()
        ),
        (
            MediaKind::File,
            MediaVariant::Original,
            Some(false),
            Some("spec.pdf")
        )
    );
    let body = core.favorite_item_assets("one", 10, "d_body").unwrap();
    assert_eq!(body.len(), 1);
    assert_eq!(
        (body[0].kind, body[0].variant, body[0].auto_download_allowed),
        (MediaKind::File, MediaVariant::Original, Some(false))
    );

    // Missing key gives `unsupported`, not retryable, and transfer refuses with `media_key_missing`.
    let nokey = core.favorite_item_assets("one", 10, "d_nokey").unwrap();
    assert_eq!(nokey.len(), 1);
    assert_eq!(nokey[0].state, "unsupported");
    assert_eq!(nokey[0].reason.as_deref(), Some("media_key_missing"));
    assert!(!nokey[0].retryable);
    assert_eq!(nokey[0].auto_download_allowed, Some(false));
    let err = core
        .start_favorite_media_transfer(
            "one",
            10,
            "d_nokey",
            FavoriteMediaTransferRequest {
                asset_id: None,
                quality: MediaVariant::Original,
            },
        )
        .unwrap_err();
    assert!(codes::MEDIA_KEY_MISSING.is(&err), "{err:#}");
}

pub(super) fn transfer_request(quality: MediaVariant) -> FavoriteMediaTransferRequest {
    FavoriteMediaTransferRequest {
        asset_id: None,
        quality,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_file_writes_v2_cache_serves_range_and_joins_repeats() {
    let (_tmp, core, cdn) = fixture();
    let file_bytes: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
    let file_md5 = hex_string(&wechat_protocol::crypto::md5(&file_bytes));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_file\" htmlid=\"WeNote_3\">\
           <datatitle>doc.bin</datatitle><cdn_dataurl>cid-file</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{file_md5}</fullmd5><fullsize>{}</fullsize>\
         </dataitem>\
         </datalist></favitem>",
        file_bytes.len(),
    );
    seed_favorite(&core, 20, 18, &xml);

    // Repeated transfer joins the running job; later transfer returns available with no extra CDN call.
    cdn.push("cid-file", ScriptedReply::Bytes(file_bytes.clone()));
    let started_rx = cdn.hold();
    let job1 = core
        .start_favorite_media_transfer(
            "one",
            20,
            "d_file",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(started_rx.recv().unwrap(), "cid-file");
    let job2 = core
        .start_favorite_media_transfer(
            "one",
            20,
            "d_file",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(job2.id, job1.id);
    cdn.release();
    assert_eq!(wait_for_job(&core, &job1.id).await, "available");
    assert_eq!(cdn.call_count(), 1);

    let file_asset = core
        .media_asset("one", job1.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(file_asset.state, "available");
    assert_eq!(file_asset.official_writeback, "complete");
    assert_eq!(file_asset.byte_length, Some(file_bytes.len() as u64));
    assert_eq!(
        file_asset.sha256.as_deref(),
        Some(digest(&file_bytes).as_str())
    );
    // Duplicate daemon copy was released once verified in the official profile cache.
    assert!(!core
        .store
        .media_asset_cached("one", &file_asset.id)
        .unwrap());

    // Official V2 file path and header exist on disk.
    let (location, _) = core.profile_location_keys("one").unwrap();
    let file_key = favorite_file_key("d_file", &file_md5, false);
    let expected_rel = format!("business/favorite/data/{}/{file_key}", &file_key[..2]);
    let disk = std::fs::read(location.root().join(&expected_rel)).unwrap();
    assert_eq!(&disk[..6], b"\x07\x08V2\x08\x07");
    assert_eq!(u32::from_le_bytes(disk[6..10].try_into().unwrap()), 1024);
    assert_eq!(
        u32::from_le_bytes(disk[10..14].try_into().unwrap()),
        (file_bytes.len() - 1024) as u32
    );
    assert_eq!(disk[14], 1);

    // Content served with a Range crossing the 1024-byte AES/XOR boundary.
    let mut stream = core
        .media_content_stream("one", &file_asset.id, |_, _| Some((900, 1499)))
        .unwrap();
    assert_eq!(stream.range, Some((900, 1499)));
    let mut ranged = Vec::new();
    stream.body.read_to_end(&mut ranged).unwrap();
    assert_eq!(ranged, file_bytes[900..=1499]);

    // Later transfer returns available immediately without downloading again.
    let job3 = core
        .start_favorite_media_transfer(
            "one",
            20,
            "d_file",
            FavoriteMediaTransferRequest {
                asset_id: Some(file_asset.id.clone()),
                quality: MediaVariant::Original,
            },
        )
        .unwrap();
    assert_eq!(job3.state, "available");
    assert_eq!(cdn.call_count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_note_body_thumbnails_and_video_with_expected_filetypes() {
    let (_tmp, core, cdn) = fixture();
    let img_bytes = synthetic_png();
    let thumb_bytes = synthetic_jpeg();
    let vid_bytes = synthetic_mp4(4096);
    let html_bytes = b"<p>Hello from favorite note</p>".to_vec();

    let md5_of = |b: &[u8]| hex_string(&wechat_protocol::crypto::md5(b));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_body\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>htm</datafmt><cdn_dataurl>cid-body</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{}</fullmd5><fullsize>{}</fullsize>\
         </dataitem>\
         <dataitem datatype=\"2\" dataid=\"d_img\" htmlid=\"WeNote_1\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-img</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{}</fullmd5><fullsize>{}</fullsize>\
           <cdn_thumburl>cid-img-t</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullmd5>{}</thumbfullmd5><thumbfullsize>{}</thumbfullsize>\
         </dataitem>\
         <dataitem datatype=\"4\" dataid=\"d_vid\" htmlid=\"WeNote_2\">\
           <datafmt>mp4</datafmt><cdn_dataurl>cid-vid</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{}</fullmd5><fullsize>{}</fullsize>\
           <cdn_thumburl>cid-vid-t</cdn_thumburl><cdn_thumbkey>{KEY}</cdn_thumbkey>\
           <thumbfullmd5>{}</thumbfullmd5><thumbfullsize>{}</thumbfullsize>\
         </dataitem>\
         </datalist></favitem>",
        md5_of(&html_bytes),
        html_bytes.len(),
        md5_of(&img_bytes),
        img_bytes.len(),
        md5_of(&thumb_bytes),
        thumb_bytes.len(),
        md5_of(&vid_bytes),
        vid_bytes.len(),
        md5_of(&thumb_bytes),
        thumb_bytes.len(),
    );
    seed_favorite(&core, 21, 18, &xml);

    cdn.push("cid-body", ScriptedReply::Bytes(html_bytes.clone()));
    cdn.push("cid-img-t", ScriptedReply::Bytes(thumb_bytes.clone()));
    cdn.push("cid-vid-t", ScriptedReply::Bytes(thumb_bytes.clone()));
    cdn.push("cid-vid", ScriptedReply::Bytes(vid_bytes.clone()));

    let j_body = core
        .start_favorite_media_transfer(
            "one",
            21,
            "d_body",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    let j_img_t = core
        .start_favorite_media_transfer(
            "one",
            21,
            "d_img",
            transfer_request(MediaVariant::Thumbnail),
        )
        .unwrap();
    let j_vid_t = core
        .start_favorite_media_transfer(
            "one",
            21,
            "d_vid",
            transfer_request(MediaVariant::Thumbnail),
        )
        .unwrap();
    let j_vid = core
        .start_favorite_media_transfer("one", 21, "d_vid", transfer_request(MediaVariant::Original))
        .unwrap();

    for j in [&j_body, &j_img_t, &j_vid_t, &j_vid] {
        assert_eq!(wait_for_job(&core, &j.id).await, "available");
    }
    let body_content = core
        .media_content("one", j_body.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(body_content.content_type, "text/html");
    assert_eq!(body_content.bytes, html_bytes);

    let seen = cdn.take_seen();
    let find_seen = |id: &str| seen.iter().find(|d| d.file_id == id).unwrap();
    assert_eq!(
        find_seen("cid-img-t").filetype(),
        FAVORITE_DOWNLOAD_FILETYPE_DATA
    );
    assert_eq!(
        find_seen("cid-vid-t").filetype(),
        FAVORITE_DOWNLOAD_FILETYPE_DATA
    );
    assert_eq!(
        find_seen("cid-vid").filetype(),
        FAVORITE_DOWNLOAD_FILETYPE_VIDEO
    );
    assert_eq!(
        find_seen("cid-body").filetype(),
        FAVORITE_DOWNLOAD_FILETYPE_DATA
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routes_over_25_mib_video_to_10002_and_file_to_10007_v4() {
    let (_tmp, core, cdn) = fixture();
    let large_len = FAVORITE_V4_THRESHOLD as u64 + 1;
    let vid_md5 = large_synthetic_md5(large_len, true);
    let file_md5 = large_synthetic_md5(large_len, false);

    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"4\" dataid=\"d_big_vid\" htmlid=\"WeNote_1\">\
           <datafmt>mp4</datafmt><cdn_dataurl>cid-big-vid</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{vid_md5}</fullmd5><fullsize>{large_len}</fullsize>\
         </dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_big_file\" htmlid=\"WeNote_2\">\
           <datatitle>archive.bin</datatitle><cdn_dataurl>cid-big-file</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{file_md5}</fullmd5><fullsize>{large_len}</fullsize>\
         </dataitem>\
         </datalist></favitem>"
    );
    seed_favorite(&core, 30, 18, &xml);

    cdn.push(
        "cid-big-vid",
        ScriptedReply::LargeSynthetic {
            len: large_len,
            mp4: true,
        },
    );
    cdn.push(
        "cid-big-file",
        ScriptedReply::LargeSynthetic {
            len: large_len,
            mp4: false,
        },
    );

    let j_vid = core
        .start_favorite_media_transfer(
            "one",
            30,
            "d_big_vid",
            FavoriteMediaTransferRequest {
                asset_id: None,
                quality: MediaVariant::Original,
            },
        )
        .unwrap();
    let j_file = core
        .start_favorite_media_transfer(
            "one",
            30,
            "d_big_file",
            FavoriteMediaTransferRequest {
                asset_id: None,
                quality: MediaVariant::Original,
            },
        )
        .unwrap();

    assert_eq!(wait_for_job(&core, &j_vid.id).await, "available");
    assert_eq!(wait_for_job(&core, &j_file.id).await, "available");

    let seen = cdn.take_seen();
    let vid = seen.iter().find(|d| d.file_id == "cid-big-vid").unwrap();
    assert_eq!(vid.filetype(), FAVORITE_DOWNLOAD_FILETYPE_VIDEO);
    assert_eq!(vid.route_path(), "/downloadstorage");
    assert_eq!(vid.chunk_bytes(), 512 * 1024);

    let file = seen.iter().find(|d| d.file_id == "cid-big-file").unwrap();
    assert_eq!(file.filetype(), FAVORITE_DOWNLOAD_FILETYPE_V4);
    assert_eq!(file.route_path(), "/downloadstoragev4");
    assert_eq!(file.chunk_bytes(), 512 * 1024);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn md5_and_size_mismatches_fail_retryably_and_keep_nothing() {
    let (_tmp, core, cdn) = fixture();
    let good = b"expected favorite payload bytes".to_vec();
    let good_md5 = hex_string(&wechat_protocol::crypto::md5(&good));
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_md5\"><datatitle>a.bin</datatitle>\
           <cdn_dataurl>cid-md5</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{len}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_size\"><datatitle>b.bin</datatitle>\
           <cdn_dataurl>cid-size</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
           <fullmd5>{good_md5}</fullmd5><fullsize>{len}</fullsize></dataitem>\
         </datalist></favitem>",
        len = good.len(),
    );
    seed_favorite(&core, 40, 18, &xml);

    // MD5 mismatch (same length, different bytes) -> failed, retryable, nothing kept.
    let mut wrong_md5 = good.clone();
    wrong_md5[0] ^= 0xff;
    cdn.push("cid-md5", ScriptedReply::Bytes(wrong_md5));
    let j_md5 = core
        .start_favorite_media_transfer("one", 40, "d_md5", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_md5.id).await, "failed");
    let a_md5 = core
        .media_asset("one", j_md5.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(a_md5.state, "failed");
    assert_eq!(a_md5.reason.as_deref(), Some("media_integrity_failed"));
    assert!(a_md5.retryable);
    assert!(!core.store.media_asset_cached("one", &a_md5.id).unwrap());
    let (location, _) = core.profile_location_keys("one").unwrap();
    let bad_fk = favorite_file_key("d_md5", &good_md5, false);
    assert!(!location
        .root()
        .join(format!("business/favorite/data/{}/{bad_fk}", &bad_fk[..2]))
        .exists());

    // Size mismatch -> failed, retryable, nothing kept.
    cdn.push("cid-size", ScriptedReply::Bytes(b"short".to_vec()));
    let j_size = core
        .start_favorite_media_transfer(
            "one",
            40,
            "d_size",
            transfer_request(MediaVariant::Original),
        )
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_size.id).await, "failed");
    let a_size = core
        .media_asset("one", j_size.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(a_size.state, "failed");
    assert_eq!(a_size.reason.as_deref(), Some("media_integrity_failed"));
    assert!(a_size.retryable);
    assert!(!core.store.media_asset_cached("one", &a_size.id).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_codes_and_network_errors_set_exact_states() {
    let (_tmp, core, cdn) = fixture();
    let good = b"expected favorite payload bytes".to_vec();
    let good_md5 = hex_string(&wechat_protocol::crypto::md5(&good));
    let mut items = format!(
        "<dataitem datatype=\"8\" dataid=\"d_net\"><datatitle>c.bin</datatitle>\
         <cdn_dataurl>cid-net</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
         <fullmd5>{good_md5}</fullmd5><fullsize>{}</fullsize></dataitem>",
        good.len(),
    );
    for (idx, code) in FAVORITE_MEDIA_EXPIRED_CODES.iter().enumerate() {
        items.push_str(&format!(
            "<dataitem datatype=\"8\" dataid=\"d_exp_{idx}\"><datatitle>e{idx}.bin</datatitle>\
             <cdn_dataurl>cid-exp-{code}</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
             <fullsize>16</fullsize></dataitem>"
        ));
    }
    seed_favorite(
        &core,
        41,
        18,
        &format!("<favitem type=\"18\"><version>1</version><datalist>{items}</datalist></favitem>"),
    );

    // Every expired code -> expired, reason media_expired, not retryable, 1 call only.
    for (idx, code) in FAVORITE_MEDIA_EXPIRED_CODES.iter().enumerate() {
        let before = cdn.call_count();
        let cid = format!("cid-exp-{code}");
        cdn.push(&cid, ScriptedReply::CdnCode(*code as i32));
        let j = core
            .start_favorite_media_transfer(
                "one",
                41,
                &format!("d_exp_{idx}"),
                transfer_request(MediaVariant::Original),
            )
            .unwrap();
        assert_eq!(wait_for_job(&core, &j.id).await, "expired", "code {code}");
        assert_eq!(
            cdn.call_count() - before,
            1,
            "code {code} must make 1 request"
        );
        let asset = core
            .media_asset("one", j.asset_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(asset.state, "expired");
        assert_eq!(asset.reason.as_deref(), Some("media_expired"));
        assert!(!asset.retryable);
        let repeat = core
            .start_favorite_media_transfer(
                "one",
                41,
                &format!("d_exp_{idx}"),
                transfer_request(MediaVariant::Original),
            )
            .unwrap_err();
        assert!(codes::MEDIA_EXPIRED.is(&repeat), "{repeat:#}");
    }

    // Network error -> failed, retryable, and a fresh transfer succeeds.
    cdn.push("cid-net", ScriptedReply::NetworkError);
    cdn.push("cid-net", ScriptedReply::Bytes(good.clone()));
    let j_net = core
        .start_favorite_media_transfer("one", 41, "d_net", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_eq!(wait_for_job(&core, &j_net.id).await, "failed");
    let a_net = core
        .media_asset("one", j_net.asset_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(a_net.state, "failed");
    assert_eq!(a_net.reason.as_deref(), Some("transport_unavailable"));
    assert!(a_net.retryable);

    let j_net2 = core
        .start_favorite_media_transfer("one", 41, "d_net", transfer_request(MediaVariant::Original))
        .unwrap();
    assert_ne!(j_net2.id, j_net.id);
    assert_eq!(wait_for_job(&core, &j_net2.id).await, "available");
    assert_eq!(core.media_content("one", &a_net.id).unwrap().bytes, good);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn note_body_prefetch_is_bounded_and_skips_cached_bodies() {
    let (_tmp, core, cdn) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "precache-note-bodies").unwrap();
    let mut ids = Vec::new();
    let total_notes = MAX_NOTE_BODY_PREFETCH_PER_SYNC as u32 + 4;
    for i in 1..=total_notes {
        let fav_id = 100 + i;
        let data_id = format!("body_{i}");
        let html = format!("<p>Note body {i}</p>").into_bytes();
        let md5 = hex_string(&wechat_protocol::crypto::md5(&html));
        let xml = format!(
            "<favitem type=\"18\"><version>1</version><datalist>\
             <dataitem datatype=\"8\" dataid=\"{data_id}\" htmlid=\"WeNoteHtmlFile\">\
               <datafmt>htm</datafmt><cdn_dataurl>cid-note-{i}</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
               <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize>\
             </dataitem>\
             <dataitem datatype=\"2\" dataid=\"img_{i}\" htmlid=\"WeNote_1\">\
               <datafmt>png</datafmt><cdn_dataurl>cid-img-{i}</cdn_dataurl><cdn_datakey>{KEY}</cdn_datakey>\
               <fullsize>128</fullsize>\
             </dataitem>\
             </datalist></favitem>",
            html.len()
        );
        seed_favorite(&core, fav_id, 18, &xml);
        if i <= 2 {
            // Pre-cache the first two note bodies in the official V2 cache.
            let fk = favorite_file_key(&data_id, &md5, false);
            wechat_profile::apply_favorite_media(
                &location,
                &keys,
                FavoriteMediaSlot::Data,
                &fk,
                wechat_profile::MediaPayload::Bytes(&html),
                &options,
            )
            .unwrap();
        } else {
            cdn.push(&format!("cid-note-{i}"), ScriptedReply::Bytes(html));
        }
        ids.push(fav_id);
    }

    // Hold CDN so we can verify exactly which jobs were started without racing.
    let _rx = cdn.hold();
    let started = core.prefetch_favorite_note_bodies("one", &ids);
    assert_eq!(started, MAX_NOTE_BODY_PREFETCH_PER_SYNC);

    // The 2 pre-cached bodies are already `available` with 0 downloads queued for them.
    for i in 1..=2 {
        let assets = core
            .favorite_item_assets("one", 100 + i, &format!("body_{i}"))
            .unwrap();
        assert_eq!(assets[0].state, "available");
        assert!(assets[0].job_id.is_none());
    }
    // Bodies 3..=12 were queued; 13..=14 stayed untouched beyond the per-pass cap; no images were queued.
    for i in (MAX_NOTE_BODY_PREFETCH_PER_SYNC as u32 + 3)..=total_notes {
        let assets = core
            .favorite_item_assets("one", 100 + i, &format!("body_{i}"))
            .unwrap();
        assert_eq!(assets[0].state, "pending");
        assert!(assets[0].job_id.is_none());
    }
    cdn.release();
    for i in 3..=(MAX_NOTE_BODY_PREFETCH_PER_SYNC as u32 + 2) {
        let assets = core
            .favorite_item_assets("one", 100 + i, &format!("body_{i}"))
            .unwrap();
        let job_id = assets[0].job_id.as_deref().expect("prefetched job_id");
        assert_eq!(wait_for_job(&core, job_id).await, "available");
    }
    let seen = cdn.take_seen();
    assert_eq!(seen.len(), MAX_NOTE_BODY_PREFETCH_PER_SYNC);
    assert!(seen.iter().all(|d| d.file_id.starts_with("cid-note-")));
}
