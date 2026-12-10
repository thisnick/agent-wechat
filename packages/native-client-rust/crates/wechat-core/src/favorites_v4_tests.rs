//! End-to-end and core-level tests for Favorites chunked `/uploadstoragev4`
//! uploads (> 25 MiB up to 200 MiB):
//! - Upload failure returns `favorite_media_upload_failed` with zero CGI 401/426
//!   calls and nothing written to the profile.
//! - Large pictures (> 25 MiB) keep `datatype = 2`, `datafmt = "jpg"`, small
//!   thumbnail on `/uploadstorage` (`filetype = 10001`), main file on
//!   `/uploadstoragev4` (`filetype = 10007`).
//! - Large videos (> 25 MiB) keep `datatype = 4`, thumbnail on `/uploadstorage`
//!   (`filetype = 10002`), main file on `/uploadstoragev4` (`filetype = 10007`).
//! - Oversized files (> 200 MiB) refuse with `favorite_media_too_large` before
//!   reading bytes (staged upload, chat note block, and #1099 chat favorite).
//! - End-to-end rich note and #1099 chat-message favorite over the real
//!   `CdnClient::upload_favorite_source_async` + scripted `HttpTransport`.
use super::*;
use crate::media::plain::PlainFile;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;
use wechat_error::codes;
use wechat_protocol::favorites::{
    FavoriteEditReply, PreparedFavoriteSource, FAVORITE_V4_THRESHOLD, NOTE_FILE_SIZE_LIMIT,
};
use wechat_protocol::media::{pack_cdn, unpack_cdn, CdnClient, CdnConfig, CdnFields};
use wechat_protocol::transport::{
    Clock, HttpRequest, HttpResponse, HttpTransport, TransportFuture,
};

struct FastClock;

impl Clock for FastClock {
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_000)
    }
    fn monotonic_ms(&self) -> u64 {
        1_000
    }
    fn sleep<'a>(&'a self, _duration: Duration) -> TransportFuture<'a, ()> {
        Box::pin(async {})
    }
}

#[derive(Clone, Debug)]
struct CdnHit {
    path: String,
    filetype: i64,
    rangestart: i64,
    rangeend: i64,
    totalsize: i64,
    rawtotalsize: i64,
}

#[derive(Default)]
struct CdnHttp {
    hits: Mutex<Vec<CdnHit>>,
    fail_all: AtomicBool,
    next_id: AtomicUsize,
}

impl HttpTransport for CdnHttp {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            let fields = unpack_cdn(&request.body)?;
            let int = |k: &str| -> i64 {
                std::str::from_utf8(&fields[k])
                    .unwrap()
                    .parse::<i64>()
                    .unwrap()
            };
            let rangestart = int("rangestart");
            let rangeend = int("rangeend");
            let totalsize = int("totalsize");
            let rawtotalsize = int("rawtotalsize");
            self.hits.lock().unwrap().push(CdnHit {
                path: request.url.path().to_owned(),
                filetype: int("filetype"),
                rangestart,
                rangeend,
                totalsize,
                rawtotalsize,
            });
            let mut reply = CdnFields::new();
            if self.fail_all.load(Ordering::Acquire) {
                // Non-retryable overload error so upload fails immediately in 1 request.
                reply.insert("retcode".into(), b"-5102902".to_vec());
            } else {
                reply.insert("retcode".into(), b"0".to_vec());
                for key in ["seq", "rangestart", "rangeend"] {
                    reply.insert(key.into(), fields[key].clone());
                }
                if rangeend + 1 == totalsize {
                    let n = self.next_id.fetch_add(1, Ordering::AcqRel) + 1;
                    reply.insert("fileid".into(), format!("cdn-file-{n}").into_bytes());
                }
            }
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        })
    }
}

struct V4Upstream {
    cdn_http: Arc<CdnHttp>,
    next_fav_id: AtomicU32,
    adds: Mutex<Vec<FavoriteAddRequest>>,
    edits: Mutex<Vec<(u32, String)>>,
}

impl V4Upstream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            cdn_http: Arc::new(CdnHttp::default()),
            next_fav_id: AtomicU32::new(42),
            adds: Mutex::new(Vec::new()),
            edits: Mutex::new(Vec::new()),
        })
    }

    fn hits(&self) -> Vec<CdnHit> {
        self.cdn_http.hits.lock().unwrap().clone()
    }
}

impl crate::upstream::Upstream for V4Upstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_check_fast_upload(
        &self,
        _: &mut AccountState,
        checks: &[FavoriteFastUploadCheck],
    ) -> Result<Vec<FavoriteFastUploadResult>> {
        Ok(checks
            .iter()
            .map(|c| FavoriteFastUploadResult {
                data_id: c.data_id.clone(),
                file_id: String::new(),
                aes_key: String::new(),
                status: 0,
            })
            .collect())
    }
    fn favorites_upload(
        &self,
        _: &mut AccountState,
        prepared: &PreparedFavoriteSource,
    ) -> Result<FavoriteCdnFile> {
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 123_456,
                client_version: 0x1800_0000,
                client_os_type: "Linux".into(),
                auth_key: b"synthetic-auth-key".to_vec(),
                server_ips: vec![Ipv4Addr::new(1, 1, 1, 1)],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )?;
        crate::async_bridge::block_on(cdn.upload_favorite_source_async(
            prepared,
            &*self.cdn_http,
            &FastClock,
        ))
    }
    fn favorites_add(
        &self,
        _: &mut AccountState,
        request: &FavoriteAddRequest,
    ) -> Result<FavoriteAddReply> {
        self.adds.lock().unwrap().push(request.clone());
        let id = self.next_fav_id.fetch_add(1, Ordering::AcqRel);
        Ok(add_reply(0, id))
    }
    fn favorites_edit(
        &self,
        _: &mut AccountState,
        id: u32,
        xml: &str,
    ) -> Result<FavoriteEditReply> {
        self.edits.lock().unwrap().push((id, xml.to_owned()));
        Ok(FavoriteEditReply {
            ret: 0,
            xml: xml.to_owned(),
            update_seq: 60,
            update_time: 1_800_000_000,
            device_id: String::new(),
            failed_file_ids: vec![],
            raw: vec![],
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
        _: FavoriteSyncSelector,
        _: &[u8],
        _: FavoriteSyncScene,
    ) -> Result<FavoriteSyncPage> {
        Ok(FavoriteSyncPage {
            items: vec![],
            tags: vec![],
            skipped: vec![],
            more: false,
            next_key: vec![],
            raw: vec![],
        })
    }
    fn favorites_batch_get(&self, _: &mut AccountState, _: &[u32]) -> Result<FavoriteBatch> {
        Ok(FavoriteBatch {
            objects: vec![],
            skipped: vec![],
            missing: vec![],
            raw: vec![],
        })
    }
}

fn v4_fixture() -> (tempfile::TempDir, Arc<Core>, Arc<V4Upstream>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let upstream = V4Upstream::new();
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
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
    (temporary, core, upstream)
}

/// Write a valid 16x16 JPEG padded with valid JPEG COM (`0xFF 0xFE`) segments
/// to exactly `target_len` bytes, returning a streaming `PlainFile`.
fn make_padded_jpeg(target_len: usize) -> PlainFile {
    let img = image::RgbImage::from_pixel(16, 16, image::Rgb([40, 120, 200]));
    let mut base = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut base, 80)
        .encode_image(&img)
        .unwrap();
    assert_eq!(&base[..2], &[0xFF, 0xD8]);
    let mut remaining = target_len - base.len();
    let zeros = vec![0u8; 65_533];
    PlainFile::write_with("wechat-v4-jpeg-", |out| {
        out.write_all(&base[..2])?;
        while remaining > 65_537 {
            let chunk = if remaining >= 65_537 + 4 {
                65_537
            } else {
                remaining - 4
            };
            let len_field = (chunk - 2) as u16;
            out.write_all(&[0xFF, 0xFE])?;
            out.write_all(&len_field.to_be_bytes())?;
            out.write_all(&zeros[..chunk - 4])?;
            remaining -= chunk;
        }
        assert!(remaining >= 4);
        let len_field = (remaining - 2) as u16;
        out.write_all(&[0xFF, 0xFE])?;
        out.write_all(&len_field.to_be_bytes())?;
        out.write_all(&zeros[..remaining - 4])?;
        out.write_all(&base[2..])?;
        Ok(())
    })
    .unwrap()
}

/// Write a valid MP4 padded with a trailing ISO BMFF `free` box to exactly
/// `target_len` bytes, returning a streaming `PlainFile`.
fn make_padded_mp4(target_len: usize) -> PlainFile {
    let dir = wechat_platform::private_tempdir("wechat-v4-mp4-").unwrap();
    let path = dir.path().join("clip.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg("testsrc=size=160x120:rate=15:duration=2")
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let base = std::fs::read(&path).unwrap();
    let pad_box_len = target_len - base.len();
    assert!(pad_box_len >= 8);
    let zeros = vec![0u8; 256 * 1024];
    PlainFile::write_with("wechat-v4-video-", |out| {
        out.write_all(&base)?;
        out.write_all(&(pad_box_len as u32).to_be_bytes())?;
        out.write_all(b"free")?;
        let mut left = pad_box_len - 8;
        while left > 0 {
            let n = left.min(zeros.len());
            out.write_all(&zeros[..n])?;
            left -= n;
        }
        Ok(())
    })
    .unwrap()
}

/// Write a synthetic binary file of exactly `target_len` bytes, returning a `PlainFile`.
fn make_large_binary(target_len: usize) -> PlainFile {
    let block: Vec<u8> = (0..256 * 1024)
        .map(|i| ((i * 19) ^ (i >> 5)) as u8)
        .collect();
    PlainFile::write_with("wechat-v4-bin-", |out| {
        let mut left = target_len;
        while left > 0 {
            let n = left.min(block.len());
            out.write_all(&block[..n])?;
            left -= n;
        }
        Ok(())
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_note_file_and_chat_favorite_upload_end_to_end_via_v4() {
    let (_temporary, core, upstream) = v4_fixture();
    let large_len = FAVORITE_V4_THRESHOLD + 1; // 26,214,401 B

    // 1. End-to-end note with a > 25 MiB staged file via Core::add_favorite_note_input.
    let bin = make_large_binary(large_len);
    let bin_digest = bin.favorite_digest().unwrap();
    let staged = core
        .upload_source_stream(
            "one",
            "archive.bin",
            "application/octet-stream",
            &mut bin.open().unwrap(),
        )
        .unwrap();
    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "Large attachment".into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: staged.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (added.id, added.outcome),
        (Some(42), FavoriteChangeOutcome::Applied)
    );

    let hits = upstream.hits();
    let v4_hits: Vec<_> = hits
        .iter()
        .filter(|h| h.path == "/uploadstoragev4")
        .collect();
    let small_hits: Vec<_> = hits.iter().filter(|h| h.path == "/uploadstorage").collect();
    assert_eq!(small_hits.len(), 1, "note HTML body uses /uploadstorage");
    assert_eq!(small_hits[0].filetype, 10001);
    assert_eq!(v4_hits.len(), 51, "26,214,401 B streams in 51 v4 chunks");
    assert!(v4_hits.iter().all(|h| h.filetype == 10007));
    assert_eq!(v4_hits[0].rangestart, 0);
    assert_eq!(v4_hits[0].rangeend, 524_287);
    assert_eq!(v4_hits[50].rangestart, 26_214_400);
    assert_eq!(v4_hits[50].rangeend, 26_214_415);
    assert_eq!(v4_hits[0].totalsize, large_len as i64 + 15);
    assert_eq!(v4_hits[0].rawtotalsize, large_len as i64);

    let add_req = upstream.adds.lock().unwrap().pop().unwrap();
    assert!(add_req
        .xml
        .contains(&format!("<fullsize>{large_len}</fullsize>")));
    assert!(add_req
        .xml
        .contains(&format!("<fullmd5>{}</fullmd5>", bin_digest.full_md5)));
    assert!(add_req.xml.contains(&format!(
        "<head256md5>{}</head256md5>",
        bin_digest.head256md5
    )));

    // 2. End-to-end #1099 chat-message favorite > 25 MiB (picture + thumbnail).
    upstream.cdn_http.hits.lock().unwrap().clear();
    let msg_id = message(
        &core,
        3,
        "peer",
        OWN,
        &format!(
            "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='syn-big' \
             length='{large_len}' cdnthumburl='syn-thumb' cdnthumbaeskey='09090909090909090909090909090909' \
             cdnthumblength='300'/></msg>"
        ),
        810,
    );
    let large_jpg = make_padded_jpeg(large_len);
    for asset in core.media_assets("one", &msg_id).unwrap() {
        if asset.variant == MediaVariant::Thumbnail {
            let _ = core.cache_asset(
                "one",
                &asset.id,
                &[9u8; 300],
                "image/jpeg",
                Some(MediaVariant::Thumbnail),
                None,
            );
        } else {
            let mut meta = serde_json::to_value(&asset).unwrap();
            meta["state"] = serde_json::json!("available");
            meta["byteLength"] = serde_json::json!(large_jpg.byte_length);
            meta["sha256"] = serde_json::json!(large_jpg.sha256);
            meta["contentType"] = serde_json::json!("image/jpeg");
            core.save_asset_file("one", &asset.id, &meta, &large_jpg)
                .unwrap();
        }
    }
    let chat_added = core.add_favorite("one", &msg_id).await.unwrap();
    assert_eq!(
        (chat_added.id, chat_added.outcome),
        (Some(43), FavoriteChangeOutcome::Applied)
    );
    let chat_hits = upstream.hits();
    let chat_v4: Vec<_> = chat_hits
        .iter()
        .filter(|h| h.path == "/uploadstoragev4")
        .collect();
    let chat_small: Vec<_> = chat_hits
        .iter()
        .filter(|h| h.path == "/uploadstorage")
        .collect();
    assert_eq!(chat_v4.len(), 51);
    assert!(chat_v4.iter().all(|h| h.filetype == 10007));
    assert_eq!(chat_small.len(), 1);
    assert_eq!(chat_small[0].filetype, 10001);
    assert_eq!(source_rows(&core, "810").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_picture_and_video_notes_keep_media_types_and_split_thumb_vs_v4_routes() {
    let (_temporary, core, upstream) = v4_fixture();
    let large_len = FAVORITE_V4_THRESHOLD + 1;

    // Large picture (> 25 MiB) keeps datatype=2, datafmt=jpg, thumb -> /uploadstorage (10001),
    // main picture -> /uploadstoragev4 (10007).
    let jpeg_file = make_padded_jpeg(large_len);
    let img_src = core
        .upload_source_stream(
            "one",
            "big_photo",
            "image/jpeg",
            &mut jpeg_file.open().unwrap(),
        )
        .unwrap();
    let video_file = make_padded_mp4(large_len);
    let vid_src = core
        .upload_source_stream(
            "one",
            "big_clip.mp4",
            "video/mp4",
            &mut video_file.open().unwrap(),
        )
        .unwrap();

    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Image {
                        source_id: img_src.id,
                    },
                    FavoriteNoteBlock::Video {
                        source_id: vid_src.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);

    let req = upstream.adds.lock().unwrap().pop().unwrap();
    let doc = roxmltree::Document::parse(&req.xml).unwrap();
    let items: Vec<_> = doc
        .descendants()
        .filter(|n| n.is_element() && n.has_tag_name("dataitem"))
        .collect();
    let img_node = items
        .iter()
        .find(|n| n.attribute("datatype") == Some("2"))
        .expect("image dataitem");
    let img_fmt = img_node
        .children()
        .find(|c| c.has_tag_name("datafmt"))
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert_eq!(img_fmt, "jpg");
    let vid_node = items
        .iter()
        .find(|n| n.attribute("datatype") == Some("4"))
        .expect("video dataitem");
    let vid_dur: u32 = vid_node
        .children()
        .find(|c| c.has_tag_name("duration"))
        .and_then(|c| c.text())
        .and_then(|t| t.parse().ok())
        .unwrap_or(0);
    assert!(vid_dur >= 1);

    // Verify CDN routes: 2 large payloads -> 102 /uploadstoragev4 chunks (10007),
    // body + image thumb -> /uploadstorage (10001), video thumb -> /uploadstorage (10002).
    let hits = upstream.hits();
    let v4: Vec<_> = hits
        .iter()
        .filter(|h| h.path == "/uploadstoragev4")
        .collect();
    let small: Vec<_> = hits.iter().filter(|h| h.path == "/uploadstorage").collect();
    assert_eq!(v4.len(), 102);
    assert!(v4.iter().all(|h| h.filetype == 10007));
    assert_eq!(small.iter().filter(|h| h.filetype == 10001).count(), 2); // body + image thumb
    assert_eq!(small.iter().filter(|h| h.filetype == 10002).count(), 1); // video thumb
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_failure_returns_favorite_media_upload_failed_without_cgi_or_profile_writes() {
    let (_temporary, core, upstream) = v4_fixture();
    upstream.cdn_http.fail_all.store(true, Ordering::Release);

    let staged = core
        .upload_source("one", "doc.bin", "application/octet-stream", &[0x55; 64])
        .unwrap();
    let err = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::File {
                    source_id: staged.id,
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_MEDIA_UPLOAD_FAILED.is(&err), "{err:#}");
    assert_eq!(
        upstream.hits().len(),
        1,
        "failed on CDN overload reply, not local config"
    );
    assert!(upstream.adds.lock().unwrap().is_empty());
    assert!(upstream.edits.lock().unwrap().is_empty());
    let listed = core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    assert!(listed.items.is_empty());

    // Standalone chat picture favorite also fails cleanly with no CGI 401 and no profile write.
    let msg_id = cached_picture(&core, 820);
    let err = core.add_favorite("one", &msg_id).await.unwrap_err();
    assert!(codes::FAVORITE_MEDIA_UPLOAD_FAILED.is(&err), "{err:#}");
    assert_eq!(upstream.hits().len(), 2);
    assert!(upstream.adds.lock().unwrap().is_empty());
    assert!(source_rows(&core, "820").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversize_over_200_mib_refuses_before_reading_for_staged_note_and_chat_favorites() {
    let (_temporary, core, upstream) = v4_fixture();
    let over_200m = NOTE_FILE_SIZE_LIMIT + 1;

    // 1. Staged upload with > 200 MiB metadata (and 1-byte dummy blob) fails BEFORE decrypt/read.
    core.store
        .create_media_source(
            "one",
            "oversize-staged",
            "huge.bin",
            "application/octet-stream",
            over_200m,
            &"c".repeat(64),
            &[1],
        )
        .unwrap();
    let err = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::File {
                    source_id: "oversize-staged".into(),
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_MEDIA_TOO_LARGE.is(&err), "{err:#}");

    // 2. Chat picture message advertising > 200 MiB (no bytes cached) fails BEFORE download/read
    // on BOTH note block AND #1099 standalone chat favorite!
    let msg_id = message(
        &core,
        3,
        "peer",
        OWN,
        &format!(
            "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='syn-huge' \
             length='{over_200m}'/></msg>"
        ),
        830,
    );
    let note_err = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Message {
                    message_id: msg_id.clone(),
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::FAVORITE_MEDIA_TOO_LARGE.is(&note_err),
        "{note_err:#}"
    );

    let chat_err = core.add_favorite("one", &msg_id).await.unwrap_err();
    assert!(
        codes::FAVORITE_MEDIA_TOO_LARGE.is(&chat_err),
        "{chat_err:#}"
    );
    assert!(upstream.hits().is_empty());
    assert!(upstream.adds.lock().unwrap().is_empty());
}
