//! Use the scripted Favorites profile to exercise the durable forward queue without a network.
use super::*;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uncached_note_fails_once_and_reusing_the_key_cannot_redirect_it() {
    let (_temp, core, _server) = fixture(18, stored_note(2, OTHER_DEVICE, ""), vec![]).await;
    let forwards = core.forwards("one");
    let submit = |peer: &str| forwards.send_note("same-key", NOTE_ID, peer.to_owned());
    let accepted = submit("filehelper").await.unwrap();
    let finished = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let op = core.store.operation("one", &accepted.id).unwrap();
            if !matches!(op.state.as_str(), "queued" | "running") {
                break op;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(finished.state, "failed");
    assert_eq!(submit("filehelper").await.unwrap().id, accepted.id);
    let conflict = submit("other").await.unwrap_err();
    assert!(wechat_error::codes::IDEMPOTENCY_CONFLICT.is_in(&conflict));
}
