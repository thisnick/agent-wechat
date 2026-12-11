//! End-to-end HTTP route matrix tests for on-demand Range streaming of BOTH
//! Channels and regular non-faststart videos across Chat (`/media/{id}/content`),
//! Favorites (`/media/{id}/content`), and Moments
//! (`/moments/{id}/media/{index}/content`), including `HEAD`/`GET` consistency,
//! always-`206` on satisfiable ranges (including `bytes=0-`), EOF `moov` seeks,
//! `If-Range`, `If-None-Match` 304, `416`, `POST /media-tickets` (`?ticket=`),
//! and `?download=1`.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::net::Ipv4Addr;
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_media::channels::{
    apply_channels_prefix, channels_prefix_keystream, CHANNELS_PREFIX_BYTES,
};
use wechat_profile::{
    FavoriteDetail, FavoriteItemChange, MessageProjection, MomentObject, MomentTimeline, RawFields,
    SqlValue, WriteOptions,
};
use wechat_protocol::media::{pack_cdn, unpack_cdn, CdnConfig, CdnFields, LargeCdnRoute};
use wechat_protocol::transport::{
    AsyncHttpBodySink, Clock, HttpMethod, HttpRequest, HttpResponse, HttpResponseHead,
    HttpTransport, ProtocolTransport, StreamTransport, TransportFuture,
};
use wechat_protocol::{AccountState, ChannelsMedia, ChannelsPost};
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const BIG: u64 = 1 << 63;
const NIST_AES128_KEY_HEX: &str = "2b7e151628aed2a6abf7158809cf4f3c";
// Independent OpenSSL AES-128-ECB + PKCS#7 fixture blocks (`ftyp` + `mdat` + EOF `moov`).
const HEAD_32_HEX: &str = "000000186674797069736f6d0000020069736f6d6d703431000177086d646174";
const CT_HEAD_32_HEX: &str = "45cf1d04df2e6e7c36b273f2a93e15c58e43477a1b5342b08eafad16f0adfed2";
const MDAT_BLOCK_16_HEX: &str = "101112131415161718191a1b1c1d1e1f";
const CT_MDAT_16_HEX: &str = "c84af0b613435d5d9182801a9bd9320b";
const MOOV_27_HEX: &str = "0000001b6d6f6f766d7668645f6e6f6e6661737473746172742121";
const CT_MOOV_32_HEX: &str = "105a312a64754cf1b7fb32ffbcb291b9f765fae2652bd16f5b75db08d3cb1e1f";
const LARGE_MDAT_BLOCKS: usize = 6000;

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn nonfaststart_aes_fixture() -> (Vec<u8>, Vec<u8>) {
    let head = hex_bytes(HEAD_32_HEX);
    let ct_head = hex_bytes(CT_HEAD_32_HEX);
    let mdat = hex_bytes(MDAT_BLOCK_16_HEX);
    let ct_mdat = hex_bytes(CT_MDAT_16_HEX);
    let moov = hex_bytes(MOOV_27_HEX);
    let ct_moov = hex_bytes(CT_MOOV_32_HEX);
    let mut plain = Vec::with_capacity(head.len() + mdat.len() * LARGE_MDAT_BLOCKS + moov.len());
    plain.extend_from_slice(&head);
    for _ in 0..LARGE_MDAT_BLOCKS {
        plain.extend_from_slice(&mdat);
    }
    plain.extend_from_slice(&moov);
    let mut ct =
        Vec::with_capacity(ct_head.len() + ct_mdat.len() * LARGE_MDAT_BLOCKS + ct_moov.len());
    ct.extend_from_slice(&ct_head);
    for _ in 0..LARGE_MDAT_BLOCKS {
        ct.extend_from_slice(&ct_mdat);
    }
    ct.extend_from_slice(&ct_moov);
    (plain, ct)
}

fn nonfaststart_sns_mp4(total_size: usize) -> Vec<u8> {
    let moov = b"\x00\x00\x00\x24moovmvhd_api_nonfaststart_eof___";
    let head_len = 24 + 16;
    let mdat_len = total_size - head_len - moov.len();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&(mdat_len as u64 + 16).to_be_bytes());
    for i in 0..mdat_len {
        out.push(((i * 29 + 5) % 251) as u8);
    }
    out.extend_from_slice(moov);
    out
}

fn cdn_int(fields: &CdnFields, key: &str) -> u64 {
    std::str::from_utf8(fields.get(key).unwrap())
        .unwrap()
        .parse()
        .unwrap()
}

struct RouteClock;
impl Clock for RouteClock {
    fn unix_time_secs(&self) -> Result<u32> {
        Ok(1_790_000_000)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_790_000_000_000)
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: std::time::Duration) -> TransportFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct UnusedStreams;
impl StreamTransport for UnusedStreams {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: std::time::Duration,
    ) -> TransportFuture<'a, Result<Box<dyn wechat_protocol::transport::AsyncByteStream>>> {
        Box::pin(async { anyhow::bail!("unexpected raw stream connect in API route test") })
    }
}

struct RouteVideoHttp {
    aes_ct: Vec<u8>,
    sns_plain: Vec<u8>,
    channels_ct: Vec<u8>,
}

impl RouteVideoHttp {
    fn serve_stream(&self, req: HttpRequest) -> (HttpResponseHead, Vec<u8>) {
        let range = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.clone());
        let is_sns = req.url.host_str() == Some("sns.video.qq.com");
        let total = if is_sns {
            self.sns_plain.len()
        } else {
            self.channels_ct.len()
        };
        let (start, end) = match range.as_deref() {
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
                (s, e)
            }
            None => (0, total - 1),
        };
        if is_sns {
            let mut body = self.sns_plain[start..=end].to_vec();
            let enc_len = if start < CHANNELS_PREFIX_BYTES {
                let ks = channels_prefix_keystream(1);
                let n = (CHANNELS_PREFIX_BYTES - start).min(body.len());
                apply_channels_prefix(&mut body[..n], 0, &ks);
                CHANNELS_PREFIX_BYTES
            } else {
                0
            };
            let head = HttpResponseHead {
                status: 206,
                headers: vec![
                    ("content-type".into(), "video/mp4".into()),
                    (
                        "content-range".into(),
                        format!("bytes {start}-{end}/{total}"),
                    ),
                    ("content-length".into(), body.len().to_string()),
                    (
                        "x-encflag".into(),
                        if enc_len > 0 { "1" } else { "0" }.into(),
                    ),
                    ("x-enclen".into(), enc_len.to_string()),
                    ("x-snsvideoflag".into(), "xV1".into()),
                    ("x-snsvideoticket".into(), "t-route".into()),
                ],
            };
            return (head, body);
        }
        let status = if range.is_none() || (start == 0 && end + 1 == total) {
            200
        } else {
            206
        };
        let mut body = self.channels_ct[start..=end].to_vec();
        if status == 206 && start > 0 && start < CHANNELS_PREFIX_BYTES {
            let n = (CHANNELS_PREFIX_BYTES - start).min(body.len());
            for b in &mut body[..n] {
                *b ^= 0xFF;
            }
        }
        let mut headers = vec![
            ("content-type".into(), "video/mp4".into()),
            ("x-errno".into(), "0".into()),
            ("content-length".into(), body.len().to_string()),
        ];
        if status == 206 {
            headers.push((
                "content-range".into(),
                format!("bytes {start}-{end}/{total}"),
            ));
        }
        (HttpResponseHead { status, headers }, body)
    }
}

impl HttpTransport for RouteVideoHttp {
    fn send<'a>(&'a self, req: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            if req.method == HttpMethod::Get {
                let (head, body) = self.serve_stream(req);
                return Ok(HttpResponse {
                    status: head.status,
                    headers: head.headers,
                    body,
                });
            }
            assert_eq!(req.method, HttpMethod::Post);
            let fields = unpack_cdn(&req.body)?;
            let seq = cdn_int(&fields, "seq");
            let start = cdn_int(&fields, "rangestart");
            let total = self.aes_ct.len() as u64;
            let end = cdn_int(&fields, "rangeend").min(total - 1);
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"1".to_vec());
            reply.insert("seq".into(), seq.to_string().into_bytes());
            reply.insert("retcode".into(), b"0".to_vec());
            reply.insert("rangestart".into(), start.to_string().into_bytes());
            reply.insert("rangeend".into(), end.to_string().into_bytes());
            reply.insert("totalsize".into(), total.to_string().into_bytes());
            reply.insert(
                "filedata".into(),
                self.aes_ct[start as usize..=end as usize].to_vec(),
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        })
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let (head, body) = self.serve_stream(req);
            sink.head(&head).await?;
            for chunk in body.chunks(16_384) {
                sink.chunk(chunk).await?;
            }
            Ok(head)
        })
    }
}

struct RouteVideoUpstream {
    http: Arc<RouteVideoHttp>,
}

impl wechat_core::upstream::Upstream for RouteVideoUpstream {
    fn kind(&self) -> wechat_core::upstream::UpstreamKind {
        wechat_core::upstream::UpstreamKind::Native
    }

    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        Some(ProtocolTransport::new(
            Arc::new(UnusedStreams),
            self.http.clone(),
            Arc::new(RouteClock),
        ))
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_cdn_config(
        &self,
        _state: &mut AccountState,
        _route: Option<LargeCdnRoute>,
    ) -> Result<CdnConfig> {
        Ok(CdnConfig {
            version: 1,
            uin: 1,
            auth_key: b"route-auth".to_vec(),
            client_version: 0x04010d1a,
            client_os_type: "linux".into(),
            server_ips: vec![Ipv4Addr::new(93, 184, 216, 34)],
            location: None,
            front_id: 0,
        })
    }

    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        checkpoint()?;
        Ok(ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=route-ch",
            "&token=t1",
            4242,
            Some(99 * 1024 * 1024),
        ))
    }
}

async fn send_req(
    app: &Router,
    method: &str,
    path: &str,
    auth: bool,
    extra_headers: &[(&str, &str)],
    json_body: Option<serde_json::Value>,
) -> (u16, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(path);
    if auth {
        builder = builder.header("authorization", format!("Bearer {OWNER}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let body = match json_body {
        Some(val) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&val).unwrap())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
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

fn hdr<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

async fn assert_full_range_matrix(app: &Router, path: &str, plain: &[u8], auth: bool) {
    let total = plain.len();
    let total_str = total.to_string();

    let (status, head_h, head_b) = send_req(app, "HEAD", path, auth, &[], None).await;
    assert_eq!(status, 200, "HEAD {path}");
    assert!(head_b.is_empty());
    assert_eq!(hdr(&head_h, "content-type"), Some("video/mp4"));
    assert_eq!(hdr(&head_h, "accept-ranges"), Some("bytes"));
    assert_eq!(hdr(&head_h, "content-length"), Some(total_str.as_str()));
    let etag = hdr(&head_h, "etag").unwrap().to_owned();

    let (status, rh, rb) = send_req(app, "HEAD", path, auth, &[("range", "bytes=0-1")], None).await;
    assert_eq!(status, 206, "ranged HEAD {path}");
    assert!(rb.is_empty());
    assert_eq!(
        hdr(&rh, "content-range"),
        Some(format!("bytes 0-1/{total}").as_str())
    );
    assert_eq!(hdr(&rh, "etag"), Some(etag.as_str()));

    let mid = total / 2;
    for (range_hdr, start, end) in [
        ("bytes=0-", 0usize, total - 1),
        ("bytes=0-1", 0, 1),
        ("bytes=8-39", 8, 39),
        (&format!("bytes={mid}-{}", mid + 99), mid, mid + 99),
        ("bytes=-27", total - 27, total - 1),
    ] {
        let (status, h, body) = send_req(
            app,
            "GET",
            path,
            auth,
            &[("range", range_hdr), ("if-range", etag.as_str())],
            None,
        )
        .await;
        assert_eq!(status, 206, "GET {path} {range_hdr}");
        assert_eq!(
            hdr(&h, "content-range"),
            Some(format!("bytes {start}-{end}/{total}").as_str())
        );
        assert_eq!(
            hdr(&h, "content-length"),
            Some((end - start + 1).to_string().as_str())
        );
        assert_eq!(hdr(&h, "etag"), Some(etag.as_str()));
        assert_eq!(body, plain[start..=end], "bytes {path} {range_hdr}");
    }

    // Mismatched If-Range falls back to 200 full body.
    let (status, h, body) = send_req(
        app,
        "GET",
        path,
        auth,
        &[("range", "bytes=0-1"), ("if-range", "\"stale-etag\"")],
        None,
    )
    .await;
    assert_eq!(status, 200, "mismatched If-Range {path}");
    assert_eq!(hdr(&h, "etag"), Some(etag.as_str()));
    assert_eq!(body, plain);

    // If-None-Match -> 304, out-of-bounds -> 416.
    let (status, _, body) = send_req(
        app,
        "GET",
        path,
        auth,
        &[("if-none-match", etag.as_str())],
        None,
    )
    .await;
    assert_eq!(status, 304, "304 {path}");
    assert!(body.is_empty());

    let oob = format!("bytes={total}-");
    let (status, h, _) = send_req(app, "GET", path, auth, &[("range", oob.as_str())], None).await;
    assert_eq!(status, 416, "416 {path}");
    assert_eq!(
        hdr(&h, "content-range"),
        Some(format!("bytes */{total}").as_str())
    );
}

fn insert_message(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    server_id: &str,
    local_type: i64,
    xml: &str,
) -> String {
    let sort_seq = 1_790_000_000_000 + server_id.parse::<i64>().unwrap();
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", local_type),
        ("sort_seq", sort_seq),
        ("create_time", 1_790_000_000),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 1),
        ("origin_source", 0),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert("message_content".into(), SqlValue::Text(xml.into()));
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: format!("api-video-route-{server_id}"),
    };
    let applied = wechat_profile::apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: "wxid_peer".into(),
            sender: "wxid_peer".into(),
            from: "wxid_peer".into(),
            to: "profile".into(),
            server_message_id: server_id.into(),
            fields,
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
    wechat_core::message_id(&applied.source_id).unwrap()
}

struct RouteVideoFixture {
    _temp: tempfile::TempDir,
    app: Router,
    reg_msg: String,
    ch_msg: String,
    tid: u64,
    aes_plain: Vec<u8>,
    sns_plain: Vec<u8>,
}

fn setup_route_video_fixture() -> RouteVideoFixture {
    let (aes_plain, aes_ct) = nonfaststart_aes_fixture();
    let sns_plain = nonfaststart_sns_mp4(200 * 1024);
    let mut channels_ct = sns_plain.clone();
    apply_channels_prefix(&mut channels_ct, 0, &channels_prefix_keystream(4242));

    let http = Arc::new(RouteVideoHttp {
        aes_ct,
        sns_plain: sns_plain.clone(),
        channels_ct,
    });
    let upstream = Arc::new(RouteVideoUpstream { http });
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

    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "api-video-route-fixture".into(),
    };
    let reg_msg = insert_message(
        &location,
        &keys,
        "8001",
        43,
        &format!(
            "<msg><videomsg cdnvideourl=\"chat-reg-1\" aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\"/></msg>",
            aes_plain.len()
        ),
    );
    let ch_msg = insert_message(
        &location,
        &keys,
        "8002",
        (51i64 << 32) | 49,
        concat!(
            "<msg><appmsg><type>51</type><title>Chat Clip</title><finderFeed>",
            "<objectId>9000000000000000301</objectId>",
            "<objectNonceId>6666666666_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>Chat Clip</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<videoPlayDuration>45</videoPlayDuration></media></mediaList>",
            "</finderFeed></appmsg></msg>",
        ),
    );
    let fav_xml = format!(
        "<favitem type=\"4\"><title>Fav Regular Video</title><datalist count=\"1\">\
         <dataitem datatype=\"4\" dataid=\"fav-reg-1\"><datafmt>mp4</datafmt>\
         <cdn_dataurl>fav-cdn-1</cdn_dataurl><cdn_datakey>{NIST_AES128_KEY_HEX}</cdn_datakey>\
         <fullsize>{}</fullsize></dataitem></datalist></favitem>",
        aes_plain.len()
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[FavoriteItemChange {
            id: 71,
            item_type: 4,
            flag: 0,
            update_time: 1_790_000_020,
            update_seq: 71,
        }],
        &[71],
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[FavoriteDetail {
            id: 71,
            flag: 0,
            update_time: 1_790_000_020,
            update_seq: 71,
            edit_count: 1,
            xml: fav_xml,
        }],
        &options,
    )
    .unwrap();

    let tid = BIG + 950;
    let sns_xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><contentStyle>15</contentStyle>",
        "<mediaList><media><id>m_api_1</id><type>6</type>",
        "<url type=\"1\" key=\"0\" enc_idx=\"0\">https://sns.video.qq.com/102/20202/snsvideodownload?filekey=api1</url>",
        "<thumb type=\"1\">https://sns.video.qq.com/thumb.jpg</thumb>",
        "<enc key=\"1\">1</enc>",
        "</media></mediaList></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &MomentObject {
            id: tid,
            create_time: 1_790_000_030,
            object_desc: sns_xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &MomentTimeline::Feed,
        0,
        &[row],
        &options,
    )
    .unwrap();

    RouteVideoFixture {
        _temp: temp,
        app: router(core, OWNER),
        reg_msg,
        ch_msg,
        tid,
        aes_plain,
        sns_plain,
    }
}

async fn discover_video_asset_id(app: &Router, uri: &str) -> String {
    let (status, _, body) = send_req(app, "GET", uri, true, &[], None).await;
    assert_eq!(status, 200, "discover {uri}");
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "video")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_three_surfaces_stream_channels_and_regular_videos_with_tickets_and_206_matrix() {
    let f = setup_route_video_fixture();
    let reg_video_id = discover_video_asset_id(
        &f.app,
        &format!("/v1/accounts/one/messages/{}/media", f.reg_msg),
    )
    .await;
    let ch_video_id = discover_video_asset_id(
        &f.app,
        &format!("/v1/accounts/one/messages/{}/media", f.ch_msg),
    )
    .await;
    let fav_video_id = discover_video_asset_id(
        &f.app,
        "/v1/accounts/one/favorites/71/items/fav-reg-1/media",
    )
    .await;

    // Exercise bearer-auth Range matrix across Chat regular, Chat Channels, Favorites regular, and Moments regular.
    assert_full_range_matrix(
        &f.app,
        &format!("/v1/accounts/one/media/{reg_video_id}/content"),
        &f.aes_plain,
        true,
    )
    .await;
    assert_full_range_matrix(
        &f.app,
        &format!("/v1/accounts/one/media/{ch_video_id}/content"),
        &f.sns_plain,
        true,
    )
    .await;
    assert_full_range_matrix(
        &f.app,
        &format!("/v1/accounts/one/media/{fav_video_id}/content"),
        &f.aes_plain,
        true,
    )
    .await;
    assert_full_range_matrix(
        &f.app,
        &format!(
            "/v1/accounts/one/moments/{}/media/0/content?variant=full",
            f.tid
        ),
        &f.sns_plain,
        true,
    )
    .await;

    // Mint media ticket for uncached Chat Channels video and verify ticketed playback + ?download=1 without Bearer auth.
    let (ts, _, tb) = send_req(
        &f.app,
        "POST",
        "/v1/accounts/one/media-tickets",
        true,
        &[],
        Some(serde_json::json!({
            "kind": "asset",
            "assetId": ch_video_id,
            "representation": "original"
        })),
    )
    .await;
    assert_eq!(ts, 200);
    let ticket: serde_json::Value = serde_json::from_slice(&tb).unwrap();
    let ticket_url = ticket["url"].as_str().unwrap();
    assert_full_range_matrix(&f.app, ticket_url, &f.sns_plain, false).await;

    let download_url = format!("{ticket_url}&download=1&filename=chat-clip.mp4");
    let (ds, dh, db) = send_req(&f.app, "GET", &download_url, false, &[], None).await;
    assert_eq!(ds, 200);
    assert!(hdr(&dh, "content-disposition")
        .unwrap()
        .contains("attachment"));
    assert_eq!(db, f.sns_plain);
}
