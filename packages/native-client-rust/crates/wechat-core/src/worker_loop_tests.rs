use super::*;

#[test]
fn worker_tick_schedule_covers_push_heartbeat_and_early_wake_branches() {
    let t0 = Instant::now();
    // No deadline yet allows an initial polling heartbeat.
    assert!(poll_heartbeat_due(None, t0));

    // Polling heartbeat arms the next deadline and honors shorter retry delays.
    let (delay, deadline) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: Some(30),
            retry_delay: None,
        },
        None,
        t0,
    );
    assert_eq!(delay, 30);
    assert_eq!(deadline, Some(t0 + Duration::from_secs(30)));
    assert!(!poll_heartbeat_due(deadline, t0 + Duration::from_secs(10)));
    assert!(poll_heartbeat_due(deadline, t0 + Duration::from_secs(30)));

    let (delay, deadline_with_retry) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: Some(30),
            retry_delay: Some(10),
        },
        None,
        t0,
    );
    assert_eq!(delay, 10);
    assert_eq!(deadline_with_retry, Some(t0 + Duration::from_secs(30)));

    // Early wake before the deadline keeps the deadline and sleeps the smaller
    // of remaining heartbeat time or retry delay (without overshooting deadline).
    let (delay, kept) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: None,
            retry_delay: None,
        },
        deadline,
        t0 + Duration::from_secs(12),
    );
    assert_eq!(delay, 18);
    assert_eq!(kept, deadline);

    let (delay, kept) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: None,
            retry_delay: Some(5),
        },
        deadline,
        t0 + Duration::from_secs(12),
    );
    assert_eq!(delay, 5);
    assert_eq!(kept, deadline);

    let (delay, kept) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: None,
            retry_delay: Some(25),
        },
        deadline,
        t0 + Duration::from_secs(20),
    );
    assert_eq!(delay, 10);
    assert_eq!(kept, deadline);

    // Sub-second remaining time clamps to 1s so the loop never busy-spins, and
    // once elapsed the next tick is allowed to send a polling heartbeat again.
    let (delay, kept) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: None,
            retry_delay: None,
        },
        deadline,
        t0 + Duration::from_millis(29_500),
    );
    assert_eq!(delay, 1);
    assert_eq!(kept, deadline);
    assert!(poll_heartbeat_due(
        kept,
        t0 + Duration::from_millis(29_500) + Duration::from_secs(delay)
    ));

    // Early wake with no armed deadline falls back to 5s.
    let (delay, kept) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: false,
            heartbeat_interval: None,
            retry_delay: None,
        },
        None,
        t0,
    );
    assert_eq!(delay, 5);
    assert_eq!(kept, None);

    // Push-connected ticks clear any polling deadline and clamp retry delay to 5s.
    let (delay, cleared) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: true,
            heartbeat_interval: None,
            retry_delay: None,
        },
        deadline,
        t0 + Duration::from_secs(5),
    );
    assert_eq!(delay, 5);
    assert_eq!(cleared, None);

    let (delay, cleared) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: true,
            heartbeat_interval: None,
            retry_delay: Some(2),
        },
        deadline,
        t0 + Duration::from_secs(5),
    );
    assert_eq!(delay, 2);
    assert_eq!(cleared, None);

    let (delay, cleared) = next_worker_tick_schedule(
        TickOutcome {
            push_connected: true,
            heartbeat_interval: None,
            retry_delay: Some(10),
        },
        deadline,
        t0 + Duration::from_secs(5),
    );
    assert_eq!(delay, 5);
    assert_eq!(cleared, None);
}
