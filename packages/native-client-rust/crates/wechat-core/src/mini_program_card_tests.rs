//! Tests for Mini Program card (`49/33`, `49/36`) link extraction and privacy boundaries.
use crate::downloads::{
    extract_zip_file_to_new_dir, DownloadBundleState, DownloadQuality, MessageDownloadRequest,
};
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use crate::{Core, MessageSummary, MiniProgramCard, Store};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::sync::Arc;

/// Realistic WeChat client Mini Program card XML (`<type>33</type>`), based on the
/// documented public WeChat `<appmsg><weappinfo>` share card layout with all identifiers,
/// CDN values, paths, and tokens replaced by synthetic placeholders.
const EXTERNAL_CARD_33_XML: &str = r#"<?xml version="1.0"?>
<msg>
	<appmsg appid="" sdkver="0">
		<title>Parcel delivery status</title>
		<des>Tap to view shipment details</des>
		<action />
		<type>33</type>
		<showtype>0</showtype>
		<url>https://mp.weixin.qq.com/mp/waerrpage?appid=wx0123456789abcdef&amp;type=upgrade&amp;upgradetype=3#wechat_redirect</url>
		<appattach>
			<totallen>0</totallen>
			<cdnthumburl>synthetic_cdn_thumb_id_01</cdnthumburl>
			<cdnthumbmd5>0123456789abcdef0123456789abcdef</cdnthumbmd5>
			<cdnthumblength>1024</cdnthumblength>
			<cdnthumbwidth>720</cdnthumbwidth>
			<cdnthumbheight>576</cdnthumbheight>
			<aeskey>fedcba9876543210fedcba9876543210</aeskey>
			<encryver>0</encryver>
		</appattach>
		<sourceusername>gh_0123456789ab@app</sourceusername>
		<sourcedisplayname>Express Demo</sourcedisplayname>
		<weappinfo>
			<username><![CDATA[gh_0123456789ab@app]]></username>
			<appid><![CDATA[wx0123456789abcdef]]></appid>
			<type>2</type>
			<version>197</version>
			<weappiconurl><![CDATA[https://example.invalid/icon.png]]></weappiconurl>
			<pagepath><![CDATA[pages/detail/index.html?waybillCode=DEMO123&from=share]]></pagepath>
			<shareId><![CDATA[0_wx0123456789abcdef_synthetic_share_id_secret_1700000000_0]]></shareId>
			<appservicetype>0</appservicetype>
			<brandofficialflag>0</brandofficialflag>
		</weappinfo>
	</appmsg>
	<fromusername>wxid_sender_demo</fromusername>
	<scene>0</scene>
	<appinfo>
		<version>1</version>
		<appname></appname>
	</appinfo>
</msg>"#;

const SENSITIVE_MARKERS: &[&str] = &[
    "wx0123456789abcdef",
    "gh_0123456789ab@app",
    "pages/detail/index.html",
    "waybillCode=DEMO123",
    "DEMO123",
    "synthetic_share_id_secret",
    "synthetic_share_key_secret",
    "miniProgram",
    "hasShareToken",
    "pagePath",
    "appUsername",
    "appId",
];

fn assert_no_link_fields_or_tokens(serialized: &str, context: &str) {
    for marker in SENSITIVE_MARKERS {
        assert!(
            !serialized.contains(marker),
            "{context} unexpectedly leaked {marker:?}: {serialized}"
        );
    }
}

struct TestProfile {
    _dir: tempfile::TempDir,
    core: Arc<Core>,
    location: wechat_profile::ProfileLocation,
    keys: wechat_profile::KeyFile,
}

impl TestProfile {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        // Core::new(_, None) guarantees zero upstream / network access.
        let core = Core::new(store, None).unwrap();
        core.test_managed_profile("one", &state()).unwrap();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        Self {
            _dir: dir,
            core,
            location,
            keys,
        }
    }

    fn insert(
        &self,
        peer: &str,
        sender: &str,
        local_type: i64,
        server_id: &str,
        create_time: i64,
        content: &str,
    ) -> String {
        let mut fields = BTreeMap::new();
        for (k, v) in [
            ("local_type", local_type),
            ("sort_seq", create_time * 1000),
            ("create_time", create_time),
            ("status", 3),
            ("upload_status", 0),
            ("download_status", 0),
            ("server_seq", create_time % 1000),
            ("origin_source", 2),
            ("WCDB_CT_message_content", 4),
            ("WCDB_CT_source", 4),
        ] {
            fields.insert(k.into(), wechat_profile::SqlValue::Integer(v.to_string()));
        }
        fields.insert(
            "message_content".into(),
            wechat_profile::compressed_profile_field(content.as_bytes()).unwrap(),
        );
        fields.insert(
            "source".into(),
            wechat_profile::compressed_profile_field(b"<msgsource/>").unwrap(),
        );
        fields.insert(
            "compress_content".into(),
            wechat_profile::SqlValue::Text(String::new()),
        );
        let applied = wechat_profile::apply_message_projection(
            &self.location,
            &self.keys,
            &wechat_profile::MessageProjection {
                peer: peer.into(),
                sender: sender.into(),
                from: peer.into(),
                to: "synthetic_self".into(),
                server_message_id: server_id.into(),
                fields,
                packed_other_fields: vec![88, 0],
            },
            &wechat_profile::WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: false,
                durable_intent_id: format!("mp-{server_id}"),
            },
        )
        .unwrap();
        crate::message_id(&applied.source_id).unwrap()
    }
}

#[test]
fn single_message_read_extracts_weappinfo_and_keeps_summary_equal_to_list() {
    let profile = TestProfile::new();
    let id33 = profile.insert(
        "group_demo@chatroom",
        "wxid_sender_demo",
        (33i64 << 32) | 49,
        "90001",
        1_700_000_010,
        &format!("wxid_sender_demo:\n{EXTERNAL_CARD_33_XML}"),
    );

    let listed = profile
        .core
        .messages("one", "group_demo@chatroom", Some(10), None)
        .unwrap();
    let list_item = &listed["items"][0];
    let single = profile.core.message("one", &id33).unwrap();

    // Released clients compare list vs. single-read summaries: they must stay identical.
    assert_eq!(list_item["summary"], single["summary"]);
    assert!(list_item.get("miniProgram").is_none());

    let summary: MessageSummary = serde_json::from_value(single["summary"].clone()).unwrap();
    assert_eq!(
        summary,
        MessageSummary::MiniProgram {
            title: Some("Parcel delivery status".into()),
            description: Some("Tap to view shipment details".into()),
            app_name: Some("Express Demo".into()),
            is_profile_card: false,
        }
    );
    let card: MiniProgramCard = serde_json::from_value(single["miniProgram"].clone()).unwrap();
    assert_eq!(
        card,
        MiniProgramCard {
            app_id: Some("wx0123456789abcdef".into()),
            app_username: Some("gh_0123456789ab@app".into()),
            page_path: Some("pages/detail/index.html?waybillCode=DEMO123&from=share".into()),
            has_share_token: true,
        }
    );
    let single_json = serde_json::to_string(&single).unwrap();
    assert!(!single_json.contains("synthetic_share_id_secret"));
    assert!(!single_json.contains("waerrpage"));
    assert!(!single["body"].as_str().unwrap().contains("DEMO123"));

    // Subtype 36 with <weappinfo><sharekey> and query token preserved as stored.
    let xml36 = r#"<msg><appmsg appid="" sdkver="0"><title>Live order card</title><type>36</type><sourcedisplayname>Express Demo</sourcedisplayname><weappinfo><appid>wx0123456789abcdef</appid><username>gh_0123456789ab@app</username><pagepath>pages/track?waybillCode=DEMO%2F123&amp;token=query_tok_demo&amp;city=%E4%B8%8A%E6%B5%B7</pagepath><type>2</type><sharekey>synthetic_share_key_secret</sharekey></weappinfo></appmsg></msg>"#;
    let id36 = profile.insert(
        "peer_demo",
        "peer_demo",
        (36i64 << 32) | 49,
        "90002",
        1_700_000_020,
        xml36,
    );
    let single36 = profile.core.message("one", &id36).unwrap();
    assert_eq!(single36["miniProgram"]["appId"], "wx0123456789abcdef");
    assert_eq!(
        single36["miniProgram"]["appUsername"],
        "gh_0123456789ab@app"
    );
    assert_eq!(
        single36["miniProgram"]["pagePath"],
        "pages/track?waybillCode=DEMO%2F123&token=query_tok_demo&city=%E4%B8%8A%E6%B5%B7"
    );
    assert_eq!(single36["miniProgram"]["hasShareToken"], true);
    let single36_json = serde_json::to_string(&single36).unwrap();
    assert!(!single36_json.contains("synthetic_share_key_secret"));

    // WeCom group (@im.chatroom) sender prefix stripping.
    let wecom_xml = "wxid_wecom_sender:\n<msg><appmsg><type>36</type><title>WeCom share</title><weappinfo><appid>wx0123456789abcdef</appid><username>gh_wecom@app</username><pagepath>pages/wecom?id=7</pagepath><sharekey>synthetic_share_key_secret</sharekey></weappinfo></appmsg></msg>";
    let id_wecom = profile.insert(
        "wecom_demo@im.chatroom",
        "wxid_wecom_sender",
        (36i64 << 32) | 49,
        "90003",
        1_700_000_025,
        wecom_xml,
    );
    let single_wecom = profile.core.message("one", &id_wecom).unwrap();
    assert_eq!(single_wecom["miniProgram"]["appId"], "wx0123456789abcdef");
    assert_eq!(single_wecom["miniProgram"]["appUsername"], "gh_wecom@app");
    assert_eq!(single_wecom["miniProgram"]["pagePath"], "pages/wecom?id=7");
    assert_eq!(single_wecom["miniProgram"]["hasShareToken"], true);
    assert!(!serde_json::to_string(&single_wecom)
        .unwrap()
        .contains("synthetic_share_key_secret"));
}

#[test]
fn handles_empty_app_id_missing_tags_escaping_bounds_and_invalid_xml() {
    let profile = TestProfile::new();

    // 1. Empty <appid/> with only <username>, no share token, HTML-escaped PCDATA.
    let empty_app_id = r#"<msg><appmsg><type>33</type><title>Tracking card</title><weappinfo><appid /><username>gh_only_user@app</username><pagepath>pages/track?code=DEMO&amp;note=&quot;ok&quot;</pagepath><shareId>   </shareId></weappinfo></appmsg></msg>"#;
    let id_empty = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91001",
        1_700_000_100,
        empty_app_id,
    );
    let msg = profile.core.message("one", &id_empty).unwrap();
    assert!(msg["miniProgram"].get("appId").is_none());
    assert_eq!(msg["miniProgram"]["appUsername"], "gh_only_user@app");
    assert_eq!(
        msg["miniProgram"]["pagePath"],
        "pages/track?code=DEMO&note=\"ok\""
    );
    assert_eq!(msg["miniProgram"]["hasShareToken"], false);

    // 2. CDATA containing literal &amp; is NOT double-unescaped; percent-encoding stays intact.
    let cdata_literal = r#"<msg><appmsg><type>33</type><title>Literal CDATA</title><weappinfo><username>gh_lit@app</username><pagepath><![CDATA[pages/track?a=1&amp;b=2&code=%2F%3D%26]]></pagepath></weappinfo></appmsg></msg>"#;
    let id_cdata = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91002",
        1_700_000_101,
        cdata_literal,
    );
    let msg = profile.core.message("one", &id_cdata).unwrap();
    assert_eq!(
        msg["miniProgram"]["pagePath"],
        "pages/track?a=1&amp;b=2&code=%2F%3D%26"
    );

    // 3. Missing <pagepath>, <appid>, <username>, with only <sharekey> present (profile card type=1).
    let token_only = r#"<msg><appmsg><type>33</type><title>Mini Program Profile</title><weappinfo><type>1</type><sharekey>synthetic_share_key_secret</sharekey></weappinfo></appmsg></msg>"#;
    let id_token = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91003",
        1_700_000_102,
        token_only,
    );
    let msg = profile.core.message("one", &id_token).unwrap();
    assert_eq!(msg["summary"]["isProfileCard"], true);
    assert!(msg["miniProgram"].get("appId").is_none());
    assert!(msg["miniProgram"].get("appUsername").is_none());
    assert!(msg["miniProgram"].get("pagePath").is_none());
    assert_eq!(msg["miniProgram"]["hasShareToken"], true);
    assert!(!serde_json::to_string(&msg)
        .unwrap()
        .contains("synthetic_share_key_secret"));

    // 4. Oversized appId (>128), appUsername (>256), pagePath (>8192) are dropped cleanly.
    let big_app = "a".repeat(129);
    let big_user = format!("gh_{}@app", "b".repeat(256));
    let big_path = format!("pages/track?x={}", "c".repeat(8200));
    let oversized = format!(
        "<msg><appmsg><type>33</type><title>Bounded card</title><weappinfo><appid>{big_app}</appid><username>{big_user}</username><pagepath>{big_path}</pagepath></weappinfo></appmsg></msg>"
    );
    let id_big = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91004",
        1_700_000_103,
        &oversized,
    );
    let msg = profile.core.message("one", &id_big).unwrap();
    assert_eq!(msg["summary"]["title"], "Bounded card");
    assert!(msg["miniProgram"].get("appId").is_none());
    assert!(msg["miniProgram"].get("appUsername").is_none());
    assert!(msg["miniProgram"].get("pagePath").is_none());
    assert_eq!(msg["miniProgram"]["hasShareToken"], false);
}

#[test]
fn rejects_control_chars_duplicate_tags_missing_weappinfo_and_mismatched_subtypes() {
    let profile = TestProfile::new();

    // 1. Control characters and duplicate tags are dropped cleanly.
    let ctrl_dup = "<msg><appmsg><type>33</type><title>Sanitized</title><weappinfo><appid>wx1234</appid><appid>wx5678</appid><username>gh_bad\nline@app</username><pagepath>pages/a\nInjected: yes</pagepath></weappinfo></appmsg></msg>";
    let id_ctrl = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91005",
        1_700_000_104,
        ctrl_dup,
    );
    let msg = profile.core.message("one", &id_ctrl).unwrap();
    assert!(msg["miniProgram"].get("appId").is_none());
    assert!(msg["miniProgram"].get("appUsername").is_none());
    assert!(msg["miniProgram"].get("pagePath").is_none());
    assert_eq!(msg["miniProgram"]["hasShareToken"], false);

    // 2. Card with empty display fields keeps summary absent on both list and single reads
    //    while still surfacing miniProgram link details on single-message read only.
    let headless = "<msg><appmsg><type>36</type><title /><weappinfo><username>gh_headless@app</username><pagepath>pages/order?id=42</pagepath></weappinfo></appmsg></msg>";
    let id_headless = profile.insert(
        "peer_edge",
        "peer_edge",
        (36i64 << 32) | 49,
        "91006",
        1_700_000_105,
        headless,
    );
    let listed = profile
        .core
        .messages("one", "peer_edge", Some(20), None)
        .unwrap();
    let listed_headless = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id_headless)
        .unwrap();
    assert!(listed_headless.get("summary").is_none());
    assert!(listed_headless.get("miniProgram").is_none());
    let single_headless = profile.core.message("one", &id_headless).unwrap();
    assert!(single_headless.get("summary").is_none());
    assert_eq!(
        single_headless["miniProgram"]["appUsername"],
        "gh_headless@app"
    );
    assert_eq!(
        single_headless["miniProgram"]["pagePath"],
        "pages/order?id=42"
    );
    assert_eq!(single_headless["miniProgram"]["hasShareToken"], false);

    // 3. Missing <weappinfo>, malformed XML, and mismatched local_type subtype stay safe.
    let no_weapp = "<msg><appmsg><type>33</type><title>Upgrade your WeChat</title></appmsg></msg>";
    let id_stub = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91007",
        1_700_000_106,
        no_weapp,
    );
    let stub = profile.core.message("one", &id_stub).unwrap();
    assert!(stub.get("summary").is_none());
    assert!(stub.get("miniProgram").is_none());

    let malformed_xml = "<msg><appmsg><type>33</type><weappinfo><appid>wx0123456789abcdef";
    let id_malformed = profile.insert(
        "peer_edge",
        "peer_edge",
        (33i64 << 32) | 49,
        "91009",
        1_700_000_108,
        malformed_xml,
    );
    let malformed = profile.core.message("one", &id_malformed).unwrap();
    assert!(malformed.get("summary").is_none());
    assert!(malformed.get("miniProgram").is_none());
    assert_no_link_fields_or_tokens(&serde_json::to_string(&malformed).unwrap(), "malformed xml");

    let id_mismatch = profile.insert(
        "peer_edge",
        "peer_edge",
        (2001i64 << 32) | 49,
        "91008",
        1_700_000_107,
        EXTERNAL_CARD_33_XML,
    );
    let mismatched = profile.core.message("one", &id_mismatch).unwrap();
    assert!(mismatched.get("summary").is_none());
    assert!(mismatched.get("miniProgram").is_none());
    assert_no_link_fields_or_tokens(&serde_json::to_string(&mismatched).unwrap(), "mismatched");
}

#[test]
fn privacy_paths_omit_link_fields_and_share_tokens_everywhere_except_single_read() {
    let profile = TestProfile::new();
    let card_id = profile.insert(
        "peer_priv",
        "peer_priv",
        (33i64 << 32) | 49,
        "92001",
        1_700_000_200,
        EXTERNAL_CARD_33_XML,
    );

    // 1. Thread message list (Core::messages and Core::catalog_page).
    let list_direct = profile
        .core
        .messages("one", "peer_priv", Some(20), None)
        .unwrap();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&list_direct).unwrap(),
        "Core::messages",
    );
    let list_catalog = profile
        .core
        .catalog_page("one", "messages", Some("peer_priv"), &Default::default())
        .unwrap();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&list_catalog).unwrap(),
        "catalog thread messages",
    );

    // 2. Account-wide message list.
    let all_msgs = profile
        .core
        .catalog_page("one", "messages", None, &Default::default())
        .unwrap();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&all_msgs).unwrap(),
        "catalog account messages",
    );

    // 3. Message search: querying by pagePath param, appId, appUsername, or shareId matches nothing;
    //    querying by card title returns the card without link fields or share tokens.
    for secret_query in [
        "DEMO123",
        "waybillCode",
        "wx0123456789abcdef",
        "gh_0123456789ab@app",
        "synthetic_share_id_secret",
    ] {
        let found = profile
            .core
            .catalog_page(
                "one",
                "messages",
                None,
                &crate::CatalogQuery {
                    search: Some(secret_query.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            found["items"].as_array().unwrap().len(),
            0,
            "search for {secret_query:?} must not match hidden Mini Program fields"
        );
    }
    let found_title = profile
        .core
        .catalog_page(
            "one",
            "messages",
            None,
            &crate::CatalogQuery {
                search: Some("Parcel".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(found_title["items"].as_array().unwrap().len(), 1);
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&found_title).unwrap(),
        "message search by title",
    );

    // 4. Chat list (Core::threads, catalog threads, and thread preview summary).
    let threads = profile.core.threads("one", &Default::default()).unwrap();
    assert_no_link_fields_or_tokens(&serde_json::to_string(&threads).unwrap(), "Core::threads");
    let catalog_threads = profile
        .core
        .catalog_page("one", "threads", None, &Default::default())
        .unwrap();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&catalog_threads).unwrap(),
        "catalog threads",
    );
    let single = profile.core.message("one", &card_id).unwrap();
    assert_eq!(list_direct["items"][0]["summary"], single["summary"]);
    let summary: MessageSummary = serde_json::from_value(single["summary"].clone()).unwrap();
    let preview = summary.bounded_for_thread_preview();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&preview).unwrap(),
        "bounded_for_thread_preview",
    );
}

#[tokio::test]
async fn exports_events_and_recalls_never_expose_mini_program_link_fields_or_tokens() {
    let profile = TestProfile::new();
    let card_id = profile.insert(
        "peer_priv",
        "peer_priv",
        (33i64 << 32) | 49,
        "92001",
        1_700_000_200,
        EXTERNAL_CARD_33_XML,
    );
    let note_id = profile.insert(
        "peer_priv",
        "peer_priv",
        1,
        "92003",
        1_700_000_205,
        "Plain companion text",
    );

    // 1. Single-file and multi-message ZIP exports (messages.txt + manifest.json).
    let single_dl = profile
        .core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![card_id.clone()],
                source_thread_id: Some("peer_priv".into()),
                quality: Some(DownloadQuality::Standard),
                cached_only: Some(true),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(single_dl.state, DownloadBundleState::Ready);
    let mut single_content = profile
        .core
        .open_message_download_content_with_scope("one", &single_dl.id, false)
        .unwrap();
    let mut single_txt = String::new();
    single_content.body.read_to_string(&mut single_txt).unwrap();
    assert!(single_txt.contains("Parcel delivery status"));
    assert_no_link_fields_or_tokens(&single_txt, "single-file download export");

    let zip_dl = profile
        .core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![card_id.clone(), note_id],
                source_thread_id: Some("peer_priv".into()),
                quality: Some(DownloadQuality::Standard),
                cached_only: Some(true),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(zip_dl.state, DownloadBundleState::Ready);
    let mut zip_content = profile
        .core
        .open_message_download_content_with_scope("one", &zip_dl.id, false)
        .unwrap();
    let mut zip_bytes = Vec::new();
    zip_content.body.read_to_end(&mut zip_bytes).unwrap();
    let zip_path = profile._dir.path().join("export.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let out_dir = profile._dir.path().join("unpacked");
    extract_zip_file_to_new_dir(&zip_path, &out_dir).unwrap();
    let messages_txt = std::fs::read_to_string(out_dir.join("messages.txt")).unwrap();
    let manifest_json = std::fs::read_to_string(out_dir.join("manifest.json")).unwrap();
    assert!(messages_txt.contains("Parcel delivery status"));
    assert_no_link_fields_or_tokens(&messages_txt, "ZIP messages.txt");
    assert_no_link_fields_or_tokens(&manifest_json, "ZIP manifest.json");

    // 2. Real sync projection emits message.committed without card fields or tokens.
    let command = add(
        49,
        "peer_sync",
        "synthetic_self",
        EXTERNAL_CARD_33_XML.as_bytes(),
        92002,
        1_700_000_210,
    );
    profile
        .core
        .apply_sync_command("one", &command, "mp-event-check", "live")
        .unwrap();
    let events = profile.core.store.events("one", 0, 100).unwrap();
    assert!(events.iter().any(|e| e.kind == "message.committed"));
    assert_no_link_fields_or_tokens(&serde_json::to_string(&events).unwrap(), "store events");
    let synced_list = profile
        .core
        .messages("one", "peer_sync", Some(10), None)
        .unwrap();
    let projected_id = synced_list["items"][0]["id"].as_str().unwrap();
    assert_no_link_fields_or_tokens(&serde_json::to_string(&synced_list).unwrap(), "synced list");
    // Single-message read of the sync-projected card returns the enriched miniProgram object
    // while keeping summary identical to the list.
    let projected_single = profile.core.message("one", projected_id).unwrap();
    assert_eq!(
        synced_list["items"][0]["summary"],
        projected_single["summary"]
    );
    assert_eq!(
        projected_single["miniProgram"]["pagePath"],
        "pages/detail/index.html?waybillCode=DEMO123&from=share"
    );

    // 3. Recalled Mini Program card omits summary, miniProgram, and all link fields even on single-message read.
    profile
        .core
        .store
        .record_recall(
            "one",
            "peer_priv",
            "92001",
            Some(&card_id),
            Some(1_700_000_200),
            Some(1_700_000_250),
            "sync",
        )
        .unwrap();
    let recalled = profile.core.message("one", &card_id).unwrap();
    assert!(recalled.get("summary").is_none());
    assert!(recalled.get("miniProgram").is_none());
    assert_no_link_fields_or_tokens(&serde_json::to_string(&recalled).unwrap(), "recalled card");
}

#[test]
fn quoted_and_combined_messages_stay_display_safe_on_list_and_single_read() {
    let profile = TestProfile::new();

    // Quoted Mini Program card (49/57 quoting 49/33).
    let escaped = EXTERNAL_CARD_33_XML
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let quote_xml = format!(
        "<msg><appmsg><type>57</type><title>Did this ship?</title><refermsg><type>49</type><svrid>90001</svrid><fromusr>peer_qc</fromusr><content>{escaped}</content></refermsg></appmsg></msg>"
    );
    let quote_id = profile.insert(
        "peer_qc",
        "peer_qc",
        (57i64 << 32) | 49,
        "93001",
        1_700_000_300,
        &quote_xml,
    );
    let single_quote = profile.core.message("one", &quote_id).unwrap();
    assert_eq!(single_quote["quote"]["state"], "embedded");
    assert_eq!(
        single_quote["quote"]["embeddedSummary"]["kind"],
        "mini_program"
    );
    assert_eq!(
        single_quote["quote"]["embeddedSummary"]["title"],
        "Parcel delivery status"
    );
    assert!(single_quote.get("miniProgram").is_none());
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&single_quote).unwrap(),
        "single-read quoted Mini Program",
    );

    // Combined chat history (49/19) containing a Mini Program dataitem (datatype="19").
    let combine_xml = r#"<msg><appmsg appid="" sdkver="0"><title>Chat history of Alice and Bob</title><des>Alice: [Mini Program] Parcel delivery status</des><type>19</type><recorditem><![CDATA[<recordinfo><title>Chat history of Alice and Bob</title><datalist count="1"><dataitem datatype="19" dataid="item0"><sourcename>Alice</sourcename><datatitle>Parcel delivery status</datatitle><datadesc>Tap to view shipment details</datadesc><weappinfo><appid>wx0123456789abcdef</appid><username>gh_0123456789ab@app</username><pagepath>pages/detail/index.html?waybillCode=DEMO123</pagepath><shareId>synthetic_share_id_secret</shareId></weappinfo><appbranditem><appid>wx0123456789abcdef</appid><username>gh_0123456789ab@app</username><pagepath>pages/detail/index.html?waybillCode=DEMO123</pagepath></appbranditem></dataitem></datalist></recordinfo>]]></recorditem></appmsg></msg>"#;
    let combine_id = profile.insert(
        "peer_qc",
        "peer_qc",
        (19i64 << 32) | 49,
        "93002",
        1_700_000_310,
        combine_xml,
    );
    let single_combine = profile.core.message("one", &combine_id).unwrap();
    assert_eq!(
        single_combine["chatHistory"]["items"][0]["kind"],
        "mini_program"
    );
    assert_eq!(
        single_combine["chatHistory"]["items"][0]["title"],
        "Parcel delivery status"
    );
    assert!(single_combine.get("miniProgram").is_none());
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&single_combine).unwrap(),
        "single-read combined chat history",
    );

    // List read for the same thread also stays clean.
    let listed = profile
        .core
        .messages("one", "peer_qc", Some(10), None)
        .unwrap();
    assert_no_link_fields_or_tokens(
        &serde_json::to_string(&listed).unwrap(),
        "list quoted and combined",
    );
}

#[test]
fn forwards_echo_matching_reuses_shared_weappinfo_parser() {
    let escaped_path = r#"<msg><appmsg><type>33</type><title>Parcel delivery status</title><weappinfo><username>gh_0123456789ab@app</username><pagepath>pages/detail/index.html?waybillCode=DEMO123&amp;from=share</pagepath></weappinfo></appmsg></msg>"#;
    let different_path = r#"<msg><appmsg><type>33</type><title>Parcel delivery status</title><weappinfo><username>gh_0123456789ab@app</username><pagepath>pages/detail/index.html?waybillCode=OTHER999&amp;from=share</pagepath></weappinfo></appmsg></msg>"#;
    assert!(crate::runtime::forwards::app_msg_echo_matches(
        "peer",
        Some("peer"),
        EXTERNAL_CARD_33_XML,
        Some("peer"),
        escaped_path,
    ));
    assert!(!crate::runtime::forwards::app_msg_echo_matches(
        "peer",
        Some("peer"),
        EXTERNAL_CARD_33_XML,
        Some("peer"),
        different_path,
    ));
}

#[test]
fn invalid_message_id_error_never_leaks_card_details() {
    let profile = TestProfile::new();
    let err = profile
        .core
        .message("one", "msg_not_valid_base64")
        .unwrap_err()
        .to_string();
    assert_no_link_fields_or_tokens(&err, "error message");
    assert_eq!(err, "invalid message ID");
}
