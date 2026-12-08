use crate::quotes::app_message;
use crate::ShareSendRequest;
use std::sync::Mutex;
use wechat_protocol::media_send::{MediaSendResult, SendStatus};
use wechat_protocol::AccountState;

/// A received card with the song tags the official Linux 4.1.13.26 client reads. Synthetic values.
fn received(subtype: u32) -> String {
    format!(
        "<msg><appmsg appid=\"wx_app\"><title>Song</title><des>Des Singer</des><type>{subtype}</type>\
         <url>https://example.invalid/s</url><dataurl>https://example.invalid/a.mp3</dataurl>\
         <songalbumurl>https://example.invalid/c.jpg</songalbumurl>\
         <musicShareItem><mid>m1</mid><mvSingerName>Singer</mvSingerName>\
         <musicDuration>1000</musicDuration><mvObjectId>obj</mvObjectId></musicShareItem>\
         </appmsg><fromusername>wxid_a</fromusername></msg>"
    )
}

#[test]
fn music_cards_expose_their_song_details() {
    for subtype in [3, 76] {
        let link = app_message(&received(subtype)).unwrap().link.unwrap();
        let song = link.card.music.expect("music details");
        assert_eq!(song.subtype, subtype);
        assert_eq!(song.singer.as_deref(), Some("Singer"));
        assert_eq!(
            song.data_url.as_deref(),
            Some("https://example.invalid/a.mp3")
        );
        assert_eq!(song.mid.as_deref(), Some("m1"));
        assert_eq!(song.duration, Some(1000));
        // The music-video tags are read from a music-video card only.
        assert_eq!(song.mv_object_id.is_some(), subtype == 76);
    }
    // The thumbnail address stays private, as on every card, even as the cover's fallback.
    let thumb_only = received(3).replace("songalbumurl>", "thumburl>");
    let link = app_message(&thumb_only).unwrap().link.unwrap();
    assert!(matches!(
        link.thumbnail,
        Some(crate::links::LinkThumbnail::Http(_))
    ));
    assert!(link.card.music.unwrap().cover_url.is_none());
    // A plain link and a video card have no song details.
    for subtype in [4, 5] {
        let link = app_message(&received(subtype)).unwrap().link.unwrap();
        assert!(link.card.music.is_none());
    }
}

#[test]
fn a_music_card_title_and_address_fall_back_like_the_official_client() {
    let xml = "<msg><appmsg><type>3</type><lowurl>https://example.invalid/low</lowurl>\
               <musicShareItem><mvAlbumName>Album</mvAlbumName></musicShareItem></appmsg></msg>";
    let link = app_message(xml).unwrap().link.unwrap();
    assert_eq!(link.card.title.as_deref(), Some("Album"));
    assert_eq!(
        link.card.url.as_deref(),
        Some("https://example.invalid/low")
    );
    // A link card keeps reading `title` and `url` only.
    let link = app_message(&xml.replace("<type>3</type>", "<type>5</type>"));
    assert!(link.and_then(|app| app.link).is_none());
}

#[test]
fn music_send_requests_validate() {
    let request: ShareSendRequest = serde_json::from_value(serde_json::json!({
        "kind": "music", "threadId": "peer", "title": "Song",
        "url": "https://example.invalid/s", "singer": "Singer", "appId": "wx_app",
        "dataUrl": "https://example.invalid/a.mp3", "duration": 1000
    }))
    .unwrap();
    request.validate().unwrap();
    assert_eq!(request.destination(), "peer");
    let xml = request.xml("wxid_a").unwrap();
    assert!(xml.contains("<type>3</type>") && xml.contains("<musicDuration>1000</musicDuration>"));
    for bad in [
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"javascript:x"}),
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/","subtype":5}),
        serde_json::json!({"kind":"music","threadId":"","title":"S","url":"https://example.invalid/"}),
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/","subtype":76}),
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/","mvObjectId":"o"}),
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/","coverUrl":"https://example.invalid:8443/c.jpg"}),
    ] {
        let request: ShareSendRequest = serde_json::from_value(bad).unwrap();
        assert!(request.validate().is_err());
    }
    // `appName` and `durationMs` are not fields of a music card.
    for unknown in ["appName", "durationMs", "unknown"] {
        let mut body = serde_json::json!({
            "kind": "music", "threadId": "peer", "title": "S", "url": "https://example.invalid/"
        });
        body[unknown] = serde_json::json!(1);
        assert!(serde_json::from_value::<ShareSendRequest>(body).is_err());
    }
}

/// Records which request each share went out with: `send_share` (AppMsg type 5) or
/// `send_app_msg` and its subtype.
struct Recorder {
    sent: Mutex<Vec<(&'static str, u32, String)>>,
}

fn accepted() -> MediaSendResult {
    MediaSendResult {
        status: SendStatus::ServerAccepted,
        service_code: 0,
        server_message_id: Some("1".into()),
        client_id_matches: Some(true),
    }
}

impl crate::upstream::Upstream for Recorder {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn send_share(
        &self,
        _: &mut AccountState,
        destination: &str,
        _: &str,
        _: u32,
        content: &str,
    ) -> anyhow::Result<MediaSendResult> {
        let entry = ("send_share", 5, format!("{destination} {content}"));
        self.sent.lock().unwrap().push(entry);
        Ok(accepted())
    }
    fn send_app_msg(
        &self,
        _: &mut AccountState,
        params: &wechat_protocol::forward::AppMsgSendParams,
    ) -> anyhow::Result<MediaSendResult> {
        let entry = (
            "send_app_msg",
            params.subtype,
            format!("{} {}", params.destination, params.content_xml),
        );
        self.sent.lock().unwrap().push(entry);
        Ok(accepted())
    }
}

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: wechat_protocol::DeviceProfile {
            device_id: vec![1; 16],
            device_type: "UnifiedPCLinux synthetic x86_64".into(),
            client_version: -227_271_398,
        },
        uin: 1,
        own_username: "wxid_self".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![],
        response_key: vec![],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

#[test]
fn link_cards_keep_type_5_and_music_cards_send_their_own_subtype() {
    let recorder = Recorder {
        sent: Mutex::new(vec![]),
    };
    let mut state = state();
    let requests = [
        serde_json::json!({"kind":"share","threadId":"peer","title":"T","url":"https://example.invalid/"}),
        serde_json::json!({"kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/"}),
        serde_json::json!({
            "kind":"music","threadId":"peer","title":"S","url":"https://example.invalid/",
            "subtype":76,"mvObjectId":"o","mvNonceId":"n"
        }),
    ];
    for body in requests {
        let request: ShareSendRequest = serde_json::from_value(body).unwrap();
        let xml = request.xml(&state.own_username).unwrap();
        let result = request
            .submit(&recorder, &mut state, "peer", "client", 1, xml)
            .unwrap();
        assert_eq!(result.status, SendStatus::ServerAccepted);
    }
    let sent = recorder.sent.into_inner().unwrap();
    let routes = sent.iter().map(|(m, t, _)| (*m, *t)).collect::<Vec<_>>();
    assert_eq!(
        routes,
        [("send_share", 5), ("send_app_msg", 3), ("send_app_msg", 76)]
    );
    // Every card goes out as the bare `<appmsg>` and `<fromusername>` of this account.
    for (_, _, entry) in &sent {
        assert!(entry.starts_with("peer <appmsg "));
        assert!(entry.ends_with("<fromusername>wxid_self</fromusername>"));
    }
}
