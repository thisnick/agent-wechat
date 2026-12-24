//! Tests for contact descriptions and remark images. The expected request and
//! reply bytes are written out by hand from the field layout, not produced by
//! our encoder; all values are made up.
use super::*;
use crate::is_session_rejected;
use crate::transport::{HttpResponse, TransportError, TransportFuture};
use std::sync::Mutex;

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "D".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "self".into(),
        cookie: vec![],
        session_key: vec![6; 16],
        request_key: vec![7; 24],
        response_key: vec![8; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

/// The request's field 1 for `state()`: `{1: "\0", 2: 42, 3: device ID,
/// 4: -227271398, 5: "D", 6: 0}`.
const BASE: &str =
    "0a27 0a0100 102a 1a10 30313233343536373839616263646566 209abad093ffffffffff01 2a0144 3000";

fn bytes(text: &str) -> Vec<u8> {
    hex::decode(text.replace(char::is_whitespace, "")).unwrap()
}

#[test]
fn a_description_is_command_54_with_the_username_and_the_whole_text() {
    // {1: {1: 1, 2: {1: 54, 2: {1: 11, 2: {1: "peer", 2: "a\nb"}}}}}
    let rpc = contact_description_request("peer", "a\nb").unwrap();
    assert_eq!(
        (rpc.cgi, rpc.path.as_str()),
        (681, "/cgi-bin/micromsg-bin/oplog")
    );
    assert_eq!(
        rpc.body,
        bytes("0a17 0801 1213 0836 120f 080b 120b 0a04 70656572 1203 610a62")
    );
    // Clearing sends the text empty, not absent.
    assert_eq!(
        contact_description_request("peer", "").unwrap().body,
        bytes("0a14 0801 1210 0836 120c 0808 1208 0a04 70656572 1200")
    );
}

#[test]
fn descriptions_and_contacts_that_do_not_fit_are_refused() {
    for text in [" a", "a\n", "a\tb", "a\r\nb", "a\0"] {
        assert!(
            contact_description_request("peer", text).is_err(),
            "{text:?}"
        );
    }
    let longest = "x".repeat(MAX_CONTACT_DESCRIPTION_BYTES);
    assert!(contact_description_request("peer", &longest).is_ok());
    assert!(contact_description_request("peer", &format!("{longest}x")).is_err());
    for username in ["room@chatroom", "a@openim", ""] {
        assert!(contact_description_request(username, "a").is_err());
        assert!(delete_contact_remark_image_request(&state(), username).is_err());
        assert!(contact_remark_image_piece_request(&state(), username, "c1", b"a", 0).is_err());
    }
}

#[test]
fn an_image_is_sent_in_pieces_that_name_their_place() {
    let whole = contact_remark_image_piece_request(&state(), "peer", "c1", b"abcde", 0).unwrap();
    assert_eq!(
        (whole.cgi, whole.path.as_str()),
        (575, "/cgi-bin/micromsg-bin/uploadcardimg")
    );
    // 2: client ID, 3: total, 4: start, 5: length, 6: {1: length, 2: bytes},
    // 7: username.
    assert_eq!(
        whole.body,
        bytes(&format!(
            "{BASE} 1202 6331 1805 2000 2805 3209 0805 1205 6162636465 3a04 70656572"
        ))
    );
    let image = vec![b'x'; CONTACT_REMARK_IMAGE_PIECE_BYTES + 2];
    let last = contact_remark_image_piece_request(
        &state(),
        "peer",
        "c1",
        &image,
        CONTACT_REMARK_IMAGE_PIECE_BYTES,
    )
    .unwrap();
    // Total 61442 and start 61440 as varints.
    assert_eq!(
        last.body,
        bytes(&format!(
            "{BASE} 1202 6331 1882e003 2080e003 2802 3206 0802 1202 7878 3a04 70656572"
        ))
    );
    assert!(
        contact_remark_image_piece_request(&state(), "peer", "c1", b"abcde", 5).is_err(),
        "nothing is left to send"
    );
}

#[test]
fn upload_and_delete_replies_are_read() {
    // {1: {1: 0}, 2: 5, 3: 5, 4: "c1", 5: "http://a/b"}
    let done = decode_contact_remark_image_piece(&bytes(
        "0a02 0800 1005 1805 2202 6331 2a0a 687474703a2f2f612f62",
    ))
    .unwrap();
    assert_eq!(done.start_pos, 5);
    assert_eq!(done.url.as_deref(), Some("http://a/b"));
    // An intermediate piece's reply, with no address.
    let more = decode_contact_remark_image_piece(&bytes("0a02 0800 2a00")).unwrap();
    assert_eq!((more.start_pos, more.url), (0, None));

    let rpc = delete_contact_remark_image_request(&state(), "peer").unwrap();
    assert_eq!(
        (rpc.cgi, rpc.path.as_str()),
        (576, "/cgi-bin/micromsg-bin/deletecardimg")
    );
    assert_eq!(rpc.body, bytes(&format!("{BASE} 1204 70656572")));
    decode_contact_remark_image_delete(&bytes("0a02 0800")).unwrap();

    // {1: {1: -13}}: the session is no longer accepted.
    let refused = bytes("0a0b 08f3ffffffffffffffff01");
    for error in [
        decode_contact_remark_image_piece(&refused).unwrap_err(),
        decode_contact_remark_image_delete(&refused).unwrap_err(),
    ] {
        assert!(is_session_rejected(&error));
    }
}

/// Answers each request by host and records the addresses asked for.
struct Hosts {
    mismatched: &'static [&'static str],
    status: u16,
    body: Vec<u8>,
    seen: Mutex<Vec<String>>,
}

impl HttpTransport for Hosts {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.seen.lock().unwrap().push(request.url.to_string());
        let host = request.url.host_str().unwrap().to_owned();
        let reply = if self.mismatched.contains(&host.as_str()) {
            Err(anyhow::Error::from(TransportError::Disconnected).context(
                CertificateNameMismatch {
                    host,
                    presented: vec!["*.example.com".into()],
                },
            ))
        } else {
            Ok(HttpResponse {
                status: self.status,
                headers: vec![],
                body: self.body.clone(),
            })
        };
        Box::pin(async move { reply })
    }
}

fn hosts(mismatched: &'static [&'static str]) -> Hosts {
    Hosts {
        mismatched,
        status: 200,
        // A 1x1 PNG.
        body: bytes(
            "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489
             0000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082",
        ),
        seen: Mutex::default(),
    }
}

#[tokio::test]
async fn an_image_is_only_fetched_over_verified_https() {
    let address = "http://snsvideo.c2c.wechat.com/a/b?token=synthetic&idx=1";
    let named = "https://snsvideo.c2c.wechat.com/a/b?token=synthetic&idx=1";
    let verified = "https://snsvideo.hk.wechat.com/a/b?token=synthetic&idx=1";

    // The named host's certificate is for other names: the same path is asked
    // for on the host that has a valid one.
    let http = hosts(&["snsvideo.c2c.wechat.com"]);
    let image = download_contact_remark_image_async(address, &http)
        .await
        .unwrap();
    assert_eq!(image, http.body);
    assert_eq!(*http.seen.lock().unwrap(), [named, verified]);

    // Once the named host verifies, nothing else is asked.
    let http = hosts(&[]);
    download_contact_remark_image_async(address, &http)
        .await
        .unwrap();
    assert_eq!(*http.seen.lock().unwrap(), [named]);

    // No host verifies: refused, never over plain HTTP.
    let http = hosts(&["snsvideo.c2c.wechat.com", "snsvideo.hk.wechat.com"]);
    let error = download_contact_remark_image_async(address, &http)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "contact_remark_image_unavailable");
    assert_eq!(*http.seen.lock().unwrap(), [named, verified]);

    // Another host's mismatch has no known replacement.
    let http = hosts(&["snsvideo.c2c.qq.com.cn"]);
    assert!(
        download_contact_remark_image_async("http://snsvideo.c2c.qq.com.cn/a", &http)
            .await
            .is_err()
    );
    assert_eq!(http.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_image_from_elsewhere_or_a_reply_that_is_no_image_is_refused() {
    for address in [
        "https://example.invalid/a",
        "http://127.0.0.1/a",
        "http://snsvideo.c2c.wechat.com:8080/a",
        "file:///etc/passwd",
        "",
    ] {
        let http = hosts(&[]);
        let error = download_contact_remark_image_async(address, &http)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "contact_remark_image_unavailable",
            "{address}"
        );
        assert!(http.seen.lock().unwrap().is_empty());
    }
    let address = "https://snsvideo.hk.wechat.com/a";
    for http in [
        Hosts {
            status: 404,
            ..hosts(&[])
        },
        Hosts {
            body: b"<html>".to_vec(),
            ..hosts(&[])
        },
    ] {
        let error = download_contact_remark_image_async(address, &http)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "contact_remark_image_unavailable");
    }
}
