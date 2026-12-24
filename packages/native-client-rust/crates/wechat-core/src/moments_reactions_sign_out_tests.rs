//! A like, unlike, comment or comment deletion whose session ended: WeChat may
//! have accepted it, but the profile is left as it was at the sign-out.
use super::*;
use crate::moments_sync::tests::{sign_out, sign_out_after_request};
use crate::MomentCommentOutcome;

const ID: u64 = BIG + 1;

/// The profile's copy of the post.
fn content(core: &Core) -> String {
    let reader = core.profile_reader_owned("one").unwrap();
    reader.moment_content(ID).unwrap().unwrap()
}

/// How many failed likes and comments the profile records.
fn failures(core: &Core) -> i64 {
    use base64::Engine as _;
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let directory = wechat_platform::private_tempdir("moments-errors-").unwrap();
    let exported = directory.path().join("keys.json");
    keys.write_new(&exported).unwrap();
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&exported).unwrap()).unwrap();
    let databases = value["databases"].as_array().unwrap();
    let sns = databases
        .iter()
        .find(|entry| entry["relativePath"] == "sns/sns.db")
        .unwrap();
    let key = base64::engine::general_purpose::STANDARD
        .decode(sns["rawPageKeyBase64"].as_str().unwrap())
        .unwrap();
    let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
    let db = rusqlite::Connection::open(location.root().join("db_storage/sns/sns.db")).unwrap();
    db.execute_batch(&format!(
        "PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;"
    ))
    .unwrap();
    db.query_row("SELECT count(*) FROM SnsErrorMessage", [], |r| r.get(0))
        .unwrap()
}

/// An own post this account likes and commented on.
fn own_post() -> SnsObject {
    let mut object = post(ID, OWN);
    object.like_flag = 1;
    object.likes = vec![like(OWN)];
    object.comments = vec![own_comment(41, "mine")];
    object
}

async fn start() -> (tempfile::TempDir, Arc<Core>, Arc<MomentsLab>) {
    let lab = Arc::new(MomentsLab::default());
    let (temporary, core) = fixture(lab.clone());
    lab.posts.lock().unwrap().insert(ID, own_post());
    store(&core, own_post()).await;
    (temporary, core, lab)
}

fn sign_out_during_request(core: &Arc<Core>, lab: &MomentsLab) {
    let core = core.clone();
    *lab.before_answer.lock().unwrap() = Some(Box::new(move || sign_out(&core)));
}

/// The post as another person's like changed it.
fn changed() -> SnsObject {
    let mut object = own_post();
    object.likes.push(like("wxid_friend"));
    object
}

#[derive(Clone, Copy)]
enum Change {
    Like,
    Unlike,
    DeleteComment,
}

async fn change(core: &Arc<Core>, change: Change) -> Result<Moment> {
    let id = ID.to_string();
    match change {
        Change::Like => core.like_moment("one", &id).await,
        Change::Unlike => core.unlike_moment("one", &id).await,
        Change::DeleteComment => core.delete_moment_comment("one", &id, "41").await,
    }
}

async fn stores_nothing_after_a_sign_out(which: Change) {
    // While the request is out.
    let (_temporary, core, lab) = start().await;
    let before = content(&core);
    *lab.comment.lock().unwrap() = Some(Ok(Some(changed())));
    sign_out_during_request(&core, &lab);
    let error = change(&core, which).await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    assert!(content(&core) == before, "stored after a sign-out");
    assert_eq!(sent(&lab).len(), 1);
    // As soon as the request gives the account back.
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Ok(Some(changed())));
    let at_sign_out = sign_out_after_request(&core, &lab, content);
    let _ = change(&core, which).await;
    let at_sign_out = at_sign_out.await.unwrap();
    assert!(content(&core) == at_sign_out, "stored after a sign-out");
    assert_eq!(sent(&lab).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_like_stores_nothing_after_a_sign_out() {
    stores_nothing_after_a_sign_out(Change::Like).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlike_stores_nothing_after_a_sign_out() {
    stores_nothing_after_a_sign_out(Change::Unlike).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_deletion_stores_nothing_after_a_sign_out() {
    stores_nothing_after_a_sign_out(Change::DeleteComment).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_like_is_not_recorded_after_a_sign_out() {
    // While the request is out.
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Err(-1));
    sign_out_during_request(&core, &lab);
    let error = change(&core, Change::Like).await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    assert_eq!(failures(&core), 0);
    // As soon as the request gives the account back.
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Err(-1));
    let error = change(&core, Change::Like).await.unwrap_err();
    assert!(codes::MOMENTS_REJECTED.is_in(&error), "{error:#}");
    assert_eq!(failures(&core), 1);
    *lab.comment.lock().unwrap() = Some(Err(-1));
    let at_sign_out = sign_out_after_request(&core, &lab, failures);
    let _ = change(&core, Change::Like).await;
    assert_eq!(failures(&core), at_sign_out.await.unwrap());
}

/// Wait until what a job writes after it settled, or after a sign-out, would be
/// written.
async fn written() {
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
}

/// Comment, wait for the job to settle and for what may follow it, and return
/// the phase and outcome it recorded.
async fn comment(core: &Arc<Core>) -> (MomentCommentPhase, MomentCommentResult) {
    let id = ID.to_string();
    let op = core
        .comment_moment("one", &id, input("hello", None), Some("key"))
        .await
        .unwrap();
    settled(core, &op.id).await;
    written().await;
    let record = core.store.moment_comment("one", &op.id).unwrap();
    (record.phase, result(&record.operation))
}

/// The post with the new comment.
fn commented() -> SnsObject {
    let mut object = own_post();
    object.comments.push(own_comment(42, "hello"));
    object
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_comment_stays_accepted_and_stores_nothing_after_a_sign_out() {
    // While the request is out.
    let (_temporary, core, lab) = start().await;
    let before = content(&core);
    *lab.comment.lock().unwrap() = Some(Ok(Some(commented())));
    sign_out_during_request(&core, &lab);
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Succeeded);
    assert_eq!(done.remote_outcome, MomentCommentOutcome::Accepted);
    assert_eq!(done.comment_id.as_deref(), Some("42"));
    assert!(content(&core) == before, "stored after a sign-out");
    assert_eq!(sent(&lab).len(), 1);
    // As soon as the request gives the account back.
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Ok(Some(commented())));
    let at_sign_out = sign_out_after_request(&core, &lab, content);
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Succeeded);
    assert_eq!(done.remote_outcome, MomentCommentOutcome::Accepted);
    let at_sign_out = at_sign_out.await.unwrap();
    written().await;
    assert!(content(&core) == at_sign_out, "stored after a sign-out");
    assert_eq!(sent(&lab).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_comment_stays_refused_and_records_nothing_after_a_sign_out() {
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Err(-1));
    sign_out_during_request(&core, &lab);
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Failed);
    assert_eq!(done.remote_outcome, MomentCommentOutcome::Rejected);
    assert_eq!(failures(&core), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commented_post_read_again_is_not_stored_after_a_sign_out() {
    let (_temporary, core, lab) = start().await;
    *lab.comment.lock().unwrap() = Some(Ok(None));
    lab.posts.lock().unwrap().insert(ID, commented());
    let at_sign_out = sign_out_after_request(&core, &lab, content);
    *lab.before_read.lock().unwrap() = lab.before_answer.lock().unwrap().take();
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Succeeded);
    assert_eq!(done.remote_outcome, MomentCommentOutcome::Accepted);
    let at_sign_out = at_sign_out.await.unwrap();
    written().await;
    assert!(content(&core) == at_sign_out, "stored after a sign-out");
    assert_eq!(sent(&lab).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commented_post_read_again_during_a_sign_out_is_not_stored() {
    let (_temporary, core, lab) = start().await;
    let before = content(&core);
    *lab.comment.lock().unwrap() = Some(Ok(None));
    lab.posts.lock().unwrap().insert(ID, commented());
    sign_out_during_request(&core, &lab);
    *lab.before_read.lock().unwrap() = lab.before_answer.lock().unwrap().take();
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Succeeded);
    assert_eq!(done.comment_id, None);
    assert!(content(&core) == before, "stored after a sign-out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commented_post_is_not_read_again_after_a_sign_out() {
    let (_temporary, core, lab) = start().await;
    let before = content(&core);
    *lab.comment.lock().unwrap() = Some(Ok(None));
    lab.posts.lock().unwrap().insert(ID, commented());
    sign_out_during_request(&core, &lab);
    let (phase, done) = comment(&core).await;
    assert_eq!(phase, MomentCommentPhase::Succeeded);
    assert_eq!(done.remote_outcome, MomentCommentOutcome::Accepted);
    assert!(content(&core) == before, "stored after a sign-out");
    let read = |r: &MomentsRequest| matches!(r, MomentsRequest::ObjectDetail(_));
    assert!(!lab.asked().iter().any(read), "read after a sign-out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_refused_here_is_not_recorded_after_a_sign_out() {
    let (_temporary, core, lab) = start().await;
    let mut object = own_post();
    let mut stranger = own_comment(7, "hi");
    stranger.username = "wxid_stranger".into();
    object.comments = vec![stranger];
    store(&core, object).await;
    core.store.put_runtime("one", "logged-out", b"1").unwrap();
    let error = core
        .comment_moment(
            "one",
            &ID.to_string(),
            input("hello", Some("7")),
            Some("key"),
        )
        .await
        .unwrap_err();
    assert!(codes::MOMENT_REPLY_NOT_ALLOWED.is(&error), "{error:#}");
    assert_eq!(failures(&core), 0);
    assert!(sent(&lab).is_empty());
}
