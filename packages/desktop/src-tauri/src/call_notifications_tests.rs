use super::*;
use crate::notification_sound::{ActiveCallAlert, CallAlertAudio, PostedCallNotification};
use tokio_util::sync::CancellationToken;

fn posted(audio: CallAlertAudio) -> PostedCallNotification {
    PostedCallNotification {
        alert: ActiveCallAlert::dummy_for_test(),
        audio,
    }
}

#[test]
fn call_alerts_are_suppressed_when_window_is_focused_or_account_muted() {
    assert!(!should_post_call_alert(true, true));
    assert!(!should_post_call_alert(false, false));
    assert!(!should_post_call_alert(false, true));
    assert!(should_post_call_alert(true, false));
}

#[test]
fn call_observer_backoff_retries_with_bounded_delay() {
    assert_eq!(call_observer_reject_backoff(401), Duration::from_secs(30));
    assert_eq!(call_observer_reject_backoff(403), Duration::from_secs(30));
    assert_eq!(call_observer_reject_backoff(404), Duration::from_secs(60));
    assert_eq!(call_observer_reject_backoff(501), Duration::from_secs(60));
    assert_eq!(call_observer_reject_backoff(503), Duration::from_secs(5));
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(15)),
        Duration::from_secs(30)
    );
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(30)),
        Duration::from_secs(60)
    );
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(60)),
        Duration::from_secs(60)
    );
}

#[test]
fn conference_tracker_seeds_initial_invitations_and_deduplicates_by_revision() {
    let inv1 = CallConferenceInvitation {
        invitation_id: "inv-1".into(),
        revision: 1,
        group_id: "room@chatroom".into(),
        caller_id: "alice".into(),
    };
    let inv2 = CallConferenceInvitation {
        invitation_id: "inv-2".into(),
        revision: 1,
        group_id: "room2@chatroom".into(),
        caller_id: "bob".into(),
    };
    let inv2_rev2 = CallConferenceInvitation {
        revision: 2,
        ..inv2.clone()
    };
    let mut tracker = ConferenceTracker::default();
    tracker.seed(std::slice::from_ref(&inv1));
    assert!(tracker.take_fresh(std::slice::from_ref(&inv1)).is_empty());
    assert_eq!(tracker.take_fresh(&[inv1.clone(), inv2.clone()]).len(), 1);
    assert!(tracker.take_fresh(&[inv1.clone(), inv2.clone()]).is_empty());
    assert_eq!(tracker.take_fresh(&[inv1, inv2_rev2]).len(), 1);
}

#[test]
fn unfocused_offer_enters_pending_before_os_alert_posts_and_stays_os_owned() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    store.set_observer_ready("acct-1", true);

    // Synchronously preparing the offer while unfocused puts the WebView into Pending
    // so WebAudio never double-rings at T=0 ms while listen_calls posts the OS alert.
    let before_post = store.prepare_incoming_offer("acct-1", "call-1");
    assert_eq!(
        before_post,
        AccountCallAudioDirective {
            call_id: Some("call-1".into()),
            mode: CallAlertMode::Pending,
        }
    );

    // macOS bundled WAV / Windows looping toast resolves to OsOwned (no handoff timer).
    assert!(store.store_alert(
        "acct-1".into(),
        "call-1".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-1".into()),
            mode: CallAlertMode::Os,
        }
    );

    // Gaining focus immediately clears OS alerts and returns ownership to the app.
    let cleared = store.set_window_focused(true);
    assert_eq!(cleared.len(), 1);
    for item in cleared {
        item.clear();
    }
    assert_eq!(store.alert_count("acct-1"), 0);
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
}

#[test]
fn disabling_notification_sound_silences_unfocused_background_but_focused_stays_app() {
    let store = CallAlertStore::new(CancellationToken::new(), true, false);
    // Focused window always stays App so the incoming banner's mute toggle controls it.
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );

    // Unfocused with notification sound disabled -> Silent (silences both OS and WebAudio).
    let _ = store.set_window_focused(false);
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-9"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::Silent,
        }
    );

    // Returning to focus resumes App ownership.
    let _ = store.set_window_focused(true);
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
}

#[test]
fn linux_daemon_without_sound_capability_hands_off_immediately_without_reentering_pending() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    store.set_observer_ready("acct-1", true);

    // Case A: listen_calls posts visual alert with HandOffToApp BEFORE calls_actor prepares.
    assert!(store.store_alert(
        "acct-1".into(),
        "call-linux".into(),
        true,
        posted(CallAlertAudio::HandOffToApp),
        false,
    ));
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-linux"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
    assert_eq!(store.alert_count("acct-1"), 1);

    // Case B: calls_actor enters Pending first, then listen_calls fails/hands off.
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-fail"),
        AccountCallAudioDirective {
            call_id: Some("call-fail".into()),
            mode: CallAlertMode::Pending,
        }
    );
    store.mark_offer_handed_off("acct-1", "call-fail");
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
}

#[tokio::test]
async fn oneshot_os_alert_hands_off_to_app_while_preserving_visual_alert_handle() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    let mut rx = store.subscribe();

    // Focus gained during store rejects the alert immediately.
    assert!(!store.store_alert(
        "acct-1".into(),
        "call-raced".into(),
        true,
        posted(CallAlertAudio::OsOneShot(Duration::from_millis(20))),
        true,
    ));
    assert_eq!(store.alert_count("acct-1"), 0);

    // Unfocused one-shot OS alert starts in Os mode, then transitions to App after clip.
    let _ = store.set_window_focused(false);
    assert!(store.store_alert(
        "acct-1".into(),
        "call-2".into(),
        true,
        posted(CallAlertAudio::OsOneShot(Duration::from_millis(20))),
        false,
    ));
    assert_eq!(
        rx.borrow_and_update().directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-2".into()),
            mode: CallAlertMode::Os,
        }
    );

    tokio::time::timeout(Duration::from_secs(1), rx.changed())
        .await
        .expect("one-shot handoff timer should fire")
        .expect("watch sender alive");
    assert_eq!(
        rx.borrow_and_update().directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
    assert_eq!(
        store.alert_count("acct-1"),
        1,
        "visual notification handle must remain tracked after one-shot audio finishes"
    );
}

#[test]
fn conference_alerts_are_tracked_independently_of_direct_offers_and_cleared_when_stale() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);

    assert!(store.store_alert(
        "acct-1".into(),
        "direct-1".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert!(store.store_alert(
        "acct-1".into(),
        "inv-1".into(),
        false,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert!(store.store_alert(
        "acct-1".into(),
        "inv-2".into(),
        false,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(store.alert_count("acct-1"), 3);

    // Clearing stale conferences removes inv-1 while keeping inv-2 and direct-1.
    store.clear_stale_conferences("acct-1", &["inv-2"]);
    assert_eq!(store.alert_count("acct-1"), 2);
    assert_eq!(store.directive_for("acct-1").mode, CallAlertMode::Os);

    // Clearing direct alerts leaves active conference alert inv-2 intact.
    store.clear_direct_alerts("acct-1");
    assert_eq!(store.alert_count("acct-1"), 1);
    assert_eq!(store.directive_for("acct-1").mode, CallAlertMode::App);

    // Clearing all account alerts removes the remaining conference alert.
    store.clear_account_alerts("acct-1");
    assert_eq!(store.alert_count("acct-1"), 0);
}

#[test]
fn clearing_other_direct_alerts_preserves_pending_hold_for_current_offer() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    store.set_observer_ready("acct-1", true);

    assert!(store.store_alert(
        "acct-1".into(),
        "call-old".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-new"),
        AccountCallAudioDirective {
            call_id: Some("call-new".into()),
            mode: CallAlertMode::Pending,
        }
    );
    // Published policy must immediately expose Pending(call-new) over stale call-old
    // so WebAudio does not start at T=0 ms before clear_other_direct_alerts runs.
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-new".into()),
            mode: CallAlertMode::Pending,
        }
    );

    // A late store_alert for call-old must not clear the pending hold for call-new.
    assert!(store.store_alert(
        "acct-1".into(),
        "call-old".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-new".into()),
            mode: CallAlertMode::Pending,
        }
    );

    store.clear_other_direct_alerts("acct-1", "call-new");
    assert_eq!(store.alert_count("acct-1"), 0);
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-new".into()),
            mode: CallAlertMode::Pending,
        },
        "pending hold for call-new must survive clearing call-old before show_call completes"
    );
}

#[test]
fn store_alert_rejects_inflight_sound_or_account_disable_and_keeps_observer_separate() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);

    // Enabling account notifications without a live observer never enters Pending.
    let _ = store.set_account_notifications("acct-1", true);
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-no-observer"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );

    // Disabling notification sound mid-flight rejects a sounding OS alert.
    store.set_observer_ready("acct-1", true);
    let _ = store.set_sound_settings(true, false);
    assert!(!store.store_alert(
        "acct-1".into(),
        "call-midflight-sound".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(store.alert_count("acct-1"), 0);

    // Re-enable sound and store alerts for acct-1 and acct-2; disabling acct-1
    // clears only acct-1 alerts and prevents Pending until re-enabled.
    let _ = store.set_sound_settings(true, true);
    assert!(store.store_alert(
        "acct-1".into(),
        "direct-1".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert!(store.store_alert(
        "acct-2".into(),
        "direct-2".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    let cleared = store.set_account_notifications("acct-1", false);
    assert_eq!(cleared.len(), 1);
    for item in cleared {
        item.clear();
    }
    assert_eq!(store.alert_count("acct-1"), 0);
    assert_eq!(store.alert_count("acct-2"), 1);
    assert!(!store.store_alert(
        "acct-1".into(),
        "direct-disabled".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "direct-disabled"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
}

#[test]
fn clear_direct_alert_scopes_to_one_call_without_clearing_conferences_or_newer_offers() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    store.set_observer_ready("acct-1", true);

    assert!(store.store_alert(
        "acct-1".into(),
        "conf-1".into(),
        false,
        posted(CallAlertAudio::OsOwned),
        false,
    ));
    assert!(store.store_alert(
        "acct-1".into(),
        "call-new".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));

    // Late terminal state for call-old leaves call-new and conf-1 intact.
    store.clear_direct_alert("acct-1", "call-old");
    assert_eq!(store.alert_count("acct-1"), 2);
    assert_eq!(
        store.directive_for("acct-1"),
        AccountCallAudioDirective {
            call_id: Some("call-new".into()),
            mode: CallAlertMode::Os,
        }
    );

    // Clearing call-new removes only call-new while keeping conf-1 intact.
    store.clear_direct_alert("acct-1", "call-new");
    assert_eq!(store.alert_count("acct-1"), 1);
    assert_eq!(store.directive_for("acct-1").mode, CallAlertMode::App);
}

#[test]
fn focus_then_blur_keeps_existing_offer_handed_off_without_reentering_pending() {
    let store = CallAlertStore::new(CancellationToken::new(), true, true);
    let _ = store.set_window_focused(false);
    store.set_observer_ready("acct-1", true);

    assert!(store.store_alert(
        "acct-1".into(),
        "call-1".into(),
        true,
        posted(CallAlertAudio::OsOwned),
        false,
    ));

    // User focuses the window (draining the OS alert) and then leaves the window
    // while the same offer is still ringing.
    let cleared = store.set_window_focused(true);
    assert_eq!(cleared.len(), 1);
    for item in cleared {
        item.clear();
    }
    let _ = store.set_window_focused(false);

    // Resent Offered broadcasts for call-1 must stay in App mode instead of
    // re-entering Pending for 1.5 s (since listen_calls already posted call-1).
    assert_eq!(
        store.prepare_incoming_offer("acct-1", "call-1"),
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    );
}
