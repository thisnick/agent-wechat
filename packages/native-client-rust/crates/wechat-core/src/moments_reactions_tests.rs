//! Likes, unlikes, comment deletions and comment jobs.
use super::*;
use crate::moments_comments::MomentCommentInput;
use crate::moments_sync::tests::{fixture, post, MomentsLab, OWN};
use crate::moments_types::MomentCommentResult;
use wechat_protocol::moments::SnsCommentInfo;
use wechat_store::MomentCommentPhase;

const BIG: u64 = 1 << 63;

fn own_comment(id: i32, text: &str) -> SnsCommentInfo {
    SnsCommentInfo {
        username: OWN.into(),
        nickname: "Self".into(),
        kind: 2,
        content: text.into(),
        create_time: 1_790_000_200,
        comment_id: id,
        ..Default::default()
    }
}

fn like(username: &str) -> SnsCommentInfo {
    SnsCommentInfo {
        username: username.into(),
        kind: 1,
        create_time: 1_790_000_100,
        ..Default::default()
    }
}

/// Store `object` as the profile's copy of the post.
async fn store(core: &Arc<Core>, object: SnsObject) {
    let _held = core.lock_account("one").await.unwrap();
    core.store_moment_object("one", OWN, object).unwrap();
}

fn sent(lab: &MomentsLab) -> Vec<MomentsRequest> {
    lab.asked()
        .into_iter()
        .filter(|r| matches!(r, MomentsRequest::Comment(_) | MomentsRequest::ObjectOp(..)))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_like_sends_the_author_and_stores_the_reply_post() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    store(&core, post(BIG + 1, "wxid_author")).await;
    let mut liked = post(BIG + 1, "wxid_author");
    liked.like_flag = 1;
    liked.likes = vec![like(OWN)];
    *lab.comment.lock().unwrap() = Some(Ok(Some(liked)));
    let moment = core
        .like_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    assert!(moment.liked_by_me);
    let requests = sent(&lab);
    let [MomentsRequest::Comment(request)] = requests.as_slice() else {
        panic!("one like expected");
    };
    assert_eq!(request.kind, CommentKind::Like);
    assert_eq!(request.author, "wxid_author");
    assert!(request.content.is_empty() && request.reply.is_none());
    assert!(request.client_id.starts_with(&format!(
        "sns_comment:{}_{}_",
        BIG + 1,
        request.create_time
    )));
    // Liking again sends the like again, as the official client does: the
    // stored post may be out of date.
    let mut liked = post(BIG + 1, "wxid_author");
    liked.likes = vec![like(OWN)];
    *lab.comment.lock().unwrap() = Some(Ok(Some(liked)));
    core.like_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    assert_eq!(sent(&lab).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlike_and_a_deletion_remove_the_entry_only_after_wechat_accepts() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let mut object = post(BIG + 1, OWN);
    object.like_flag = 1;
    object.likes = vec![like(OWN), like("wxid_friend")];
    let mut friend = own_comment(8, "theirs");
    friend.username = "wxid_friend".into();
    // Comment 9 shares its 32-bit ID with comment 500, which has a 64-bit ID;
    // comment 77 has only a 64-bit ID.
    let mut shared = own_comment(9, "shared");
    shared.comment_id2 = 500;
    let mut wide = own_comment(0, "wide");
    wide.comment_id2 = 77;
    object.comments = vec![
        own_comment(9, "first"),
        own_comment(41, "second"),
        friend,
        shared,
        wide,
    ];
    // WeChat still has this own post: a read of it by ID (which asks WeChat
    // whether an own post no list holds was deleted) finds it.
    lab.posts.lock().unwrap().insert(BIG + 1, object.clone());
    store(&core, object).await;
    let id = (BIG + 1).to_string();
    // A refused unlike changes nothing.
    *lab.object_op.lock().unwrap() = Some(-1);
    let error = core.unlike_moment("one", &id).await.unwrap_err();
    assert!(codes::MOMENTS_REJECTED.is_in(&error));
    assert!(core.moment("one", &id, false).await.unwrap().liked_by_me);
    *lab.object_op.lock().unwrap() = None;
    let moment = core.unlike_moment("one", &id).await.unwrap();
    assert!(!moment.liked_by_me);
    assert_eq!(moment.likes.len(), 1);
    // Unliking again sends the unlike again.
    core.unlike_moment("one", &id).await.unwrap();
    assert_eq!(sent(&lab).len(), 3);
    let moment = core.delete_moment_comment("one", &id, "41").await.unwrap();
    let left: Vec<_> = moment.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(left, ["9", "8", "500", "77"]);
    let requests = sent(&lab);
    assert!(matches!(
        requests.last(),
        Some(MomentsRequest::ObjectOp(
            _,
            ObjectOp::DeleteComment { comment_id: 41 }
        ))
    ));
    // Deleting comment 9 leaves comment 500, which shares its 32-bit ID.
    let moment = core.delete_moment_comment("one", &id, "9").await.unwrap();
    let left: Vec<_> = moment.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(left, ["8", "500", "77"]);
    // A comment without a 32-bit ID can't be named in the request.
    let error = core
        .delete_moment_comment("one", &id, "77")
        .await
        .unwrap_err();
    assert!(codes::MOMENT_COMMENT_NOT_DELETABLE.is(&error));
    // Another account's comment, or one that is not there, is refused first.
    let error = core
        .delete_moment_comment("one", &id, "8")
        .await
        .unwrap_err();
    assert!(codes::MOMENT_COMMENT_NOT_OWN.is(&error));
    let error = core
        .delete_moment_comment("one", &id, "41")
        .await
        .unwrap_err();
    assert!(codes::MOMENT_COMMENT_NOT_FOUND.is(&error));
    assert_eq!(sent(&lab).len(), 5);
}

fn input(text: &str, reply_to: Option<&str>) -> MomentCommentInput {
    MomentCommentInput {
        text: text.into(),
        reply_to: reply_to.map(str::to_owned),
    }
}

/// Wait for a comment job to leave queued and running.
async fn settled(core: &Arc<Core>, id: &str) -> wechat_store::StoredMomentComment {
    for _ in 0..400 {
        let record = core.store.moment_comment("one", id).unwrap();
        if !matches!(
            record.phase,
            MomentCommentPhase::Queued | MomentCommentPhase::Submitting
        ) {
            return record;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the comment job did not settle");
}

fn result(op: &wechat_store::Operation) -> MomentCommentResult {
    serde_json::from_value(op.result.clone()).unwrap()
}

/// The result of the job under `key` once its new comment can be read from
/// the stored post, which is written just after the job is recorded as
/// succeeded.
async fn with_comment(core: &Arc<Core>, id: &str, text: &str, key: &str) -> MomentCommentResult {
    for _ in 0..400 {
        let op = core
            .comment_moment("one", id, input(text, None), Some(key))
            .await
            .unwrap();
        if result(&op).comment.is_some() {
            return result(&op);
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the new comment was not stored");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_job_keeps_its_key_client_id_and_new_comment() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    store(&core, post(BIG + 1, "wxid_author")).await;
    let mut commented = post(BIG + 1, "wxid_author");
    commented.comments = vec![own_comment(42, "hello")];
    *lab.comment.lock().unwrap() = Some(Ok(Some(commented)));
    let id = (BIG + 1).to_string();
    let op = core
        .comment_moment("one", &id, input("hello", None), Some("key-1"))
        .await
        .unwrap();
    assert_eq!(op.kind, "moment_comment");
    let record = settled(&core, &op.id).await;
    assert_eq!(record.phase, MomentCommentPhase::Succeeded);
    assert!(record
        .client_id
        .starts_with(&format!("sns_comment:{}_", BIG + 1)));
    // The same key returns the same job, now with the new comment.
    let again = core
        .comment_moment("one", &id, input("hello", None), Some("key-1"))
        .await
        .unwrap();
    assert_eq!(again.id, op.id);
    let done = with_comment(&core, &id, "hello", "key-1").await;
    assert_eq!(done.remote_outcome, crate::MomentCommentOutcome::Accepted);
    assert_eq!(done.comment_id.as_deref(), Some("42"));
    assert_eq!(done.comment.unwrap().text, "hello");
    // The comment was sent once, with the job's client ID.
    let requests = sent(&lab);
    let [MomentsRequest::Comment(request)] = requests.as_slice() else {
        panic!("one comment expected");
    };
    assert_eq!(request.client_id, record.client_id);
    assert_eq!(
        (request.kind, request.content.as_str()),
        (CommentKind::Comment, "hello")
    );
    // Another body under the same key conflicts.
    let error = core
        .comment_moment("one", &id, input("other", None), Some("key-1"))
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_without_a_key_is_its_own_job_and_sent_once() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    store(&core, post(BIG + 1, "wxid_author")).await;
    let id = (BIG + 1).to_string();
    let mut jobs = Vec::new();
    for comment_id in [42, 43] {
        let mut commented = post(BIG + 1, "wxid_author");
        commented.comments = vec![own_comment(comment_id, "hello")];
        *lab.comment.lock().unwrap() = Some(Ok(Some(commented)));
        let op = core
            .comment_moment("one", &id, input("hello", None), None)
            .await
            .unwrap();
        let record = settled(&core, &op.id).await;
        assert_eq!(record.phase, MomentCommentPhase::Succeeded);
        jobs.push(op.id);
    }
    // Two requests without a key are two jobs, each sent once: the caller
    // that repeats one accepts a second comment.
    assert_ne!(jobs[0], jobs[1]);
    assert_eq!(sent(&lab).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_comment_without_a_readable_post_reads_the_post_again() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let mut before = post(BIG + 1, "wxid_author");
    before.comments = vec![own_comment(41, "hello")];
    store(&core, before.clone()).await;
    // Accepted, but the reply holds no post; the post read again holds the
    // earlier comment with the same text and the new one.
    *lab.comment.lock().unwrap() = Some(Ok(None));
    let mut after = before;
    after.comments.push(own_comment(42, "hello"));
    lab.posts.lock().unwrap().insert(BIG + 1, after);
    let id = (BIG + 1).to_string();
    let op = core
        .comment_moment("one", &id, input("hello", None), Some("key-read-back"))
        .await
        .unwrap();
    assert_eq!(
        settled(&core, &op.id).await.phase,
        MomentCommentPhase::Succeeded
    );
    let done = with_comment(&core, &id, "hello", "key-read-back").await;
    assert_eq!(done.comment_id.as_deref(), Some("42"));
    assert_eq!(done.comment.unwrap().text, "hello");
    let reads = lab
        .asked()
        .iter()
        .filter(|r| matches!(r, MomentsRequest::ObjectDetail(_)))
        .count();
    assert_eq!(reads, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncertain_comment_needs_review_and_is_never_resent() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    store(&core, post(BIG + 1, "wxid_author")).await;
    // The lab drops the connection after the comment was sent.
    let id = (BIG + 1).to_string();
    let op = core
        .comment_moment("one", &id, input("hello", None), Some("key-2"))
        .await
        .unwrap();
    let record = settled(&core, &op.id).await;
    assert_eq!(record.phase, MomentCommentPhase::NeedsReview);
    assert_eq!(
        result(&record.operation).remote_outcome,
        crate::MomentCommentOutcome::Unknown
    );
    // Repeating the key returns the job and sends nothing.
    core.comment_moment("one", &id, input("hello", None), Some("key-2"))
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(sent(&lab).len(), 1);
    // A refused comment fails.
    *lab.comment.lock().unwrap() = Some(Err(-1));
    let op = core
        .comment_moment("one", &id, input("again", None), Some("key-3"))
        .await
        .unwrap();
    let record = settled(&core, &op.id).await;
    assert_eq!(record.phase, MomentCommentPhase::Failed);
    assert_eq!(
        result(&record.operation).remote_outcome,
        crate::MomentCommentOutcome::Rejected
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_to_a_stranger_is_refused_before_any_request() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let mut object = post(BIG + 1, "wxid_author");
    let mut stranger = own_comment(7, "hi");
    stranger.username = "wxid_stranger".into();
    object.comments = vec![stranger, own_comment(9, "mine")];
    store(&core, object).await;
    let id = (BIG + 1).to_string();
    let error = core
        .comment_moment("one", &id, input("hello", Some("7")), Some("key-4"))
        .await
        .unwrap_err();
    assert!(codes::MOMENT_REPLY_NOT_ALLOWED.is(&error));
    let error = core
        .comment_moment("one", &id, input("hello", Some("99")), Some("key-5"))
        .await
        .unwrap_err();
    assert!(codes::MOMENT_COMMENT_NOT_FOUND.is(&error));
    assert!(sent(&lab).is_empty());
    // Replying to one's own comment is sent with the target's details.
    *lab.comment.lock().unwrap() = Some(Ok(None));
    let op = core
        .comment_moment("one", &id, input("reply", Some("9")), Some("key-6"))
        .await
        .unwrap();
    settled(&core, &op.id).await;
    let requests = sent(&lab);
    let [MomentsRequest::Comment(request)] = requests.as_slice() else {
        panic!("one reply expected");
    };
    let target = request.reply.as_ref().unwrap();
    assert_eq!((target.comment_id, target.username.as_str()), (9, OWN));
    assert!(request.client_id.ends_with('9'));
    // A comment job is handed to WeChat at once: it cannot be cancelled.
    let error = core.cancel_operation("one", &op.id).unwrap_err();
    assert!(codes::OPERATION_CANNOT_CANCEL.is(&error));
    assert_eq!(
        core.store.moment_comment("one", &op.id).unwrap().phase,
        MomentCommentPhase::Succeeded
    );
    for bad in [input(" ", None), input("x", Some("nine"))] {
        let error = core
            .comment_moment("one", &id, bad, Some("key-7"))
            .await
            .unwrap_err();
        assert!(codes::INVALID_MOMENTS_REQUEST.is(&error));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_that_cannot_be_sent_is_refused_before_a_job_exists() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    // A post whose author is not an ordinary WeChat ID.
    store(&core, post(BIG + 1, "bad author")).await;
    let error = core
        .comment_moment(
            "one",
            &(BIG + 1).to_string(),
            input("hello", None),
            Some("key-8"),
        )
        .await
        .unwrap_err();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&error));
    assert!(core
        .store
        .moment_comment_by_key("one", "key-8", None)
        .unwrap()
        .is_none());
    assert!(sent(&lab).is_empty());
}

#[path = "moments_reactions_sign_out_tests.rs"]
mod sign_out;
