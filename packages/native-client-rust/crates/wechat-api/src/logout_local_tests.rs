//! `POST /auth/logout-local` answers once the account's running work is over.
use super::*;
use axum::{body::Body, http::Request};
use std::time::Duration;
use tower::ServiceExt;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

#[tokio::test(flavor = "current_thread")]
async fn a_local_sign_out_answers_after_a_running_profile_save() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    // A pass that applies synced changes to the profile holds this lock.
    let saving = core.lock_account("one").await.unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/v1/accounts/one/auth/logout-local")
        .header("authorization", format!("Bearer {OWNER}"))
        .body(Body::empty())
        .unwrap();
    let mut answer = tokio::spawn(app.oneshot(request));
    // The sign-out takes effect at once, but the answer has to wait.
    while !answer.is_finished() && core.store.runtime("one", "logged-out").unwrap().is_none() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let early = tokio::time::timeout(Duration::from_millis(300), &mut answer).await;
    assert!(early.is_err(), "signed out while a save was running");
    drop(saving);
    let answer = answer.await.unwrap().unwrap();
    assert_eq!(answer.status(), 200);
    let body = axum::body::to_bytes(answer.into_body(), 4096)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["state"], "logged_out");
    assert!(body.get("workStillRunning").is_none(), "{body}");
}
