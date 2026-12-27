# Local upstream simulator

The development simulator runs the actual Rust hub, authenticated API, account
workers, encrypted profiles, outbox, projection journals and durable event/SSE
stream. An injected upstream adapter exchanges local JSON with a separate Rust
scenario service. The scenario service owns a separate SQLite database.

This command provides an API/SDK development environment. For the connected
browser preview, use `pnpm client:dev`; see [the client preview guide](client-ui.md).
Production web hosting and the Tauri shell remain follow-up work.

## Start

Use the pinned Rust toolchain and the native compiler dependencies described in
the native README. Docker and production account credentials are unnecessary.

From the repository root:

```sh
pnpm native:dev
```

The equivalent command, without pnpm or Node:

```sh
cargo run --profile test --locked --manifest-path packages/native-client-rust/Cargo.toml -p wechat-simulator --bin wx-dev -- dev
```

The optimized test profile keeps debug assertions and makes encrypted-profile
initialization practical. The launcher creates private temporary state, starts
and health-checks the scenario service and hub, and prints their addresses and
private token-file paths. It prints no token values. This is the hub API URL;
the command does not yet serve a frontend.

Ctrl+C stops the owned children and removes disposable state. Use `--keep-state`
to retain the automatically allocated directory, or pass `--data-dir PATH` to
reuse a named development directory. For example:

```sh
pnpm native:dev --data-dir ./local-simulator
pnpm native:dev --data-dir ./local-simulator --reset
```

Only a new/empty directory or one marked by this development runtime is accepted.
Reset requires both services to be stopped and only removes the simulator's hub
and upstream databases. Token files are retained. The supported scenario is
`basic`; unknown scenario names are rejected.

## SDK and scenario controls

Use the existing `NativeWeChatClient` with the printed hub `endpoint` and token
read from `tokenFile`. Create a synthetic account such as `personal`, then start
its ordinary login operation with strategy `qr`.

The QR image is synthetic and has no real WeChat login URL. Scan/approval is
controlled using authenticated `POST /control` on the printed upstream address.
Read the separate `controlTokenFile` for that request's bearer token. These
controls are absent from the production hub router.

Representative JSON control bodies:

```json
{"op":"login","account":"personal","status":"scanned"}
{"op":"login","account":"personal","status":"approved"}
{"op":"inbound","account":"personal","peer":"sim_mei","body":"Synthetic incoming message"}
{"op":"inbound","account":"personal","peer":"sim_mei","body":"Synthetic account-originated message","self_sent":true}
{"op":"inbound","account":"personal","peer":"sim_mei","body":"5pm works","self_sent":true,"reply_to":"9007199254740995","partial":{"text":"Tuesday at 5pm","occurrence":0}}
{"op":"inbound","account":"personal","peer":"sim_mei","body":"Catch up after restart","notify":false}
{"op":"inbound","account":"personal","peer":"<group room ID>","sender":"sim_mei","body":"Synthetic group message"}
{"op":"notify","account":"personal","count":2}
{"op":"echo_send","account":"personal","client_id":123}
{"op":"status_notification","account":"personal","operation_id":2}
{"op":"status_notification","account":"personal","operation_id":11}
{"op":"thread_unread","account":"personal","peer":"sim_mei"}
{"op":"thread_read","account":"personal","peer":"sim_mei","notify":false}
{"op":"send_fault","account":"personal","fault":"reject"}
{"op":"send_fault","account":"personal","fault":"lost_acknowledgment"}
{"op":"saved_login_fault","account":"personal","code":-999}
{"op":"saved_login_fault","account":"personal","code":null}
{"op":"advance","seconds":121}
{"op":"revoke","account":"personal"}
{"op":"unknown_sync","account":"personal"}
{"op":"advertise_image","account":"personal","peer":"sim_mei"}
{"op":"receive_media","account":"personal","peer":"sim_mei","kind":"sticker"}
{"op":"receive_media","account":"personal","peer":"<group room ID>","sender":"sim_daniel","kind":"image"}
{"op":"receive_media","account":"personal","peer":"sim_mei","kind":"chat_history"}
{"op":"seed_groups","account":"personal","count":100}
```

Account IDs contain lowercase ASCII letters, digits, underscores or hyphens, up
to 32 characters. Synthetic peers are `sim_mei`, `sim_daniel` and `filehelper`.
Messages into a group created on the hub name the speaking contact in `sender`
(`sim_mei` or `sim_daniel`); a group message without one is refused, and a direct
message takes none.
The service seeds the account's contacts and initial conversation on first login.
Each account has independent sessions, changes, notification positions and send
receipts. `GET /state` returns a bounded scenario summary with no credentials.

`saved_login_fault` makes the account's saved-device sign-ins fail with the
given service code, reported to the hub as a saved-device refusal; `null`
clears it, and QR sign-ins are unaffected. The hub falls back to a QR code for
`-13` and `-2017` and ends the attempt as `login_failed` for other codes. To
reach the saved-device path, sign the account in, then sign it out with
`auth/logout-local`, which keeps its saved credentials. The codes are
synthetic and say nothing about which code WeChat sends.

`advance` controls upstream challenge expiry and synthetic incoming timestamps.
Hub deadlines, worker scheduling and SSE polling still use their normal clocks.
Login cancellation and operation deadlines remain enforced by the real hub.

Text sends use the real durable outbox. Accepted sends are stored in the
simulator's persistent remote message history and are **not echoed into this
hub session's sync stream by default**. The hub commits them from the send
receipt. `echo_send` explicitly injects an abnormal late/duplicate sync echo for
deduplication testing; supply the send receipt's numeric `clientId`.

A lost acknowledgment records upstream
acceptance and then returns a simulated failure; the hub retains `needs_review`
and does not resubmit the send. An outgoing sync echo does not by itself resolve
that uncertain receipt. Successful sends and echoed messages reconcile through
their canonical history identity. Queued text sends now publish `send.updated`
atomically with admission, so independent clients can observe them immediately.
Logout holds and interrupted-send recovery publish the corresponding state
changes atomically as well.

## Message events and self-sends

Clients render incoming and outgoing messages, including catch-up history. After
`message.committed`, fetch the message using its `messageId`; that event contains
no message body.

| Event classification | Meaning | Agent eligibility |
| --- | --- | --- |
| `incoming` + `live` | A new message from another account | Eligible, subject to existing access/mention rules |
| `outgoing` + `live` | A self-sent message arriving through upstream sync | Ignore |
| `outgoing` + `local_send` | A send accepted through this hub | Ignore |
| Any direction + `catchup` | History synced after reconnect | Ignore |

Both outgoing kinds have the account's own `senderId` on the fetched message.
A phone-originated message to `filehelper` is a note to self; it does not enable
a bot-command feature. `local_send` identifies hub-originated messages, without
identifying which connected UI or agent initiated the send. The existing
OpenClaw dispatch gate already requires `incoming` plus `live`.

`status_notification` injects a type-51 operation 2 or 11 in a form the daemon
has no supported effect for, and `unknown_sync` an unknown sync command. The
daemon skips both as handled: it keeps their raw bytes and a skip label (shown
under `skippedControls` in storage usage), counts them in `/wx-dev/counts`, and
lets their batches finish. Later normal messages commit as usual. Phone
read-state synchronization for these controls is not implemented here.

`thread_unread` marks a chat unread as another device of the account would. The
daemon applies it and announces it as `thread.updated` with `markedUnread`.
`thread_read` opens and leaves the chat there, which reads it. With
`"notify":false` the daemon learns of either only at its next sync.

## Large accounts

`wechat_simulator::large_account` fills an official-format profile with the
people, groups and chats of a large account: 150,000 saved people, 3,300 of them
friends, unless told otherwise. `LargeAccount::create` writes a new profile, and
`LargeAccount::fill` adds the same rows to databases that are already open, for
example those of a stopped hub.

The `large_account` example times the requests a client makes against such an
account, through the hub's HTTP routes:

```sh
cargo run --release --locked --manifest-path packages/native-client-rust/Cargo.toml -p wechat-simulator --example large_account -- --people 50000
```

The lengths of names, avatar addresses and other columns are estimates, so
compare its timings between builds and not with a real account.

## Isolation and current limits

- The development executable is `wx-dev`; normal `wx serve` has no simulator
  switch. Native startup refuses a marked simulator store.
- Simulator startup requires a marked, isolated store and managed profiles.
  Attaching official profiles and importing native credentials are rejected.
- Adapter addresses are numeric loopback socket addresses. Redirects and proxy
  forwarding are disabled for these local simulator requests. The service and
  hub bind only to loopback and use separate private bearer tokens.
- The mock uses decoded sync batches and existing command codecs. It does not
  implement WeChat wire encryption or establish protocol compatibility.
- Supported operations are synthetic QR/saved-session login, heartbeat, sync,
  text/media sends, group creation/settings/member changes and rosters, push hints, read notifications, contact/avatar refresh and
  logout. Incoming fixture kinds are image, file, video, voice, animated sticker,
  `chat_history`, a Combine and Forward message whose image, file and video items
  (and a nested history) carry CDN references the simulator serves, `group_note` and
  `group_note_joined`, two copies of one Group Note, and `channels_card`, a Channels
  contact card whose avatar the simulator does not serve.
  Outgoing kinds are image, file, video and voice. Sources, preparation, jobs,
  readback and history still use the production hub pipeline. Media objects and
  send acceptance are account-scoped in the separate simulator database.
- Moments: the account can post text and delete its own posts, and read them back
  in its feed, its album and by ID. The simulator stores only the account's own
  posts and has no Moments CDN, so photo and video posts give
  `unsupported_simulator_operation`.
- Unsupported network operations fail closed, including native-client construction,
  HTTP link thumbnails, arbitrary CDN/URL retrieval, shares and recalls. Avatar
  and sticker retrieval accept only exact local fixture identities. The sticker
  URL is metadata only and is never resolved or fetched by the simulator.
  `advertise_image` continues to exercise an unavailable image with no owned bytes;
  `receive_media` instead supplies checked local bytes, without marking them
  available merely because a notification arrived.
- Build dependencies may need downloading. The running scenario uses only local
  services. The regression journey can also run in a container with networking
  disabled to verify runtime isolation.
- An outgoing message from another simulated device tests classification and
  projection. Live official-client self-send delivery, timing and coexistence
  require separate evidence.

## Work counts

`wx-dev hub` also answers `GET /wx-dev/counts`, with the hub token, with what
the hub has counted since it started (#960): connections opened (those for
read snapshots also on their own) and closed, transactions by kind,
statements, rows changed, empty write transactions, rollbacks and abandoned
transactions on its own databases, each labelled with the database and the
store call; account lock acquisitions by the code that took the lock; and the
passes begun and under way and the loops running for its background loops
(worker, push, push heartbeat, received media, event stream), read both
before and after the store counts so a window between two reports can be
bounded by the passes it contains; and the sync work that the account event
log doesn't record: push notices acted on, sync batches received and sync
positions published to the profile (`sync`). With
`--print-counts-on-exit` it prints the same report as one JSON line on stdout
after it has stopped and closed its store. The counts live in memory; reading
them writes nothing. The daemon's own API (`wx serve`) has no such route.
`scripts/smoke/soak.mjs` reads them to check the hub's idle, per-operation and
shutdown work. `profile` counts what the hub's statements read in the
official-format databases, by SQL, and `readersPerAccount` is how many requests
can read one account at a time; `scripts/smoke/soak-extremes.mjs` checks both.

`wx-dev queued --data-dir PATH` prints the runtime notes and staged sync replies
each account of a running hub still has queued, by kind, such as a failed group
refresh waiting for its retry time. The soak waits for it to be empty before it
calls the hub idle. It doesn't list queued sends or media jobs.

`wx-dev seed-account --data-dir PATH --account ID --peer USERNAME` fills a stopped
hub's signed-in profile with a very large synthetic account: 150,000 saved people,
3,300 of them friends, 180 groups of 200 and 2,000 chats, and gives the chat with
`USERNAME`, which needs one saved text message, `--messages` older ones. Its
options change each size.

These controls prepare the other extremes: `backlog` queues thousands of messages
of mixed kinds behind one notice, `large_group` adds the account to a group of up
to 500 members, and `group_members` changes who is in it.

## Verification

```sh
pnpm native:simulator:smoke
```

The smoke starts actual `wx-dev upstream` and `wx-dev hub` child processes. It
checks the actual `wx` CLI's status and message fetch, and uses the existing
TypeScript SDK to verify QR scan/approval, encrypted-profile
projection, two independent SSE consumers, queued/accepted/uncertain sends,
idempotency and explicit fault-injected sync-echo deduplication, self-sent live
messages to File Transfer, incoming push, cursor resume, hub restart
and catch-up, account isolation, session revocation/logout, virtual-clock QR
expiry, unavailable advertised media, status-control diagnostics without blocking
later messages, retention of unknown sync commands, and launcher cleanup.
`WX_DEV_BINARY` and `WX_BINARY` environment variables can select already built
development and CLI executables; by default both come from `target/debug`.

Rust tests cover persistent remote acceptance after a lost acknowledgment and
service restart, deterministic fixtures, clock controls and store/process
isolation. They complement the existing native protocol/core/profile/API tests.
No synthetic result establishes official-client rendering or live acceptance.

For an already built Linux workspace, Docker can verify that the journey works
with external networking disabled. Pull the Node image during environment setup,
then run:

```sh
docker run --rm --network none --read-only \
  --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  --mount "type=bind,src=$PWD,dst=/app,readonly" --workdir /app \
  node:24-trixie-slim node scripts/smoke/simulator.mjs
```

Linux x64 validation on 2026-10-22 passed the full Rust workspace suite, pinned
format/Clippy checks, generated-contract checks, TypeScript checks, SDK tests,
and OpenClaw tests. The complete simulator journey also passed in a read-only,
non-root validation image with `--network none`; a connection-only system trace
recorded only loopback addresses. Linux ARM64, macOS ARM64 and Windows x64/ARM64
runtime checks are configured in CI but have not been run in this workspace.

The group simulator now substitutes raw local replies at the merged native group
RPC boundary, using the checked-in Linux codec fixtures as the response shape.
The real Core still validates ordinary contacts/membership, records stable keys,
seals requests/replies, projects known results and handles uncertain outcomes.
Create, rename, own display name, add/remove, announcement clear, mute/unmute and
three-step leave are exercised through the public SDK. Native large-file/video
paths keep their reservation, progress, readback and authorization fences;
unsupported large simulator routes fail before any native network transport.
