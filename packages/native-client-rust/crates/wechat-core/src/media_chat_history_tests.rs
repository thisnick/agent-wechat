use super::super::concurrency_tests::{fixture, release, wait_for_job};
use super::*;

const KEY: &str = "0123456789abcdef0123456789abcdef";

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Store one received chat history in the fixture profile and return its message ID. Item 0 is
/// an image with a thumbnail, item 1 text, item 2 a history whose item `2_0` is a file.
fn insert_chat_history(tmp: &tempfile::TempDir) -> String {
    use md5::Digest;
    let db = rusqlite::Connection::open(tmp.path().join("account/db_storage/message/message_0.db"))
        .unwrap();
    let password = [42u8; 32];
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000; INSERT INTO Name2Id(rowid,user_name,is_session)VALUES(1,'friend',1);").unwrap();
    let table = format!("Msg_{:x}", md5::Md5::digest(b"friend"));
    db.execute_batch(&format!("CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER)")).unwrap();
    let inner = format!(
        "<recordinfo><datalist><dataitem datatype=\"8\"><datatitle>q3.pdf</datatitle><datafmt>pdf</datafmt>\
         <cdndataurl>synthetic-file</cdndataurl><cdndatakey>{KEY}</cdndatakey><datasize>4096</datasize>\
         <sourcename>Carol</sourcename></dataitem></datalist></recordinfo>"
    );
    let record = format!(
        "<recordinfo><datalist>\
         <dataitem datatype=\"2\"><sourcename>Alice</sourcename><cdndataurl>synthetic-image</cdndataurl>\
         <cdndatakey>{KEY}</cdndatakey><cdnthumburl>synthetic-thumb</cdnthumburl><cdnthumbkey>{KEY}</cdnthumbkey></dataitem>\
         <dataitem datatype=\"1\"><datadesc>see these</datadesc><sourcename>Alice</sourcename></dataitem>\
         <dataitem datatype=\"17\"><datatitle>Team</datatitle><recordxml>{}</recordxml></dataitem>\
         </datalist></recordinfo>",
        escape(&inner)
    );
    let xml = format!(
        "<msg><appmsg><title>Chat history</title><type>19</type><recorditem>{}</recorditem></appmsg></msg>",
        escape(&record)
    );
    db.execute(
        &format!("INSERT INTO {table} VALUES(1,7,?1,1,1,?2,'',0,0)"),
        rusqlite::params![(19i64 << 32) | 49, xml],
    )
    .unwrap();
    crate::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table,
        local_id: "1".into(),
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_history_items_list_and_download_their_own_attachments() {
    let (tmp, core, upstream, received) = fixture();
    let message = insert_chat_history(&tmp);

    // The message itself has no attachment; its items do.
    let error = core.media_assets("one", &message).unwrap_err();
    assert!(codes::CHAT_HISTORY_ITEM_REQUIRED.is(&error), "{error:#}");

    // The API lists through the account writer: the first listing creates the asset records.
    let image = core
        .chat_history_item_assets_locked("one", &message, "0")
        .await
        .unwrap();
    assert_eq!(image.len(), 2);
    assert_eq!(
        image
            .iter()
            .map(|a| (a.kind, a.variant))
            .collect::<Vec<_>>(),
        [
            (MediaKind::Image, MediaVariant::Original),
            (MediaKind::Image, MediaVariant::Thumbnail)
        ]
    );
    for asset in &image {
        assert_eq!(asset.item_id.as_deref(), Some("0"));
        assert_eq!(asset.message_id.as_deref(), Some(message.as_str()));
        assert_eq!(asset.official_writeback, "unsupported");
        assert_eq!(asset.state, "pending");
    }
    // Listing again finds the same assets.
    assert_eq!(
        core.chat_history_item_assets("one", &message, "0").unwrap()[0].id,
        image[0].id
    );
    let file = core
        .chat_history_item_assets("one", &message, "2_0")
        .unwrap();
    assert_eq!(file.len(), 1);
    assert_eq!(
        (
            file[0].kind,
            file[0].filename.as_deref(),
            file[0].advertised_byte_length
        ),
        (MediaKind::File, Some("q3.pdf"), Some(4096))
    );
    assert_ne!(file[0].id, image[0].id);
    assert!(core
        .chat_history_item_assets("one", &message, "1")
        .unwrap()
        .is_empty());
    for missing in ["9", "2_5", "1_0", "x", ""] {
        let error = core
            .chat_history_item_assets("one", &message, missing)
            .unwrap_err();
        assert!(
            codes::CHAT_HISTORY_ITEM_NOT_FOUND.is(&error),
            "{missing}: {error:#}"
        );
    }

    // The CDN refuses the image's first file type; the download asks once more with the next.
    upstream
        .refusals
        .lock()
        .unwrap()
        .push(MediaQuality::Original);
    release(&upstream);
    let job = core
        .start_chat_history_item_transfer(
            "one",
            "0",
            MediaTransferRequest {
                message_id: message.clone(),
                asset_id: None,
                quality: MediaVariant::Original,
            },
        )
        .unwrap();
    assert_eq!(received.recv().unwrap(), "synthetic-image");
    assert_eq!(wait_for_job(&core, &job.id).await, "available");
    assert_eq!(
        *upstream.qualities.lock().unwrap(),
        [MediaQuality::Original, MediaQuality::Standard]
    );
    let done = core.media_asset("one", &image[0].id).unwrap();
    assert_eq!(done.state, "available");
    assert_eq!(done.item_id.as_deref(), Some("0"));
    assert_eq!(done.content_type.as_deref(), Some("image/png"));
    // The fallback fetched the standard copy, and says so.
    assert_eq!(done.variant, MediaVariant::Original);
    assert_eq!(done.actual_variant, Some(MediaVariant::Standard));

    // The message route accepts an item's asset ID too, and finds the cached copy.
    let again = core
        .start_media_transfer(
            "one",
            MediaTransferRequest {
                message_id: message.clone(),
                asset_id: Some(image[0].id.clone()),
                quality: MediaVariant::Best,
            },
        )
        .unwrap();
    assert_eq!(again.state, "available");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_item_download_does_not_retry_after_the_job_was_cancelled() {
    let (tmp, core, upstream, received) = fixture();
    let message = insert_chat_history(&tmp);
    let image = core
        .chat_history_item_assets_locked("one", &message, "0")
        .await
        .unwrap();
    upstream
        .refusals
        .lock()
        .unwrap()
        .push(MediaQuality::Original);
    let job = core
        .start_chat_history_item_transfer(
            "one",
            "0",
            MediaTransferRequest {
                message_id: message.clone(),
                asset_id: Some(image[0].id.clone()),
                quality: MediaVariant::Original,
            },
        )
        .unwrap();
    // The first request is in flight; the job is cancelled before the CDN refuses it.
    assert_eq!(received.recv().unwrap(), "synthetic-image");
    core.cancel_media_job("one", &job.id).unwrap();
    release(&upstream);
    assert_eq!(wait_for_job(&core, &job.id).await, "cancelled");
    // No second request: the retry checks the job before asking the CDN again.
    assert_eq!(
        *upstream.qualities.lock().unwrap(),
        [MediaQuality::Original]
    );
}

#[test]
fn item_plans_follow_the_official_file_types() {
    use crate::chat_history::ItemMedia;
    use crate::{ChatHistoryItem, ChatHistoryItemKind as Kind};
    let item = |kind, title: Option<&str>| ChatHistoryItem {
        id: "0".into(),
        kind,
        data_type: None,
        sender_name: None,
        sender_id: None,
        sent_at: None,
        sent_at_text: None,
        title: title.map(str::to_owned),
        text: None,
        file_extension: None,
        advertised_byte_length: None,
        duration_seconds: None,
        url: None,
        items: None,
        unavailable: None,
    };
    let media = |size: u64, thumb_type: Option<u32>| ItemMedia {
        data_url: Some("data".into()),
        data_key: Some(KEY.into()),
        thumb_url: Some("thumb".into()),
        thumb_key: None,
        thumb_file_type: thumb_type,
        data_size: Some(size),
        thumb_size: None,
        ..Default::default()
    };
    let plans = |kind, title, size, thumb_type| {
        discovery::chat_history_item_media(&item(kind, title), &media(size, thumb_type))
            .unwrap()
            .into_iter()
            .map(|(kind, variant, plan, name)| {
                let DownloadPlan::ChatHistoryCdn { descriptor, retry } = plan else {
                    panic!("expected a chat-history CDN plan");
                };
                (kind, variant, descriptor.quality, retry, name)
            })
            .collect::<Vec<_>>()
    };
    use MediaQuality::*;
    assert_eq!(
        plans(Kind::Image, None, 10, None),
        [
            (
                MediaKind::Image,
                MediaVariant::Original,
                Original,
                Some(Standard),
                None
            ),
            (
                MediaKind::Image,
                MediaVariant::Thumbnail,
                Original,
                Some(Thumbnail),
                None
            ),
        ]
    );
    // A thumbnail stored as file type 3 has nothing to fall back to.
    assert_eq!(plans(Kind::Image, None, 10, Some(3))[1].2, Thumbnail);
    assert_eq!(plans(Kind::Image, None, 10, Some(3))[1].3, None);
    assert_eq!(
        plans(Kind::Video, None, 10, None)[0],
        (
            MediaKind::Video,
            MediaVariant::Normal,
            Video,
            None,
            Some("video.mp4".into())
        )
    );
    let boundary = wechat_protocol::media::MAX_CDN_TRANSFER_BYTES as u64;
    assert_eq!(
        plans(Kind::File, Some("a.pdf"), boundary, None),
        [(
            MediaKind::File,
            MediaVariant::Original,
            File,
            None,
            Some("a.pdf".into())
        )]
    );
    assert_eq!(
        plans(Kind::File, Some("a.pdf"), boundary + 1, None)[0].2,
        LargeFile
    );
    assert_eq!(plans(Kind::File, Some("../a"), 1, None)[0].4, None);
    assert!(plans(Kind::Text, None, 1, None).is_empty());

    // A 64-digit key is hex-decoded once and its first 16 bytes used, as the official client does.
    let mut long = media(10, None);
    long.data_key = Some(KEY.bytes().map(|b| format!("{b:02x}")).collect());
    let found = discovery::chat_history_item_media(&item(Kind::Image, None), &long).unwrap();
    let DownloadPlan::ChatHistoryCdn { descriptor, .. } = &found[0].2 else {
        panic!("expected a chat-history CDN plan");
    };
    assert_eq!(descriptor.aes_key, KEY.as_bytes()[..16]);
    // A bad key on one copy leaves the other listed; with no usable copy the problem is returned.
    long.data_key = Some("abc".into());
    long.thumb_key = Some(KEY.into());
    let found = discovery::chat_history_item_media(&item(Kind::Image, None), &long).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, MediaVariant::Thumbnail);
    long.thumb_key = Some("abc".into());
    assert!(discovery::chat_history_item_media(&item(Kind::Image, None), &long).is_err());

    // A thumbnail stored as a type an image copy does not use is not offered.
    assert_eq!(plans(Kind::Image, None, 10, Some(4)).len(), 1);
    assert_eq!(plans(Kind::Image, None, 10, Some(1))[1].2, Original);
}

/// The download plans of item `id` of a chat-history message's content.
fn tp_plans(content: &str, id: &str) -> Vec<(MediaVariant, String, Vec<u8>, Option<u64>)> {
    let (item, media) = crate::chat_history::item_media(content, id).expect("listed item");
    discovery::chat_history_item_media(&item, &media)
        .unwrap()
        .into_iter()
        .map(|(_, variant, plan, _)| {
            let DownloadPlan::TpHttp { descriptor } = plan else {
                panic!("expected a WeCom HTTPS plan");
            };
            assert_eq!(descriptor.auth_key, "3044020100043d");
            (
                variant,
                descriptor.url.clone(),
                descriptor.aes_key.clone(),
                descriptor.expected_bytes,
            )
        })
        .collect()
}

#[test]
fn wecom_items_download_from_their_https_addresses() {
    let host = "https://wwfile.work.weixin.qq.com/cgi-bin/download";
    // Hand-written, not produced by our writer: an image item from a WeCom sender with the record
    // item fields the official client's chat-history parser reads (`tpdataurl`, `tpaeskey`,
    // `tpthumburl`, `tpthumbaeskey`, `tpauthkey`) and no CDN reference. Values are synthetic.
    let record = format!(
        "<recordinfo><datalist><dataitem datatype=\"2\" dataid=\"d0\"><sourcename>Wei</sourcename>\
         <datafmt>jpg</datafmt><tpdataurl>{host}?f=std&amp;p=2</tpdataurl><tpaeskey>{KEY}</tpaeskey>\
         <tpthumburl>{host}?f=th&amp;p=3</tpthumburl><tpthumbaeskey>{KEY}</tpthumbaeskey>\
         <tpauthkey>3044020100043d</tpauthkey><datasize>300</datasize><thumbsize>40</thumbsize>\
         </dataitem></datalist></recordinfo>"
    );
    let content = format!(
        "<msg><appmsg><title>Chat History</title><type>19</type><recorditem>{}</recorditem>\
         </appmsg></msg>",
        escape(&record)
    );
    let plans = tp_plans(&content, "0");
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].0, MediaVariant::Standard);
    assert_eq!(plans[0].1, format!("{host}?f=std&p=2"));
    assert_eq!(plans[0].2.len(), 16);
    assert_eq!(plans[0].3, Some(300));
    assert_eq!(plans[1].0, MediaVariant::Thumbnail);
    assert_eq!(plans[1].1, format!("{host}?f=th&p=3"));
    assert_eq!(plans[1].3, Some(40));

    // A file item of the same shape lists its one copy, as the original.
    let file = content
        .replace("datatype=&quot;2&quot;", "datatype=&quot;8&quot;")
        .replace(
            "&lt;datafmt&gt;jpg",
            "&lt;datatitle&gt;a.pdf&lt;/datatitle&gt;&lt;datafmt&gt;pdf",
        );
    let plans = tp_plans(&file, "0");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].0, MediaVariant::Original);
    assert_eq!(plans[0].1, format!("{host}?f=std&p=2"));
    assert_eq!(plans[0].3, Some(300));

    // A WeCom address without its auth key can't be downloaded; no address at all lists nothing.
    let keyless = content.replace("&lt;tpauthkey&gt;3044020100043d&lt;/tpauthkey&gt;", "");
    let (item, media) = crate::chat_history::item_media(&keyless, "0").unwrap();
    let Err(error) = discovery::chat_history_item_media(&item, &media) else {
        panic!("a keyless WeCom address is refused");
    };
    assert!(codes::MEDIA_METADATA_INVALID.is(&error), "{error:#}");
    let addressless = crate::chat_history::ItemMedia {
        tp_auth_key: Some("3044020100043d".into()),
        ..Default::default()
    };
    assert!(discovery::chat_history_item_media(&item, &addressless)
        .unwrap()
        .is_empty());

    // An address off the WeCom file host is not offered.
    let off_host = content.replace("wwfile.work.weixin.qq.com", "files.example.com");
    let (item, media) = crate::chat_history::item_media(&off_host, "0").unwrap();
    assert!(discovery::chat_history_item_media(&item, &media).is_err());
}
