//! End-to-end HTTP route tests for Channels video streaming on both Moments
//! (`/moments/{id}/media/{index}/content`) and Favorites
//! (`/favorites/{id}/channels/content`), asserting `HEAD`/`GET` consistency,
//! stable `ETag`, `206 Partial Content` on open-ended/prefix/mid/suffix ranges,
//! and conditional `If-Range` / `If-None-Match` / `416` responses.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use wechat_core::Core;
use wechat_media::channels::{
    apply_channels_prefix, channels_prefix_keystream, CHANNELS_PREFIX_BYTES,
};
use wechat_protocol::transport::{
    AsyncHttpBodySink, HttpRequest, HttpResponse, HttpResponseHead, HttpTransport, TransportFuture,
};
use wechat_protocol::{AccountState, ChannelsMedia, ChannelsPost};
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const BIG: u64 = 1 << 63;
const DECODE_KEY: u64 = 4242;

fn synthetic_mp4(total_size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x10, b'm', b'o', b'o', b'v', 0x00, 0x00, 0x00, 0x08, b'm', b'v', b'h',
        b'd',
    ]);
    let mdat_size = (total_size - 40) as u64;
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&mdat_size.to_be_bytes());
    while out.len() < total_size {
        out.push(((out.len() * 19 + 7) % 251) as u8);
    }
    out
}

/// Mock CDN reproducing all three observed Channels CDN quirks:
/// mismatched advertised `file_size`, `200 OK` on full-file ranges, and
/// corrupted bytes for non-zero ranges starting below 128 KiB.
struct MockChannelsHttp {
    encrypted: Vec<u8>,
    requests: Mutex<Vec<Option<String>>>,
}

impl HttpTransport for MockChannelsHttp {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        unreachable!("Channels streaming uses send_streaming_async")
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let range = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                .map(|(_, v)| v.clone());
            self.requests.lock().unwrap().push(range.clone());
            let total = self.encrypted.len();
            let (start, end, ranged) = match range.as_deref() {
                Some(spec) => {
                    let (s, e) = spec
                        .strip_prefix("bytes=")
                        .unwrap()
                        .split_once('-')
                        .unwrap();
                    let s: usize = s.parse().unwrap();
                    let e = if e.is_empty() {
                        total - 1
                    } else {
                        e.parse::<usize>().unwrap().min(total - 1)
                    };
                    (s, e, true)
                }
                None => (0, total - 1, false),
            };
            let full_file = start == 0 && end + 1 == total;
            let status = if !ranged || full_file { 200 } else { 206 };
            let (slice_start, slice_end) = if status == 200 {
                (0, total - 1)
            } else {
                (start, end)
            };
            let mut body = self.encrypted[slice_start..=slice_end].to_vec();
            if status == 206 && slice_start > 0 && slice_start < CHANNELS_PREFIX_BYTES {
                let corrupt_end = CHANNELS_PREFIX_BYTES
                    .saturating_sub(slice_start)
                    .min(body.len());
                for byte in &mut body[..corrupt_end] {
                    *byte ^= 0xFF;
                }
            }
            let mut headers = vec![
                ("Content-Type".into(), "video/mp4".into()),
                ("X-ErrNo".into(), "0".into()),
                ("Content-Length".into(), body.len().to_string()),
            ];
            if status == 206 {
                headers.push((
                    "Content-Range".into(),
                    format!("bytes {slice_start}-{slice_end}/{total}"),
                ));
            }
            let head = HttpResponseHead { status, headers };
            sink.head(&head).await?;
            for piece in body.chunks(16_384) {
                sink.chunk(piece).await?;
            }
            Ok(head)
        })
    }
}

struct MockChannelsUpstream {
    http: Arc<MockChannelsHttp>,
}

impl wechat_core::upstream::Upstream for MockChannelsUpstream {
    fn kind(&self) -> wechat_core::upstream::UpstreamKind {
        wechat_core::upstream::UpstreamKind::Native
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        checkpoint()?;
        Ok(ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=api",
            "&token=t1",
            DECODE_KEY,
            Some(122 * 1024 * 1024),
        ))
    }
}

fn setup_channels_api(
    tid: u64,
    fav_id: u32,
) -> (tempfile::TempDir, Router, Arc<MockChannelsHttp>, Vec<u8>) {
    let plain = synthetic_mp4(262_144);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(DECODE_KEY));
    let http = Arc::new(MockChannelsHttp {
        encrypted,
        requests: Mutex::new(Vec::new()),
    });
    let upstream = Arc::new(MockChannelsUpstream { http: http.clone() });
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    let (location, keys) = crate::test_accounts::profile(&core);
    crate::test_accounts::sign_in(&core);
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "api-channels-stream-fixture".into(),
    };
    let moment_xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject>",
        "<contentStyle>28</contentStyle><finderFeed>",
        "<objectId>9000000000000000101</objectId>",
        "<objectNonceId>3333333333_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<videoPlayDuration>111</videoPlayDuration>",
        "</media></mediaList></finderFeed></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &wechat_profile::MomentObject {
            id: tid,
            create_time: 1_790_000_100,
            object_desc: moment_xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &wechat_profile::MomentTimeline::Feed,
        0,
        &[row],
        &options,
    )
    .unwrap();
    let fav_xml = concat!(
        "<favitem type=\"20\"><title>Studio</title><finderFeed>",
        "<objectId>9000000000000000102</objectId>",
        "<objectNonceId>4444444444_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor Fav</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<videoPlayDuration>111</videoPlayDuration>",
        "</media></mediaList></finderFeed></favitem>",
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteItemChange {
            id: fav_id,
            item_type: 20,
            flag: 0,
            update_time: 1_790_000_101,
            update_seq: fav_id,
        }],
        &[fav_id as u8],
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: fav_id,
            flag: 0,
            update_time: 1_790_000_101,
            update_seq: fav_id,
            edit_count: 1,
            xml: fav_xml.into(),
        }],
        &options,
    )
    .unwrap();
    (temp, router(core, OWNER), http, plain)
}

async fn send_media_request(
    app: &Router,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
) -> (u16, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {OWNER}"));
    for (name, value) in extra_headers {
        builder = builder.header(*name, *value);
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

async fn assert_route_head_and_ranges(app: &Router, path: &str, plain: &[u8]) {
    let total = plain.len();
    let total_str = total.to_string();

    // 1. Cold HEAD reports actual CDN byte length and ETag, not the 122 MiB metadata hint.
    let (status, head_headers, head_body) = send_media_request(app, "HEAD", path, &[]).await;
    assert_eq!(status, 200, "{path}");
    assert!(head_body.is_empty());
    assert_eq!(header_str(&head_headers, "content-type"), Some("video/mp4"));
    assert_eq!(header_str(&head_headers, "accept-ranges"), Some("bytes"));
    assert_eq!(
        header_str(&head_headers, "content-length"),
        Some(total_str.as_str())
    );
    let etag = header_str(&head_headers, "etag").unwrap().to_owned();
    assert!(etag.ends_with(&format!("-{total}\"")), "{etag}");

    // 2. Ranged HEAD matches the exact 206 headers of a ranged GET.
    let (status, rh, rbody) =
        send_media_request(app, "HEAD", path, &[("range", "bytes=0-1")]).await;
    assert_eq!(status, 206, "{path}");
    assert!(rbody.is_empty());
    assert_eq!(
        header_str(&rh, "content-range"),
        Some(format!("bytes 0-1/{total}").as_str())
    );
    assert_eq!(header_str(&rh, "content-length"), Some("2"));
    assert_eq!(header_str(&rh, "etag"), Some(etag.as_str()));

    // 3. Satisfiable ranges (open-ended bytes=0-, bytes=0-1, prefix bytes=8-27, mid, suffix).
    for (range_hdr, start, end) in [
        ("bytes=0-", 0usize, total - 1),
        ("bytes=0-1", 0, 1),
        ("bytes=8-27", 8, 27),
        ("bytes=150000-150099", 150_000, 150_099),
        ("bytes=-500", total - 500, total - 1),
    ] {
        let (status, headers, body) = send_media_request(
            app,
            "GET",
            path,
            &[("range", range_hdr), ("if-range", etag.as_str())],
        )
        .await;
        assert_eq!(status, 206, "{path} {range_hdr}");
        assert_eq!(
            header_str(&headers, "content-range"),
            Some(format!("bytes {start}-{end}/{total}").as_str()),
            "{path} {range_hdr}"
        );
        assert_eq!(
            header_str(&headers, "content-length"),
            Some((end - start + 1).to_string().as_str()),
            "{path} {range_hdr}"
        );
        assert_eq!(header_str(&headers, "etag"), Some(etag.as_str()));
        assert_eq!(body, plain[start..=end], "{path} {range_hdr}");
    }

    // 4. Plain GET matches HEAD length and ETag, If-None-Match -> 304, out-of-bounds -> 416.
    let (status, headers, body) = send_media_request(app, "GET", path, &[]).await;
    assert_eq!(status, 200, "{path}");
    assert_eq!(
        header_str(&headers, "content-length"),
        Some(total_str.as_str())
    );
    assert_eq!(header_str(&headers, "etag"), Some(etag.as_str()));
    assert_eq!(body, plain);

    let (status, headers, body) =
        send_media_request(app, "GET", path, &[("if-none-match", etag.as_str())]).await;
    assert_eq!(status, 304, "{path}");
    assert_eq!(header_str(&headers, "etag"), Some(etag.as_str()));
    assert!(body.is_empty());

    let oob = format!("bytes={total}-");
    let (status, headers, _) =
        send_media_request(app, "GET", path, &[("range", oob.as_str())]).await;
    assert_eq!(status, 416, "{path}");
    assert_eq!(
        header_str(&headers, "content-range"),
        Some(format!("bytes */{total}").as_str())
    );
    assert_eq!(header_str(&headers, "etag"), Some(etag.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_content_routes_keep_head_get_etag_consistent_and_return_206_for_all_ranges() {
    let tid = BIG + 810;
    let fav_id = 81;
    let (_temp, app, _http, plain) = setup_channels_api(tid, fav_id);
    assert_route_head_and_ranges(
        &app,
        &format!("/v1/accounts/one/moments/{tid}/media/0/content"),
        &plain,
    )
    .await;
    assert_route_head_and_ranges(
        &app,
        &format!("/v1/accounts/one/favorites/{fav_id}/channels/content"),
        &plain,
    )
    .await;
}
