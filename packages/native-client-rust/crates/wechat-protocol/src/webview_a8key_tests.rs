use super::*;

fn reply(parts: &[Vec<u8>]) -> Vec<u8> {
    let base = p::message(&[p::uint(1, 0)]).unwrap();
    let mut all = vec![p::bytes(1, &base)];
    all.extend_from_slice(parts);
    p::message(&all).unwrap()
}

#[test]
fn routes_follow_the_desktop_client() {
    let r = |u: &str, op| select_route(u, op).unwrap();
    assert_eq!(r("https://mp.weixin.qq.com/s/abc", 2), A8KeyRoute::Mp);
    assert_eq!(r("https://open.weixin.qq.com/x", 2), A8KeyRoute::Mp);
    assert_eq!(
        r("https://pay.example.com/wechat_pay/1", 2),
        A8KeyRoute::Pay
    );
    assert_eq!(r("https://news.qq.com/a", 2), A8KeyRoute::WeChat);
    assert_eq!(r("https://qq.com/", 2), A8KeyRoute::WeChat);
    assert_eq!(r("https://example.com/", 2), A8KeyRoute::ThirdParty);
    assert_eq!(r("https://example.com/", 5), A8KeyRoute::Minor);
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

#[test]
fn request_carries_the_verified_fields() {
    let mut req = WebA8KeyRequest::new("https://mp.weixin.qq.com/s/abc", 2, 1);
    req.friend_username = Some("1234@chatroom".into());
    req.referer = Some("https://mp.weixin.qq.com/".into());
    req.cookie = Some(vec![1, 2, 3]);
    req.request_id = 77;
    let base = p::message(&[p::uint(2, 9)]).unwrap();
    let (route, body) = encode_fields(&base, &req).unwrap();
    assert_eq!(route, A8KeyRoute::Mp);
    let f = p::decode(&body).unwrap();
    assert_eq!(p::scalar(&f, 2).unwrap(), 2);
    let url = p::decode(p::data(&f, 7).unwrap()).unwrap();
    assert_eq!(p::data(&url, 1).unwrap(), b"https://mp.weixin.qq.com/s/abc");
    assert_eq!(p::data(&f, 8).unwrap(), b"1234@chatroom");
    assert_eq!(p::scalar(&f, 10).unwrap(), 2);
    assert_eq!(p::scalar(&f, 14).unwrap(), 100);
    assert_eq!(p::scalar(&f, 16).unwrap(), 1);
    assert_eq!(p::data(&f, 17).unwrap(), b"WIFI");
    assert_eq!(p::scalar(&f, 20).unwrap(), 77);
    assert_eq!(
        p::unbuffer(p::data(&f, 23).unwrap()).unwrap(),
        vec![1, 2, 3]
    );
    assert_eq!(p::data(&f, 26).unwrap(), b"https://mp.weixin.qq.com/");
    assert_eq!(p::data(&f, 39).unwrap(), b"zh_CN");
    assert!(p::optional(&f, 11).unwrap().is_none());
}

#[test]
fn response_is_decoded_with_headers_and_cookie() {
    let header = |k: &str, v: &str| {
        p::bytes(
            25,
            &p::message(&[p::bytes(1, k.as_bytes()), p::bytes(2, v.as_bytes())]).unwrap(),
        )
    };
    let input = reply(&[
        p::bytes(2, b"https://mp.weixin.qq.com/s/abc?pass_ticket=x"),
        p::bytes(3, b"key"),
        p::uint(4, 7),
        p::bytes(5, "标题".as_bytes()),
        header("x-wechat-uin", "123"),
        header("x-wechat-key", "abc"),
        p::bytes(28, &p::buffer(&[9, 8])),
    ]);
    let out = decode_get_a8key_response(
        &input,
        "https://mp.weixin.qq.com/s/abc",
        A8KeyRoute::Mp,
        "wxid_test",
        0x28000000,
        "ios",
        "zh_CN",
    )
    .unwrap();
    assert_eq!(
        out.resolved_url,
        "https://mp.weixin.qq.com/s/abc?pass_ticket=x"
    );
    assert_eq!(out.action_code, 7);
    assert_eq!(out.title.as_deref(), Some("标题"));
    assert_eq!(out.http_headers.len(), 2);
    assert_eq!(out.http_headers[0].name, "x-wechat-uin");
    assert_eq!(out.cookie_base64.as_deref(), Some("CQg="));
    assert!(out.authenticated);
    assert_eq!(out.cgi_name, "mp-geta8key");
    assert!(!format!("{out:?}").contains("pass_ticket"));
}

#[test]
fn http_wechat_pages_are_upgraded_to_https() {
    let input = reply(&[p::bytes(2, b"http://mp.weixin.qq.com/s/abc?pass_ticket=x")]);
    let out = decode_get_a8key_response(
        &input,
        "https://mp.weixin.qq.com/s/abc",
        A8KeyRoute::Mp,
        "u",
        1,
        "ios",
        "zh_CN",
    )
    .unwrap();
    assert_eq!(
        out.resolved_url,
        "https://mp.weixin.qq.com/s/abc?pass_ticket=x"
    );
    assert_eq!(
        upgrade_wechat_scheme("http://example.com/a".into()),
        "http://example.com/a"
    );
}

#[test]
fn empty_reply_falls_back_and_is_not_authenticated() {
    let out = decode_get_a8key_response(
        &reply(&[]),
        "https://example.com/",
        A8KeyRoute::ThirdParty,
        "wxid_test",
        1,
        "linux",
        "",
    )
    .unwrap();
    assert_eq!(out.resolved_url, "https://example.com/");
    assert!(!out.authenticated);
}

#[test]
fn rejection_and_bad_replies_fail() {
    let base = p::message(&[p::uint(1, (-3i32) as u32 as u64)]).unwrap();
    let rejected = p::message(&[p::bytes(1, &base)]).unwrap();
    let err = decode_get_a8key_response(
        &rejected,
        "https://a.invalid/",
        A8KeyRoute::WeChat,
        "u",
        1,
        "ios",
        "zh_CN",
    )
    .unwrap_err();
    let rejected = err.downcast_ref::<ServiceRejected>().unwrap();
    assert_eq!(rejected.service, Service::WebView);
    assert_eq!(rejected.code, -3);
    let bad_url = reply(&[p::bytes(2, b"javascript:alert(1)")]);
    assert!(decode_get_a8key_response(
        &bad_url,
        "https://a.invalid/",
        A8KeyRoute::WeChat,
        "u",
        1,
        "ios",
        "zh_CN"
    )
    .is_err());
    let bad_header = reply(&[p::bytes(
        25,
        &p::message(&[p::bytes(1, b"x"), p::bytes(2, b"a\r\nb")]).unwrap(),
    )]);
    assert!(decode_get_a8key_response(
        &bad_header,
        "https://a.invalid/",
        A8KeyRoute::WeChat,
        "u",
        1,
        "ios",
        "zh_CN"
    )
    .is_err());
}

#[test]
fn user_agents_name_the_platform() {
    let ios = webview_user_agent("ios", (-227271398i32) as u32, "zh_CN");
    assert!(ios.contains("iPhone") && ios.contains("UnifiedPCMac Wechat(0xF2741D1A)"));
    assert_eq!(((-227271398i32) as u32), 0xF2741D1A);
    let mac = webview_user_agent("macos", 0x2800_0000, "en_US");
    assert!(mac.contains("UnifiedPCMac Wechat(0x28000000)") && mac.ends_with("Language/en_US"));
    let win = webview_user_agent("windows", 0x2800_0000, "zh_CN");
    assert!(win.contains("WindowsWechat(0x28000000)") && win.contains("UnifiedPCWindows"));
    let linux = webview_user_agent("linux", 255, "bad lang!");
    assert!(linux.contains("X11") && linux.contains("Wechat(0x000000FF)"));
    assert!(linux.ends_with("Language/zh_CN"));
}
