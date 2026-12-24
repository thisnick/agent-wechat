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
        use_real_session_key: false,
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

#[test]
fn attr_plugin_extended_lib_and_game_widget_parsing() {
    let version_info = serde_json::json!({
        "AppVersion": 42,
        "VersionMD5": "rootmd5",
        "separatedPluginList": [
            {"provider": "wxplugcamel", "innerVersion": 3, "md5": "camelmd5", "prefixPath": "__plugin__/wxplugcamel"}
        ],
        "client_js_ext_info": serde_json::json!({
            "call_plugin_info": [
                {"plugin_id": "wxfa43a4a7041a84de", "inner_version": 9, "md5": "weuimd5"}
            ]
        }).to_string(),
        "widget_list": [
            {
                "package_type": 6,
                "wxapkg_md5": "w6md5",
                "separated_plugin_list": [
                    {"provider": "wxpagewidget", "inner_version": 5, "md5": "pwmd5"}
                ]
            },
            {
                "package_type": 22,
                "wxapkg_md5": "w22md5",
                "separated_plugin_list": [
                    {
                        "plugin_id": "wxgameplug",
                        "inner_version": 11,
                        "md5": "",
                        "auto_update": true,
                        "version_desc": "1.2.3"
                    }
                ]
            }
        ],
        "game_plugin_list": [
            {"provider": "wxgamegrant", "inner_version": 7, "md5": "ggmd5"}
        ],
        "module_list": [
            {
                "name": "__APP__",
                "md5": "appmd5",
                "separatedPluginList": [{"provider": "wxmodplug", "inner_version": 2}]
            }
        ]
    });
    let app_info = serde_json::json!({"AppServiceType": 0});
    let kv_app = p::message(&[p::bytes(1, b"AppID"), p::bytes(2, b"wxpageapp")]).unwrap();
    let kv_info = p::message(&[
        p::bytes(1, b"WxaAppInfo"),
        p::bytes(2, app_info.to_string().as_bytes()),
    ])
    .unwrap();
    let kv_ver = p::message(&[
        p::bytes(1, b"WxaAppVersionInfo"),
        p::bytes(2, version_info.to_string().as_bytes()),
    ])
    .unwrap();
    let reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(3, &kv_app),
        p::bytes(3, &kv_info),
        p::bytes(3, &kv_ver),
    ])
    .unwrap();
    let meta = decode_wxa_attr_sync_response(&reply).unwrap();
    assert!(meta.has_separated_plugins);
    assert!(meta
        .plugins
        .iter()
        .any(|pl| pl.provider == "wxplugcamel" && pl.inner_version == 3));
    assert!(meta
        .plugins
        .iter()
        .any(|pl| pl.provider == "wxfa43a4a7041a84de" && pl.md5 == "weuimd5"));
    assert!(meta
        .plugins
        .iter()
        .any(|pl| pl.provider == "wxpagewidget" && pl.inner_version == 5));
    assert!(meta.plugins.iter().any(|pl| pl.provider == "wxmodplug"));
    assert!(meta.modules[0].has_separated_plugins);
    assert_eq!(meta.game_plugin_grants.as_ref().unwrap().len(), 1);
    assert_eq!(
        meta.game_plugin_grants.as_ref().unwrap()[0].provider,
        "wxgamegrant"
    );
    let gw = meta.game_widget_plugins.as_ref().unwrap();
    assert_eq!(gw.len(), 1);
    assert!(gw[0].resolve_latest);
    assert_eq!(gw[0].version_desc, "1.2.3");

    // For mini games (AppServiceType == 4), page widget and client_js_ext_info plugins are skipped.
    let game_info = serde_json::json!({"AppServiceType": 4});
    let kv_game_info = p::message(&[
        p::bytes(1, b"WxaAppInfo"),
        p::bytes(2, game_info.to_string().as_bytes()),
    ])
    .unwrap();
    let game_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(3, &kv_app),
        p::bytes(3, &kv_game_info),
        p::bytes(3, &kv_ver),
    ])
    .unwrap();
    let game_meta = decode_wxa_attr_sync_response(&game_reply).unwrap();
    assert_eq!(game_meta.app_service_type, Some(4));
    assert!(!game_meta
        .plugins
        .iter()
        .any(|pl| pl.provider == "wxfa43a4a7041a84de"));
    assert!(!game_meta
        .plugins
        .iter()
        .any(|pl| pl.provider == "wxpagewidget"));
    assert_eq!(game_meta.game_widget_plugins.as_ref().unwrap().len(), 1);
}

#[test]
fn profile_encoders_override_base_request_and_inject_json() {
    let acc = state();
    let ios_profile = DownloadRequestProfile {
        client_version: Some(WXA_IOS_CLIENT_VERSION),
        device_type: Some("iPhone iOS18.0".into()),
        session_key_mode: SessionKeyMode::Account,
        outer_client_version: Some(WXA_IOS_CLIENT_VERSION as u32),
        outer_scene: Some(1007),
        request_source_scene: Some(1007),
    };

    let check_base_req = |msg: &[u8]| {
        let fields = p::decode(msg).unwrap();
        let base_raw = p::optional_data(&fields, 1).unwrap().unwrap();
        let bf = p::decode(base_raw).unwrap();
        assert_eq!(
            p::optional_data(&bf, 1).unwrap(),
            Some(acc.session_key.as_slice())
        );
        assert_eq!(
            opt_u64(&bf, 4).unwrap(),
            Some(WXA_IOS_CLIENT_VERSION as u64)
        );
        assert_eq!(
            p::optional_data(&bf, 5).unwrap(),
            Some(b"iPhone iOS18.0".as_slice())
        );
        fields
    };

    let dl_req = encode_batch_get_download_url_requests_with_profile(
        &acc,
        &[DownloadUrlReqSpec {
            app_id: "wx123".into(),
            ..Default::default()
        }],
        &ios_profile,
    )
    .unwrap();
    let dl_fields = check_base_req(&dl_req);
    assert_eq!(opt_u64(&dl_fields, 3).unwrap(), Some(1007));
    assert!(p::optional_data(&dl_fields, 4).unwrap().is_some());

    let rt_req =
        encode_get_runtime_session_request_with_profile(&acc, WXA_RUNTIME_APP_ID, &ios_profile)
            .unwrap();
    check_base_req(&rt_req);

    let ph_req =
        encode_js_get_user_wx_phone_request_with_profile(&acc, "wx123", b"{}", &ios_profile)
            .unwrap();
    check_base_req(&ph_req);

    let h5_req = encode_h5_auth_request_with_profile(&acc, &ios_profile).unwrap();
    check_base_req(&h5_req);

    let tr_req = encode_h5_ext_transfer_request_with_profile(
        &acc,
        "tok",
        "search",
        CGI_MM_PC_WEB_SEARCH.into(),
        PATH_MM_PC_WEB_SEARCH,
        r#"{"Keyword":"demo"}"#,
        H5_SEARCH_URL,
        &ios_profile,
        true,
        H5_TRANSFER_CONTROL_DEFAULT,
    )
    .unwrap();
    let tr_fields = check_base_req(&tr_req);
    let inner_raw = p::optional_data(&tr_fields, 2).unwrap().unwrap();
    let inner = p::decode(inner_raw).unwrap();
    let body_json: serde_json::Value =
        serde_json::from_slice(p::optional_data(&inner, 2).unwrap().unwrap()).unwrap();
    assert_eq!(body_json["BaseRequest"]["Uin"], acc.uin);
    assert_eq!(
        body_json["BaseRequest"]["ClientVersion"],
        WXA_IOS_CLIENT_VERSION
    );
}

#[test]
fn search_json_builders_error_inspection_and_parser() {
    let q_json: serde_json::Value = serde_json::from_str(&build_wxa_search_json(
        "tea",
        10,
        WXA_SEARCH_SCENE_WXAPP,
        "s1",
        "sess",
    ))
    .unwrap();
    assert_eq!(q_json["Keyword"], "tea");
    assert_eq!(q_json["Offset"], 10);
    assert_eq!(q_json["Scene"], WXA_SEARCH_SCENE_WXAPP);

    let pc_json: serde_json::Value = serde_json::from_str(&build_wxa_pc_search_json(
        "coffee",
        0,
        WXA_SEARCH_SCENE_GLOBAL,
        "s2",
        "sess2",
    ))
    .unwrap();
    assert_eq!(pc_json["DisplayPattern"], 2);
    assert_eq!(pc_json["Keyword"], "coffee");

    assert_eq!(
        strip_search_highlight_tags("<em>Hello</em> &amp; &lt;world&gt;"),
        "Hello & <world>"
    );

    assert_eq!(
        inspect_search_json_error(r#"{"BaseResponse":{"Ret":-1,"ErrMsg":{"String":"bad"}}}"#),
        Some((-1, "bad".into()))
    );
    assert_eq!(
        inspect_search_json_error(r#"{"Json":"{\"ret\":400,\"errmsg\":\"denied\"}"}"#),
        Some((400, "denied".into()))
    );
    assert_eq!(inspect_search_json_error(r#"{"ret":0}"#), None);

    let payload = serde_json::json!({
        "searchID": "srch-1",
        "offset": 2,
        "continueFlag": 1,
        "data": [{
            "type": 262208,
            "items": [
                {
                    "userName": "gh_demo",
                    "appID": "wx1122334455667788",
                    "nickName": "<em>Demo</em> Shop",
                    "desc": "Fast &amp; fresh",
                    "relativeURL": "pages/home?id=1"
                },
                {
                    "userName": "gh_demo@app",
                    "appID": "wx1122334455667788",
                    "nickName": "Duplicate"
                }
            ]
        }]
    });
    let page = parse_miniprogram_search_json(&payload.to_string(), 0);
    assert_eq!(page.search_id, "srch-1");
    assert_eq!(page.next_offset, 2);
    assert!(page.has_more);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].username, "gh_demo@app");
    assert_eq!(page.items[0].nickname, "Demo Shop");
    assert_eq!(page.items[0].description, "Fast & fresh");
}

#[test]
fn wxapkg_merge_introspection_and_game_plugin_validation() {
    let main_cfg = br#"{"pages":["pages/index/index"],"subPackages":[{"root":"pkgA","name":"aliasA","pages":["home"]}]}"#;
    let main_raw = MiniProgramPackage::build_plain_wxapkg(&[
        ("/app-config.json", main_cfg),
        ("/pages/index/index.js", b"console.log(1);"),
    ])
    .unwrap();
    let mut main = MiniProgramPackage::from_plain_wxapkg(&main_raw, "wxmain").unwrap();
    assert!(main.config.contains_route("pages/index/index"));
    assert!(main.config.contains_route("pkgA/home"));
    assert!(!main.config.contains_route("pages/missing"));
    assert_eq!(main.module_root("aliasA"), Some("pkgA"));
    assert!(!main.contains_module_code("pkgA"));
    assert_eq!(
        main.get_text("/pages/index/index.js").as_deref(),
        Some("console.log(1);")
    );

    let sub_raw = MiniProgramPackage::build_plain_wxapkg(&[
        (
            "/app-config.json",
            br#"{"page":{"pkgA/home":{"usingComponents":{}}}}"#,
        ),
        ("/pkgA/app-service.js", b"sub();"),
    ])
    .unwrap();
    let sub = MiniProgramPackage::from_plain_wxapkg(&sub_raw, "wxmain").unwrap();
    main.merge_subpackage(sub);
    assert!(main.contains_module_code("pkgA"));
    assert!(main.config.page.contains_key("pkgA/home"));

    let plugin_raw = MiniProgramPackage::build_plain_wxapkg(&[
        ("/plugin.js", b"ok"),
        ("/__plugins__/wxother/bad.js", b"skip"),
        ("/a/../escape.js", b"skip"),
    ])
    .unwrap();
    let plugin_pkg = MiniProgramPackage::from_plain_wxapkg(&plugin_raw, "wxplug").unwrap();
    main.merge_plugin("wxplug", plugin_pkg);
    assert_eq!(
        main.get_file("/__plugins__/wxplug/plugin.js"),
        Some(b"ok".as_slice())
    );
    assert!(main.get_file("/__plugins__/wxplug/bad.js").is_none());
    assert!(main
        .get_file("/__plugins__/wxplug/a/../escape.js")
        .is_none());

    let valid_gp = MiniProgramPackage::build_plain_wxapkg(&[("/plugin.js", b"gp")]).unwrap();
    assert!(MiniProgramPackage::from_game_plugin(&valid_gp, "wxplug").is_ok());

    let bad_gp = MiniProgramPackage::build_plain_wxapkg(&[("/../evil.js", b"nope")]).unwrap();
    assert!(MiniProgramPackage::from_game_plugin(&bad_gp, "wxplug").is_err());
}

#[test]
fn launch_context_parses_chat_moments_and_urls() {
    let chat_xml = r#"<appmsg>
        <title>Order Ready</title>
        <des>Tap to view</des>
        <sourcedisplayname>DemoApp</sourcedisplayname>
        <weappinfo>
            <username>gh_demo@app</username>
            <appid>wxdemo123456</appid>
            <pagepath>pages/order/detail.html?id=42&amp;from=chat</pagepath>
            <version>7</version>
            <pkginfo><type>2</type></pkginfo>
            <shareId>ticket-xyz</shareId>
        </weappinfo>
    </appmsg>"#;
    let chat_doc = roxmltree::Document::parse(chat_xml).unwrap();
    let ctx = MiniProgramLaunchContext::from_chat_appmsg(
        chat_doc.root_element(),
        Some("12345@chatroom"),
        true,
        Some("wxid_me"),
    )
    .unwrap();
    assert_eq!(ctx.scene, scene::GROUP_CARD_WITH_SHARE_TICKET);
    assert_eq!(ctx.version_type, 0);
    assert_eq!(ctx.query.get("id").map(String::as_str), Some("42"));
    let cfg = parse_app_config(br#"{"pages":["pages/index/index","pages/order/detail"]}"#);
    assert_eq!(
        ctx.resolved_route_and_query_for_config(&cfg).0,
        "pages/order/detail"
    );

    let missing_cfg = parse_app_config(br#"{"pages":["pages/index/index"]}"#);
    let (fb_route, fb_query) = ctx.resolved_route_and_query_for_config(&missing_cfg);
    assert_eq!(fb_route, "pages/index/index");
    assert_eq!(fb_query.get("id").map(String::as_str), Some("42"));

    let moments_xml = r#"<TimelineObject>
        <ContentObject><title>Feed</title><description>Desc</description></ContentObject>
        <appInfo><appName>MomentsApp</appName></appInfo>
        <weappInfo><appUserName>gh_m@app</appUserName><appId>wxmoments</appId><pagePath>pages/m?k=v</pagePath><version>3</version></weappInfo>
    </TimelineObject>"#;
    let m_doc = roxmltree::Document::parse(moments_xml).unwrap();
    let m_ctx =
        MiniProgramLaunchContext::from_moments_timeline(m_doc.root_element(), Some("wxid_me"))
            .unwrap();
    assert_eq!(m_ctx.scene, scene::MOMENTS_CARD);
    assert_eq!(m_ctx.query.get("k").map(String::as_str), Some("v"));

    let short_ctx =
        MiniProgramLaunchContext::from_url_or_short_link("#小程序://Demo/abc123", Some("wxid_me"))
            .unwrap();
    assert_eq!(
        short_ctx.short_link.as_deref(),
        Some("#小程序://Demo/abc123")
    );

    let url_ctx = MiniProgramLaunchContext::from_url_or_short_link(
        "https://mp.weixin.qq.com/s?appid=wxurl&path=pages%2Fa%3Fx%3D1&scene=1011&versionType=2",
        None,
    )
    .unwrap();
    assert_eq!(url_ctx.app_id, "wxurl");
    assert_eq!(url_ctx.scene, 1011);
    assert_eq!(url_ctx.version_type, 2);
    assert_eq!(url_ctx.query.get("x").map(String::as_str), Some("1"));
}
