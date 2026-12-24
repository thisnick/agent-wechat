//! `POST /auth/logout-local` answers once the account's running work is over.
use super::*;
use axum::{body::Body, http::Request};
use std::{future::Future, task::Poll};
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
    let mut answer = Box::pin(app.oneshot(request));
    // New work is refused at once, but the answer has to wait.
    for _ in 0..100 {
        let early = std::future::poll_fn(|cx| Poll::Ready(answer.as_mut().poll(cx))).await;
        assert!(early.is_pending(), "signed out while a save was running");
        tokio::task::yield_now().await;
    }
    assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
    drop(saving);
    assert_eq!(answer.await.unwrap().status(), 200);
}
