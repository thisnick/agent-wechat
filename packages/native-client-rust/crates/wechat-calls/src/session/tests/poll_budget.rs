use super::*;
use std::cell::Cell;

struct RepeatingSyncTransport {
    auth: Vec<u8>,
    invite: Vec<u8>,
    first_sync: Vec<u8>,
    idle_sync: Vec<u8>,
    exit: Vec<u8>,
    sync_calls: Cell<u32>,
}

impl PersonalTransport for RepeatingSyncTransport {
    fn call_rpc(
        &self,
        _state: &mut AccountState,
        route: CallHostRoute,
        _request: &[u8],
    ) -> Result<Vec<u8>> {
        match route {
            CallHostRoute::AppAuth => Ok(self.auth.clone()),
            CallHostRoute::Invite => Ok(self.invite.clone()),
            CallHostRoute::LiveSync => {
                let n = self.sync_calls.get();
                self.sync_calls.set(n + 1);
                if n == 0 {
                    Ok(self.first_sync.clone())
                } else {
                    Ok(self.idle_sync.clone())
                }
            }
            CallHostRoute::Transfer => Ok(self.exit.clone()),
            other => bail!("unexpected route {other:?}"),
        }
    }
}

fn conference_create_reply() -> Vec<u8> {
    let (engine, channel) = capabilities_for_codec(17);
    let cap = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();
    let address = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let connection = p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap();
    let strategy = p::message(&[
        p::bytes(10, &[7; 32]),
        p::bytes(13, &cap),
        p::uint(14, 0),
        p::bytes(15, &connection),
    ])
    .unwrap();
    let roster = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &member("own", 0, 1)),
        p::bytes(2, &member("peer", 1, 1)),
    ])
    .unwrap();
    let client = p::message(&[
        p::bytes(1, &strategy),
        p::bytes(2, &roster),
        p::uint(5, 99),
        p::bytes(6, b"initial"),
    ])
    .unwrap();
    host_reply(
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, b"created-cloud"),
            p::bytes(5, &client),
            p::bytes(
                8,
                &p::message(&[p::bytes(1, b"peer"), p::uint(2, 0)]).unwrap(),
            ),
        ])
        .unwrap(),
    )
}

#[test]
fn personal_session_allows_over_4096_read_only_polls_while_keeping_mutating_cap() {
    let transport = RepeatingSyncTransport {
        auth: auth_reply(),
        invite: invite_reply(),
        first_sync: joined_sync(false),
        idle_sync: host_reply(&p::bytes(2, b"steady")),
        exit: exit_reply(),
        sync_calls: Cell::new(0),
    };
    let mut state = state();
    let mut session = NativePersonalSession::authenticate(
        &transport,
        &mut state,
        authority(),
        1,
        [9; 32],
        parameters(),
    )
    .unwrap();
    session
        .invite(
            &transport,
            &mut state,
            authority(),
            "peer",
            123,
            TaskIds { sdk: 1, host: 2 },
        )
        .unwrap();

    // Run 5,000 LiveSync polls (well above 4,096). host_tasks/sdk_tasks must not grow.
    let mut next_sdk = 2u32;
    let mut next_host = 3u32;
    for step in 0..5_000u32 {
        let progress = session
            .poll(
                &transport,
                &mut state,
                authority(),
                TaskIds {
                    sdk: next_sdk,
                    host: next_host,
                },
            )
            .unwrap();
        assert_eq!(progress, SyncProgress::MediaReady, "step {step}");
        next_sdk += 1;
        next_host += 1;
    }
    assert_eq!(transport.sync_calls.get(), 5_000);
    assert_eq!(session.host_tasks.len(), 2);
    assert_eq!(session.sdk_tasks.len(), 1);

    // Reusing an already-spent poll ID is rejected for both another poll and a mutating action.
    let reused = TaskIds {
        sdk: next_sdk - 1,
        host: next_host - 1,
    };
    assert!(session
        .poll(&transport, &mut state, authority(), reused)
        .is_err());
    assert!(session
        .exit(&transport, &mut state, authority(), reused, true)
        .is_err());
    // Reusing an earlier mutating task ID in poll is also rejected.
    assert!(session
        .poll(
            &transport,
            &mut state,
            authority(),
            TaskIds { sdk: 1, host: 2 }
        )
        .is_err());

    // Mutating actions still enforce the 4,096-entry ceiling in reserve().
    let saved_host = session.host_tasks.clone();
    let saved_sdk = session.sdk_tasks.clone();
    for id in 100_000..104_094u32 {
        session.host_tasks.insert(id);
        session.sdk_tasks.insert(id);
    }
    assert_eq!(session.host_tasks.len(), 4096);
    assert!(session
        .reserve(TaskIds {
            sdk: 200_000,
            host: 200_000
        })
        .is_err());
    session.host_tasks = saved_host;
    session.sdk_tasks = saved_sdk;

    // A clean mutating Exit still succeeds after 5,000 polls.
    session
        .exit(
            &transport,
            &mut state,
            authority(),
            TaskIds {
                sdk: next_sdk,
                host: next_host,
            },
            true,
        )
        .unwrap();
    assert_eq!(session.phase(), PersonalPhase::Finished);
}

#[test]
fn conference_session_allows_over_4096_read_only_polls_and_exits_cleanly() {
    let transport = RepeatingSyncTransport {
        auth: auth_reply(),
        invite: conference_create_reply(),
        first_sync: host_reply(&p::bytes(2, b"next")),
        idle_sync: host_reply(&p::bytes(2, b"steady")),
        exit: exit_reply(),
        sync_calls: Cell::new(0),
    };
    let mut state = state();
    let mut session = ConferenceSession::authenticate(
        &transport,
        &mut state,
        authority(),
        1,
        [9; 32],
        parameters(),
    )
    .unwrap();
    session
        .create(
            &transport,
            &mut state,
            authority(),
            ConferenceCreateTarget {
                group_id: "test@chatroom",
                invitees: &["peer".into()],
                invite_id: 123,
            },
            TaskIds { host: 2, sdk: 1 },
        )
        .unwrap();

    let mut next_sdk = 2u32;
    let mut next_host = 3u32;
    for _ in 0..5_000u32 {
        session
            .poll(
                &transport,
                &mut state,
                authority(),
                TaskIds {
                    sdk: next_sdk,
                    host: next_host,
                },
            )
            .unwrap();
        next_sdk += 1;
        next_host += 1;
    }
    assert_eq!(transport.sync_calls.get(), 5_000);
    assert!(session
        .poll(
            &transport,
            &mut state,
            authority(),
            TaskIds {
                sdk: next_sdk - 1,
                host: next_host - 1,
            },
        )
        .is_err());
    session
        .exit(
            &transport,
            &mut state,
            authority(),
            TaskIds {
                sdk: next_sdk,
                host: next_host,
            },
        )
        .unwrap();
    assert!(!session.has_room());
}
