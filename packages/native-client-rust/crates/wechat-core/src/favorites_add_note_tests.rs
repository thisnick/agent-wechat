//! Making a note of plain text against the scripted server: the body file is
//! looked up and uploaded before the add, a body the server already has is
//! not uploaded, each note is new, and a lost reply leaves the row pending.
//! All data is synthetic.
use super::*;
use wechat_protocol::favorites::{
    favorite_file_key, favorite_note_body_digest, favorite_note_html,
};

/// Makes a note of plain text through the entry point the API uses, so tests
/// exercise the same path as `POST /favorites` with `{"note": {"text": ...}}`.
trait AddNoteText {
    async fn add_favorite_note(&self, account: &str, text: &str) -> Result<FavoriteAdd>;
}

impl AddNoteText for Arc<Core> {
    async fn add_favorite_note(&self, account: &str, text: &str) -> Result<FavoriteAdd> {
        let input = crate::FavoriteNoteInput {
            text: Some(text.to_owned()),
            blocks: None,
        };
        self.add_favorite_note_input(account, &input).await
    }
}

/// The value of `attribute` on the first element that has it.
fn attribute(xml: &str, attribute: &str) -> String {
    let start = xml.find(&format!("{attribute}=\"")).unwrap() + attribute.len() + 2;
    xml[start..start + xml[start..].find('"').unwrap()].to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_body_is_uploaded_before_the_note_is_added() {
    let (_temporary, core, server) = fixture(vec![]);
    let text = "first line\n\nsecond & last";
    let added = core.add_favorite_note("one", text).await.unwrap();
    assert_eq!(
        (added.id, added.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );
    let request = &server.adds()[0];
    assert_eq!((request.item_type, request.source_type), (18, 6));
    assert_eq!(request.source_id.len(), 32);
    let body_id = attribute(&request.xml, "dataid");
    let html = favorite_note_html(text);
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let key = favorite_file_key(&body_id, &digest.full_md5, false);
    assert_eq!(
        server.sent()[..3],
        [
            Sent::Check(vec![format!("{body_id}0")]),
            Sent::Upload(FavoriteFileType::Image, key, html.len() as u32),
            Sent::Add(request.clone()),
        ]
    );
    // The state's device ID is 16 bytes; the note names its Base64.
    let device = wechat_protocol::favorites::favorite_note_device_id(&state().device.device_id);
    assert!(request.xml.starts_with(&format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>\
         <deviceid>{}</deviceid><source sourcetype=\"6\" sourceid=\"{}\">\
         <fromusr>synthetic_self</fromusr><createtime>",
        device.unwrap(),
        request.source_id
    )));
    assert!(request.xml.contains(&format!(
        "datasourceid=\"{}\" htmlid=\"WeNoteHtmlFile\"><datafmt>.htm</datafmt>\
         <datatitle>{body_id}.htm</datatitle><datadesc>{}B</datadesc>\
         <cdn_dataurl>uploaded-data</cdn_dataurl><cdn_datakey>",
        request.source_id,
        html.len()
    )));
    assert!(request.xml.contains(&format!(
        "<head256md5>{}</head256md5><fullmd5>{}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"",
        digest.head256md5,
        digest.full_md5,
        html.len()
    )));
    assert!(request
        .xml
        .ends_with("htmlid=\"-1\"><datadesc>first line\nsecond &amp; last\n</datadesc></dataitem></datalist></favitem>"));
    let rows = source_rows(&core, &request.source_id);
    assert_eq!((rows.len(), rows[0].id, rows[0].item_type), (1, 5, 18));
    assert!(request.client_id.starts_with(&rows[0].local_id.to_string()));

    // The same text again makes another note with its own IDs.
    core.add_favorite_note("one", text).await.unwrap();
    let adds = server.adds();
    assert_eq!(adds.len(), 2);
    assert_ne!(adds[0].source_id, adds[1].source_id);
    assert_ne!(attribute(&adds[1].xml, "dataid"), body_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_body_the_server_has_is_not_uploaded() {
    let (_temporary, core, server) = fixture(vec![]);
    server.find_all.store(true, Ordering::Release);
    core.add_favorite_note("one", "known").await.unwrap();
    let sent = server.sent();
    assert!(
        matches!(sent[..], [Sent::Check(_), Sent::Add(_), ..]),
        "{sent:?}"
    );
    let request = &server.adds()[0];
    assert!(request
        .xml
        .contains("<cdn_dataurl>found-thumb</cdn_dataurl><cdn_datakey>found-key</cdn_datakey>"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_whose_reply_is_lost_stays_pending() {
    let (_temporary, core, server) = fixture(vec![Answer::Lost]);
    let unconfirmed = core.add_favorite_note("one", "lost").await.unwrap();
    assert_eq!(
        (unconfirmed.id, unconfirmed.outcome),
        (None, FavoriteChangeOutcome::Unconfirmed)
    );
    let request = &server.adds()[0];
    let rows = source_rows(&core, &request.source_id);
    assert_eq!((rows.len(), rows[0].id), (1, 0));
    assert_eq!(rows[0].content, request.xml);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_whose_add_was_not_sent_leaves_no_row() {
    let (_temporary, core, server) = fixture(vec![Answer::NotSubmitted]);
    core.add_favorite_note("one", "never sent")
        .await
        .unwrap_err();
    let request = &server.adds()[0];
    assert!(source_rows(&core, &request.source_id).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn note_text_outside_the_editor_limits_is_refused_before_anything_is_sent() {
    let (_temporary, core, server) = fixture(vec![]);
    for text in [
        String::new(),
        "\n\n".into(),
        "a\0b".into(),
        "x".repeat(10_001),
    ] {
        let error = core.add_favorite_note("one", &text).await.unwrap_err();
        assert!(codes::INVALID_FAVORITE_TEXT.is(&error), "{error:#}");
    }
    assert!(server.sent().is_empty());
}
