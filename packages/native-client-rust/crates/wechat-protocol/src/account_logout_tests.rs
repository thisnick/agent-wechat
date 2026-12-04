//! The check that runs immediately before a logout is handed to transport.
use super::tests::client as new_client;
use super::*;

#[test]
fn logout_submission_check_marks_every_refusal_as_not_submitted() {
    let guard_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let reserve = |client: &NativeClient| client.prepare_logout().unwrap().exchange;
    let counted = |calls: &Arc<std::sync::atomic::AtomicUsize>| {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    };
    let idle = AtomicBool::new(false);

    // Nothing in the way: the application's guard runs once and the check passes.
    let client = new_client();
    check_logout_submission(&idle, &reserve(&client), counted(&guard_calls)).unwrap();
    assert_eq!(guard_calls.load(Ordering::SeqCst), 1);

    // The application's guard refuses.
    let client = new_client();
    let refused =
        check_logout_submission(&idle, &reserve(&client), || anyhow::bail!("local refusal"));
    assert!(refused.unwrap_err().is::<NativeRequestNotSubmitted>());

    // Another request is still in flight: the application's guard is not asked.
    let client = new_client();
    let (prior, _) = client.owned_account().unwrap().begin().unwrap();
    let busy = check_logout_submission(&idle, &reserve(&client), counted(&guard_calls));
    let busy = busy.unwrap_err();
    assert!(busy.is::<NativeRequestNotSubmitted>());
    assert_eq!(
        busy.root_cause().to_string(),
        "Logout is not the exclusive account operation"
    );
    drop(prior);

    // The waiter was cancelled: the application's guard is not asked.
    let client = new_client();
    let cancelled = check_logout_submission(
        &AtomicBool::new(true),
        &reserve(&client),
        counted(&guard_calls),
    );
    let cancelled = cancelled.unwrap_err();
    assert!(cancelled.is::<NativeRequestNotSubmitted>());
    assert_eq!(
        cancelled.root_cause().to_string(),
        "Account logout cancelled before submission"
    );
    assert_eq!(guard_calls.load(Ordering::SeqCst), 1);
}
