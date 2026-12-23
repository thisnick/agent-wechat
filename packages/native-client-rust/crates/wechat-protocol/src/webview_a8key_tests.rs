use super::*;

const ARTICLE: &str = "https://mp.weixin.qq.com/s/a";

fn reply(parts: &[Vec<u8>]) -> Vec<u8> {
    let base = p::message(&[p::uint(1, 0)]).unwrap();
    let mut all = vec![p::bytes(1, &base)];
    all.extend_from_slice(parts);
    p::message(&all).unwrap()
}

#[test]
fn routes_follow_the_linux_client() {
    let r = |u: &str, reason| select_route(u, reason).unwrap();
    assert_eq!(r("https://mp.weixin.qq.com/s/abc", 2), A8KeyRoute::Mp);
    assert_eq!(r("https://open.weixin.qq.com/x", 2), A8KeyRoute::Mp);
    assert_eq!(r("https://MP.weixinbridge.com/x", 2), A8KeyRoute::Mp);
    // The Official Account hosts match by exact name, and win over a pay fragment.
    assert_eq!(r("https://a.mp.weixin.qq.com/s", 2), A8KeyRoute::WeChat);
    assert_eq!(
        r("https://mp.weixin.qq.com/s#wechat_pay", 2),
        A8KeyRoute::Mp
    );
    // The pay rule reads the fragment only, and comes before the WeChat domains.
    assert_eq!(
        r("https://pay.example.com/a#wechat_pay", 2),
        A8KeyRoute::Pay
    );
    assert_eq!(r("https://wx.tenpay.com/a#wechat_pay", 2), A8KeyRoute::Pay);
    assert_eq!(
        r("https://pay.example.com/wechat_pay/1?wechat_pay=1", 2),
        A8KeyRoute::ThirdParty
    );
    assert_eq!(r("https://news.qq.com/a", 2), A8KeyRoute::WeChat);
    assert_eq!(r("https://qq.com/", 2), A8KeyRoute::WeChat);
    assert_eq!(r("https://url.cn/x", 2), A8KeyRoute::WeChat);
    assert_eq!(r("https://notqq.com/", 2), A8KeyRoute::ThirdParty);
    assert_eq!(r("https://example.com/", 2), A8KeyRoute::ThirdParty);
    assert_eq!(r("https://example.com/", REASON_MINOR), A8KeyRoute::Minor);
    assert_eq!(
        [812, 238, 835, 233, 226],
        [
            A8KeyRoute::Minor,
            A8KeyRoute::Mp,
            A8KeyRoute::Pay,
            A8KeyRoute::WeChat,
            A8KeyRoute::ThirdParty
        ]
        .map(A8KeyRoute::cgi_id)
    );
    assert_eq!(
        A8KeyRoute::ThirdParty.path(),
        "/cgi-bin/micromsg-bin/3rd-geta8key"
    );
    assert_eq!(A8KeyRoute::Mp.path(), "/cgi-bin/micromsg-bin/mp-geta8key");
}

#[test]
fn invalid_addresses_are_rejected() {
    for bad in [
        "",
        "javascript:alert(1)",
        "file:///etc/hosts",
        "ftp://a.invalid/",
        "https://",
        "https://a.invalid/\nx",
    ] {
        assert!(select_route(bad, 2).is_err(), "{bad}");
    }
    assert!(select_route(&format!("https://a.invalid/{}", "x".repeat(9000)), 2).is_err());
}

/// The expected bytes are written out by hand from the protobuf wire format (tag, then
/// varint or length and bytes) for the field list of the official client's request, which a
/// live `mp-geta8key` request was also accepted with; this crate's encoder did not produce
/// them.
#[test]
fn a_chat_request_encodes_the_accepted_field_list() {
    let request = WebA8KeyRequest::from_chat(ARTICLE);
    assert_eq!((request.scene, request.reason), (SCENE_CHAT, REASON_OPEN));
    // A stand-in base request: field 2, varint 9.
    let (route, body) = encode_fields(&[0x10, 0x09], &request, 7).unwrap();
    assert_eq!(route, A8KeyRoute::Mp);
    let mut expected = vec![
        0x0a, 0x02, 0x10, 0x09, // 1: base request
        0x10, 0x02, // 2: operation code 2
        0x3a, 0x1e, 0x0a, 0x1c, // 7: { 1: address }, 30 and 28 bytes
    ];
    expected.extend_from_slice(ARTICLE.as_bytes());
    expected.extend_from_slice(&[
        0x50, 0x01, // 10: scene 1
        0x70, 0x00, // 14: reason 0
        0x80, 0x01, 0x00, // 16: 0
        0x90, 0x01, 0x00, // 18: 0
        0x98, 0x01, 0x00, // 19: 0
        0xa0, 0x01, 0x07, // 20: account number
        0x88, 0x02, 0x00, // 33: 0
        0x90, 0x02, 0x00, // 34: 0
        0xba, 0x02, 0x05, b'z', b'h', b'_', b'C', b'N', // 39
    ]);
    assert_eq!(body, expected);
    assert!(!format!("{request:?}").contains("mp.weixin"));
}

#[test]
fn moments_and_favorites_constructors_set_their_scenes() {
    let moments = WebA8KeyRequest::from_moments(ARTICLE);
    assert_eq!(
        (
            moments.url.as_str(),
            moments.scene,
            moments.reason,
            moments.language.as_str(),
        ),
        (ARTICLE, SCENE_MOMENTS, REASON_OPEN, "zh_CN")
    );
    let (route, body) = encode_fields(&[], &moments, 1).unwrap();
    assert_eq!(route, A8KeyRoute::Mp);
    assert_eq!(
        p::scalar(&p::decode(&body).unwrap(), 10).unwrap(),
        u64::from(SCENE_MOMENTS)
    );

    let favorites = WebA8KeyRequest::from_favorites(ARTICLE);
    assert_eq!(
        (
            favorites.url.as_str(),
            favorites.scene,
            favorites.reason,
            favorites.language.as_str(),
        ),
        (ARTICLE, SCENE_FAVORITES, REASON_OPEN, "zh_CN")
    );
    let (route, body) = encode_fields(&[], &favorites, 1).unwrap();
    assert_eq!(route, A8KeyRoute::Mp);
    assert_eq!(
        p::scalar(&p::decode(&body).unwrap(), 10).unwrap(),
        u64::from(SCENE_FAVORITES)
    );
}

#[test]
fn an_unusable_language_falls_back() {
    let mut request = WebA8KeyRequest::from_chat(ARTICLE);
    request.language = "bad lang!".into();
    let (_, body) = encode_fields(&[], &request, 1).unwrap();
    assert_eq!(p::data(&p::decode(&body).unwrap(), 39).unwrap(), b"zh_CN");
}

/// The reply bytes are written out by hand from the protobuf wire format in the layout a
/// live reply had (address, action code, share address, one header); this crate's encoder
/// did not produce them.
#[test]
fn a_reply_is_decoded_and_never_printed() {
    let mut input = vec![
        0x0a, 0x02, 0x08, 0x00, // 1: base response, code 0
        0x12, 0x22, // 2: address, 34 bytes
    ];
    input.extend_from_slice(b"https://mp.weixin.qq.com/s/a?key=k");
    input.extend_from_slice(&[0x20, 0x07]); // 4: action code 7
    input.extend_from_slice(&[0x7a, 0x1c]); // 15: share address, 28 bytes
    input.extend_from_slice(ARTICLE.as_bytes());
    input.extend_from_slice(&[0xca, 0x01, 0x0e, 0x0a, 0x09]); // 25: { 1: name, 2: value }
    input.extend_from_slice(b"exportkey");
    input.extend_from_slice(&[0x12, 0x01, b'v']);
    let out = decode_get_a8key_response(&input, A8KeyRoute::Mp).unwrap();
    assert_eq!(
        out.full_url.as_deref(),
        Some("https://mp.weixin.qq.com/s/a?key=k")
    );
    assert_eq!(out.action_code, 7);
    assert_eq!(out.share_url.as_deref(), Some(ARTICLE));
    let header = WebHttpHeader {
        name: "exportkey".into(),
        value: "v".into(),
    };
    assert!(out.http_headers == [header]);
    let printed = format!("{out:?}");
    assert!(!printed.contains("key=k") && !printed.contains("exportkey"));
}

#[test]
fn http_wechat_pages_are_upgraded_to_https() {
    let input = reply(&[p::bytes(2, b"http://mp.weixin.qq.com/s/abc?pass_ticket=x")]);
    let out = decode_get_a8key_response(&input, A8KeyRoute::Mp).unwrap();
    assert_eq!(
        out.full_url.as_deref(),
        Some("https://mp.weixin.qq.com/s/abc?pass_ticket=x")
    );
    assert_eq!(
        upgrade_wechat_scheme("http://example.com/a".into()),
        "http://example.com/a"
    );
    // An address with text outside ASCII near the compared prefix is left alone.
    for other in [
        "https://example.com/\u{4e2d}\u{6587}",
        "https://mp.weixin.qq.com/\u{4e2d}",
        "http://mp.weixin.qq.co\u{4e2d}",
    ] {
        let reply = reply(&[p::bytes(2, other.as_bytes())]);
        let out = decode_get_a8key_response(&reply, A8KeyRoute::ThirdParty).unwrap();
        assert_eq!(out.full_url.as_deref(), Some(other));
    }
}

#[test]
fn an_empty_reply_names_no_address() {
    let out = decode_get_a8key_response(&reply(&[]), A8KeyRoute::ThirdParty).unwrap();
    assert_eq!(out.full_url, None);
    assert!(out.http_headers.is_empty());
    assert_eq!(out.action_code, 0);
}

#[test]
fn rejection_and_bad_replies_fail() {
    let base = p::message(&[p::uint(1, (-3i32) as u32 as u64)]).unwrap();
    let rejected = p::message(&[p::bytes(1, &base)]).unwrap();
    let err = decode_get_a8key_response(&rejected, A8KeyRoute::WeChat).unwrap_err();
    let rejected = err.downcast_ref::<ServiceRejected>().unwrap();
    assert_eq!(rejected.service, Service::WebView);
    assert_eq!(rejected.code, -3);
    let header = |name: &[u8], value: &[u8]| {
        reply(&[p::bytes(
            25,
            &p::message(&[p::bytes(1, name), p::bytes(2, value)]).unwrap(),
        )])
    };
    for bad in [
        reply(&[p::bytes(2, b"javascript:alert(1)")]),
        header(b"x", b"a\r\nb"),
        header(b"x y", b"a"),
        header(b"x:", b"a"),
    ] {
        let error = decode_get_a8key_response(&bad, A8KeyRoute::WeChat).unwrap_err();
        assert!(error.is::<WebReplyInvalid>());
    }
    let error = decode_get_a8key_response(&[0xff], A8KeyRoute::WeChat).unwrap_err();
    assert!(error.is::<WebReplyInvalid>());
}

/// The expected string is the Linux 4.1.13.26 web view's own, for its client version.
#[test]
fn the_user_agent_is_the_linux_web_views() {
    assert_eq!(
        webview_user_agent(0xf274_1d1a),
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/144.0.7559.236 Safari/537.36 NetType/WIFI \
         MicroMessenger/7.0.20.1781(0x6700143B) WindowsWechat(0x63090a13) \
         UnifiedPCLinuxWechat(0xf2741d1a) XWEB/25806"
    );
}

#[test]
fn weixin110_block_url_matches_only_expected_hosts() {
    for url in [
        "https://weixin110.qq.com/cgi-bin/mmspamsupport-bin/newredirectconfirmcgi",
        "https://sub.weixin110.qq.com/warn",
        "http://WEIXIN110.QQ.COM/check",
        "https://weixin110.wechat.com/block",
        "https://WEIXIN110.WECHAT.COM/",
    ] {
        assert!(is_weixin110_block_url(url), "expected match for {url}");
    }
    for url in [
        "",
        "not-a-url",
        "https://notweixin110.qq.com/",
        "https://weixin110.qq.com.evil.test/",
        "https://sub.weixin110.wechat.com/",
        "https://mp.weixin.qq.com/s/article",
        "https://example.test/?next=https://weixin110.qq.com/",
    ] {
        assert!(!is_weixin110_block_url(url), "unexpected match for {url}");
    }
}
