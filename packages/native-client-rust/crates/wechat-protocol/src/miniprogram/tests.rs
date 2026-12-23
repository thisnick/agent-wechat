use super::*;
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::{AccountState, AuthSnapshot, DeviceProfile};
use aes::cipher::{block_padding::NoPadding, BlockEncryptMut, KeyIvInit};

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "wxid_example".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn base_ok() -> Vec<u8> {
    p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap()
}

fn base_err(code: i32) -> Vec<u8> {
    p::message(&[p::int32(1, code), p::bytes(2, b"")]).unwrap()
}

fn jsapi_base(code: i32, msg: &str) -> Vec<u8> {
    p::message(&[p::int32(1, code), p::bytes(2, msg.as_bytes())]).unwrap()
}

#[test]
fn sha1_hmac_and_pbkdf2_rfc6070_vectors() {
    assert_eq!(
        hex::encode(sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        hex::encode(hmac_sha1(b"Jefe", b"what do ya want for nothing?")),
        "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
    );

    let mut dk = [0u8; 20];
    pbkdf2_hmac_sha1(b"password", b"salt", 1, &mut dk).unwrap();
    assert_eq!(hex::encode(dk), "0c60c80f961f0e71f3a9b524af6012062fe037a6");

    pbkdf2_hmac_sha1(b"password", b"salt", 2, &mut dk).unwrap();
    assert_eq!(hex::encode(dk), "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957");

    pbkdf2_hmac_sha1(b"password", b"salt", 4096, &mut dk).unwrap();
    assert_eq!(hex::encode(dk), "4b007901b765489abead49d926f721d065a429c1");
}

#[test]
fn wxapkg_build_unpack_and_v1mmwx_decrypt_roundtrip() {
    let cfg = br#"{"entryPagePath":"pages/home/index.html","pages":["pages/home/index"],"tabBar":{"list":[{"pagePath":"pages/home/index","text":"Home"}]}}"#;
    let padding = vec![b'a'; 1200];
    let plain = MiniProgramPackage::build_plain_wxapkg(&[
        ("/app-config.json", cfg),
        ("pages/home/index.js", &padding),
    ])
    .unwrap();
    assert_eq!(plain[0], 0xBE);

    let app_id = "wx1234567890abcdef";
    let mut key = [0u8; 32];
    pbkdf2_hmac_sha1(app_id.as_bytes(), b"saltiest", 1000, &mut key).unwrap();
    let mut head = plain[..1024].to_vec();
    let enc = Aes256CbcEnc::new_from_slices(&key, b"the iv: 16 bytes").unwrap();
    enc.encrypt_padded_mut::<NoPadding>(&mut head, 1024)
        .unwrap();
    let xor_key = app_id.as_bytes()[app_id.len() - 2];

    let mut wrapped = V1MMWX_MAGIC.to_vec();
    wrapped.extend_from_slice(&head);
    wrapped.extend(plain[1024..].iter().map(|b| b ^ xor_key));

    let decrypted = decrypt_wxapkg_if_needed(&wrapped, app_id).unwrap();
    assert_eq!(decrypted, plain);

    let pkg = MiniProgramPackage::from_raw_wxapkg(&wrapped, app_id).unwrap();
    assert_eq!(pkg.config.normalized_entry_page(), "pages/home/index");
    assert_eq!(
        pkg.get_file("pages/home/index.js"),
        Some(padding.as_slice())
    );
    assert_eq!(normalize_asset_path("./pages/a.js?v=1"), "/pages/a.js");
    assert_eq!(normalize_route("/pages/a.html#top"), "pages/a");
    assert_eq!(mime_type_for_path("/a.wxss"), "text/css; charset=utf-8");

    assert!(decrypt_wxapkg_if_needed(b"\x28\xB5\x2F\xFDrest", app_id).is_err());
    assert!(decrypt_wxapkg_if_needed(b"BADHDR", app_id).is_err());
}

#[test]
fn attr_launch_batch_shortlink_and_runtime_roundtrip() {
    let acc = state();
    let req = encode_wxa_attr_sync_request(&acc, Some("gh_demo@app"), Some("wx123"), 1001).unwrap();
    let fields = p::decode(&req).unwrap();
    assert!(p::optional_data(&fields, 1).unwrap().is_some());
    assert_eq!(
        p::optional_data(&fields, 2).unwrap(),
        Some(b"gh_demo@app".as_slice())
    );

    let update_app_id = p::message(&[p::bytes(1, b"AppID"), p::bytes(2, b"wx123")]).unwrap();
    let update_nick = p::message(&[p::bytes(1, b"NickName"), p::bytes(2, b"Demo App")]).unwrap();
    let attr_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, b"v1"),
        p::bytes(3, &update_app_id),
        p::bytes(3, &update_nick),
    ])
    .unwrap();
    let meta = decode_wxa_attr_sync_response(&attr_reply).unwrap();
    assert_eq!(meta.app_id, "wx123");
    assert_eq!(meta.nickname, "Demo App");

    let launch_req =
        encode_launch_wxa_app_request(&acc, "wx123", 0, 7, 1001, Some("pages/index")).unwrap();
    assert!(p::optional_data(&p::decode(&launch_req).unwrap(), 1)
        .unwrap()
        .is_some());
    let launch_action = p::message(&[p::uint(1, 1), p::bytes(2, b"https://example.test")]).unwrap();
    let launch_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &launch_action)]).unwrap();
    let launched = decode_launch_wxa_app_response(&launch_reply).unwrap();
    assert_eq!(launched.action_code, 1);
    assert_eq!(launched.open_url, "https://example.test");

    let batch_req = encode_batch_wxa_attr_sync_request(
        &acc,
        &[BatchWxaAttrSyncReqItem {
            username: Some("gh_demo@app".into()),
            app_id: Some("wx123".into()),
            last_attr_version: Some(vec![1, 2]),
        }],
    )
    .unwrap();
    assert!(p::optional_data(&p::decode(&batch_req).unwrap(), 2)
        .unwrap()
        .is_some());
    let batch_entry = p::message(&[
        p::bytes(1, b"gh_demo@app"),
        p::bytes(2, b"v2"),
        p::bytes(3, &update_app_id),
    ])
    .unwrap();
    let batch_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &batch_entry)]).unwrap();
    let metas = decode_batch_wxa_attr_sync_response(&batch_reply).unwrap();
    assert_eq!(metas.len(), 1);
    assert_eq!(metas[0].app_id, "wx123");

    let short_req = encode_check_short_link_request(&acc, "#mp://demo", 1001, 0).unwrap();
    assert!(p::optional_data(&p::decode(&short_req).unwrap(), 2)
        .unwrap()
        .is_some());
    let info = p::message(&[
        p::bytes(1, b"wx123"),
        p::bytes(2, b"pages/a"),
        p::uint(3, 5),
        p::uint(4, 0),
        p::bytes(5, b"ShortApp"),
    ])
    .unwrap();
    let short_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::bytes(3, &info),
    ])
    .unwrap();
    let short = decode_check_short_link_response(&short_reply).unwrap();
    assert_eq!(short.app_id, "wx123");
    assert_eq!(short.app_version, 5);

    let biz_req =
        encode_launch_business_wxaapp_request(&acc, "pay", "q=1", "wxref", "", 1).unwrap();
    assert!(p::optional_data(&p::decode(&biz_req).unwrap(), 2)
        .unwrap()
        .is_some());
    let biz_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, b"wxbiz"),
        p::bytes(3, b"pages/pay?q=1"),
        p::bytes(7, b"pages/pay"),
    ])
    .unwrap();
    let biz = decode_launch_business_wxaapp_response(&biz_reply).unwrap();
    assert_eq!(biz.app_id, "wxbiz");
    assert_eq!(biz.path, "pages/pay");

    let rt_req = encode_get_runtime_session_request(&acc, WXA_RUNTIME_APP_ID).unwrap();
    assert_eq!(
        p::optional_data(&p::decode(&rt_req).unwrap(), 2).unwrap(),
        Some(WXA_RUNTIME_APP_ID.as_bytes())
    );
    let rt_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, b"sess-123")]).unwrap();
    assert_eq!(
        decode_get_runtime_session_response(&rt_reply).unwrap(),
        "sess-123"
    );
}

#[test]
fn download_url_codecs_roundtrip() {
    let acc = state();
    let specs = vec![DownloadUrlReqSpec {
        app_id: "wx123".into(),
        username: Some("gh_demo@app".into()),
        module_name: Some("__APP__".into()),
        package_type: 0,
        version_type: 0,
        app_version: 12,
        need_latest_version: false,
        need_zstd: false,
        supported_encrypt_version: Some(1),
        include_uin: true,
    }];
    let req = encode_batch_get_download_url_requests(&acc, &specs, 1001).unwrap();
    let rf = p::decode(&req).unwrap();
    assert!(p::optional_data(&rf, 2).unwrap().is_some());

    let pkg = p::message(&[
        p::bytes(1, b"wx123"),
        p::bytes(3, b"__APP__"),
        p::uint(4, 0),
        p::uint(5, 0),
    ])
    .unwrap();
    let item = p::message(&[
        p::int32(1, 0),
        p::bytes(2, b"https://cdn.example.test/app.wxapkg"),
        p::bytes(3, b"0123456789abcdef"),
        p::uint(5, 12),
        p::bytes(20, &pkg),
    ])
    .unwrap();
    let reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &item)]).unwrap();
    let items = decode_batch_get_download_url_response(&reply).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].app_version, 12);
    assert_eq!(items[0].package_app_id, "wx123");

    let cdn_req = encode_get_wxa_cdn_download_url_request(
        &acc,
        &CdnDownloadUrlReqSpec {
            app_id: "wx123".into(),
            app_version: 12,
            version_md5: Some("deadbeef".into()),
            package_type: 0,
            module_name: None,
            scene: 1001,
        },
    )
    .unwrap();
    assert!(p::optional_data(&p::decode(&cdn_req).unwrap(), 3)
        .unwrap()
        .is_some());
    let cdn_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::int32(2, 0),
        p::bytes(3, b"https://cdn.example.test/pkg"),
        p::uint(4, 3600),
        p::bytes(8, b"https://cdn.example.test/pkg.zst"),
    ])
    .unwrap();
    let cdn = decode_get_wxa_cdn_download_url_response(&cdn_reply).unwrap();
    assert_eq!(cdn.lifespan, 3600);
    assert_eq!(cdn.zstd_url, "https://cdn.example.test/pkg.zst");
}

#[test]
fn auth_phone_session_and_preverify_roundtrip() {
    let acc = state();
    let scopes = vec!["scope.userInfo".to_string()];

    let _ = encode_js_login_request(&acc, "wx123", &scopes, 0, 1001).unwrap();
    let login_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::bytes(3, b"code-abc"),
        p::bytes(5, b"Demo"),
        p::bytes(7, b"openid-1"),
    ])
    .unwrap();
    let login = decode_js_login_response(&login_reply).unwrap();
    assert_eq!(login.code, "code-abc");
    assert_eq!(login.open_id, "openid-1");

    let _ = encode_js_authorize_request(&acc, "wx123", &scopes, 0, 1001).unwrap();
    let scope_msg = p::message(&[
        p::bytes(1, b"scope.userInfo"),
        p::bytes(2, b"Profile"),
        p::uint(3, 1),
    ])
    .unwrap();
    let auth_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::bytes(3, &scope_msg),
        p::bytes(4, b"Demo"),
    ])
    .unwrap();
    let auth = decode_js_authorize_response(&auth_reply).unwrap();
    assert_eq!(auth.scopes.len(), 1);
    assert_eq!(auth.scopes[0].state, 1);

    let _ = encode_js_authorize_confirm_request(&acc, "wx123", &scopes, 1, 0, 1001).unwrap();
    let confirm_reply =
        p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &jsapi_base(0, "ok"))]).unwrap();
    assert_eq!(
        decode_js_authorize_confirm_response(&confirm_reply).unwrap(),
        (0, "ok".into())
    );

    let _ = encode_wxa_get_auth_info_request(&acc, "wx123", Some("gh_demo@app")).unwrap();
    let info_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::bytes(3, &scope_msg),
    ])
    .unwrap();
    assert_eq!(
        decode_wxa_get_auth_info_response(&info_reply)
            .unwrap()
            .items
            .len(),
        1
    );

    let _ = encode_js_operate_wx_data_request(&acc, "wx123", b"{}", Some("scope.phone"), 0, 1001)
        .unwrap();
    let phone_req = encode_js_get_user_wx_phone_request(&acc, "wx123", b"{}").unwrap();
    let phone_fields = p::decode(&phone_req).unwrap();
    assert!(p::optional_data(&phone_fields, 4).unwrap().is_none());
    let op_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::bytes(3, br#"{"ok":true}"#),
        p::bytes(4, &scope_msg),
    ])
    .unwrap();
    let op = decode_js_operate_wx_data_response(&op_reply).unwrap();
    assert_eq!(op.data_utf8, r#"{"ok":true}"#);
    assert_eq!(op.scope, "scope.userInfo");

    let _ = encode_js_refresh_session_request(&acc, "wx123", 0, 1001).unwrap();
    let ref_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &jsapi_base(0, "")),
        p::uint(3, 7200),
    ])
    .unwrap();
    assert_eq!(
        decode_js_refresh_session_response(&ref_reply)
            .unwrap()
            .session_expire_in,
        7200
    );

    let _ =
        encode_jsapi_preverify_request(&acc, "wx123", "https://example.test", &["share".into()], 0)
            .unwrap();
    let pre_reply =
        p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &jsapi_base(0, ""))]).unwrap();
    assert!(
        decode_jsapi_preverify_response(&pre_reply)
            .unwrap()
            .verify_ok
    );

    assert_eq!(mask_mobile_number("13800138000"), "138****8000");
    assert_eq!(mask_mobile_number("12345678"), "12****78");
}

#[test]
fn usage_h5_transfer_search_and_rejection_roundtrip() {
    let acc = state();
    let _ = encode_get_wxa_usage_record_request(&acc, 10).unwrap();
    let old_item = p::message(&[
        p::bytes(1, b"gh_a@app"),
        p::uint(2, 100),
        p::uint(3, 0),
        p::uint(5, 0),
        p::bytes(6, b"wxaaa"),
        p::uint(7, 1),
    ])
    .unwrap();
    let new_item = p::message(&[
        p::bytes(1, b"gh_a@app"),
        p::uint(2, 200),
        p::uint(3, 0),
        p::uint(5, 1),
        p::bytes(6, b"wxaaa"),
        p::uint(7, 2),
    ])
    .unwrap();
    let usage_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(3, &new_item),
        p::bytes(4, &old_item),
        p::bytes(4, &new_item),
    ])
    .unwrap();
    let usage = decode_get_wxa_usage_record_response(&usage_reply).unwrap();
    assert_eq!(usage.starred.len(), 1);
    assert_eq!(usage.recent.len(), 1);
    assert_eq!(usage.recent[0].update_time, 200);
    assert!(usage.recent[0].is_star);

    let _ = encode_update_wxa_usage_record_request(&acc, "gh_a@app", 0, 2, 1001, false).unwrap();
    let upd_reply =
        p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &jsapi_base(0, "done"))]).unwrap();
    assert_eq!(
        decode_update_wxa_usage_record_response(&upd_reply).unwrap(),
        (0, "done".into())
    );

    let h5_req = encode_h5_auth_request(&acc).unwrap();
    assert_eq!(
        opt_u64(&p::decode(&h5_req).unwrap(), 2).unwrap(),
        Some(H5_AUTH_CONTEXT)
    );
    let route = p::message(&[
        p::bytes(1, b"search"),
        p::uint(2, 7001),
        p::bytes(3, b"/cgi-bin/micromsg-bin/transfer/custom"),
    ])
    .unwrap();
    let h5_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, b"tok"),
        p::uint(3, 120),
        p::bytes(4, b"pk"),
        p::bytes(5, &route),
        p::uint(6, 1),
    ])
    .unwrap();
    let sess = decode_h5_auth_response(&h5_reply, 1000).unwrap();
    let dbg = format!("{sess:?}");
    assert!(!dbg.contains("\"tok\"") && !dbg.contains("\"pk\""));
    assert!(dbg.contains("<redacted>"));
    assert!(sess.is_valid(1050));
    assert!(!sess.is_valid(1100));
    assert_eq!(
        sess.resolve_route("search"),
        (7001, "/cgi-bin/micromsg-bin/transfer/custom".into())
    );
    assert_eq!(sess.resolve_route("other").0, CGI_H5_EXT_TRANSFER);

    let _ = encode_h5_ext_transfer_request(
        &acc,
        "tok",
        "search",
        CGI_MM_PC_WEB_SEARCH.into(),
        PATH_MM_PC_WEB_SEARCH,
        r#"{"keyword":"demo"}"#,
        "weixin://resourceid/Search",
        H5_TRANSFER_CONTROL_DEFAULT,
    )
    .unwrap();
    let inner = p::message(&[
        p::int32(1, 0),
        p::bytes(2, b""),
        p::bytes(3, br#"{"ok":1}"#),
    ])
    .unwrap();
    let tr_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &inner)]).unwrap();
    assert_eq!(
        decode_h5_ext_transfer_response(&tr_reply)
            .unwrap()
            .resp_json,
        r#"{"ok":1}"#
    );

    let ws_req = encode_web_search_request(
        "demo",
        0,
        WXA_SEARCH_BUSINESS_TYPE,
        WXA_SEARCH_SCENE_GLOBAL,
        "sid",
        "sess",
        "en",
    )
    .unwrap();
    assert_eq!(
        p::optional_data(&p::decode(&ws_req).unwrap(), 2).unwrap(),
        Some(b"demo".as_slice())
    );
    let ws_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::uint(3, 10),
        p::bytes(4, b"[]"),
        p::uint(5, 1),
    ])
    .unwrap();
    assert_eq!(
        decode_web_search_response(&ws_reply).unwrap(),
        (10, "[]".into(), true)
    );

    let err_reply = p::message(&[p::bytes(1, &base_err(-101))]).unwrap();
    let err = decode_js_login_response(&err_reply).unwrap_err();
    let rej = ServiceRejected::find(&err).expect("expected ServiceRejected");
    assert_eq!(rej.service, Service::MiniProgram);
    assert_eq!(rej.code, -101);
}
