# wechat-protocol

Native protocol library for the Linux 4.1.13.26 profile. This is Rust
protocol code using pure-Rust cryptographic primitives; it does not execute
Node, link OpenSSL or load an official WeChat executable/library. Every client
is bound to a `ProtocolTransport` and runs login and every account request
asynchronously; on native targets, `ProtocolTransport::native()` runs them on
Tokio.

## Start with NativeClient

Most server operations are methods on
[`NativeClient`](https://docs.rs/wechat-protocol/latest/wechat_protocol/struct.NativeClient.html).
The crate-level Functions list mainly contains helper functions.

| Task | API |
| --- | --- |
| Login | `start_qr_login_async`, `poll_login_async` / `poll_login_guarded_async`, `complete_login_async` with `with_transport(options, ProtocolTransport::native()?)` |
| Receive | `sync`, `sync_scene`, `heartbeat`, `open_push_connection` |
| Send | `send_text`, `send_share`, `send_quote`, `send_file`, `send_image`, `send_video`, `send_voice` |
| Contacts | `lookup_contacts`, `lookup_openim_contact`, `lookup_room`, `init_contacts` |
| Lower-level operations | `transport`, `wire`, `media`, group request builders and response decoders |

After login, move the accepted `AccountState` into
`NativeClient::from_account_with_transport(state, options, transport)`, with
`ProtocolTransport::native()?` or your own transport. Cloned handles share that account
owner. Async sync, text and call requests take temporary request snapshots and
adopt accepted cookie updates without holding a state lock over network waits.
Explicit renewal fences older credential generations. `shutdown().await` stops
new submissions and waits for workers; `quiesce_and_export().await` moves the
updated secret state out once for handoff. Exporting a persistence snapshot alone
does not transfer ownership. Ordinary operations no longer accept a separate
mutable `AccountState`. The daemon shares this same owner and stores accepted
updates through its encrypted persistence callback.

### Pluggable async transport and WebAssembly

Use the `transport` module (`StreamTransport`, `AsyncByteStream`,
`HttpTransport`, `HttpOverStream`, `Clock`, `TaskSpawner`, and
`ProtocolTransport`) to supply your own async sockets, HTTP client and clock
instead of OS sockets and `reqwest`. Hosts with only raw TCP streams (such as a
browser Isolated Web App using Direct Sockets) can build a bundle with
`ProtocolTransport::from_streams(streams, clock)`, which layers strict plaintext
HTTP/1.1 (`HttpOverStream`) over the byte stream for MMTLS short-link exchanges.
On native Tokio runtimes, submitted account exchanges detach automatically so
dropping an outer future still holds the shutdown barrier and adopts verified
replies; on `wasm32` or non-Tokio executors, attach a host spawner with
`ProtocolTransport::with_spawner` (for example `wasm_bindgen_futures::spawn_local`)
if callers may cancel in-flight account RPC futures.

On native targets, `ProtocolTransport::native()` is the default bundle:
`TokioStreamTransport` for MMTLS long links, `NativeHttpTransport` with
`DestinationPolicy::System` for short links, and `SystemClock`. Call it from a
Tokio runtime. `NativeHttpTransport` pools HTTP/1.1 keep-alive connections,
never uses a proxy or follows redirects, and enforces each request's deadline
and receive budget while the body streams in, so share one instance per
destination class. Give the standalone media downloaders
`NativeHttpTransport::new(DestinationPolicy::PublicOnly)`: it connects only to
checked public addresses (every resolved address, and any literal IP in the
URL) and otherwise fails with `TransportError::DestinationNotAllowed`, which
the downloaders report as their existing codes (`*_dns_not_public`, or
`channels_download_failed` for Channels videos). `HttpTransport::send_streaming`
delivers a body in pieces to an `HttpBodySink` (the default buffers through
`send`); `NativeHttpTransport` streams, so long Channels downloads report
progress and can stop early. A connection that fails after it was made is
`TransportError::Interrupted`, which CDN transfers retry on the same address.
Use
`media::FileUploadSource` (or `PreparedAsyncUpload::from_file`) to stream an
upload from a file, and a `tokio::fs::File` as an `AsyncDownloadSink`.

Bind the transport with `NativeClient::with_transport` for async login bootstrap
(`start_qr_login_async`, `start_saved_device_login_async`, `poll_login_async`,
`complete_login_async`, `refresh_qr_login_async`) and
`NativeClient::from_account_with_transport` /
`from_account_with_transport_and_persistence` for authenticated RPCs and
`open_push_connection` (`AsyncPushConnection`). For media transfers, use the
async methods on `media::CdnClient` (`download_async`,
`download_to_with_progress_async`, `download_storage_with_progress_async`,
`download_voice_with_progress_async`,
`upload_async`, `upload_source_with_progress_async`, `upload_image_async`,
`upload_video_async`, `upload_large_file_with_progress_async`,
`upload_large_file_from_source_with_progress_async`,
`upload_video_original_with_progress_async`) together with `AsyncDownloadSink`
and `PreparedAsyncUpload` (`AsyncUploadSource`) for streaming large downloads
and uploads without full-file buffering, and the async standalone downloaders
(`download_advertised_avatar_async`,
`fetch_sticker_async`, `fetch_sticker_original_async`,
`fetch_link_thumbnail_async`, `fetch_tp_media_async`,
`fetch_tp_media_to_async`, `fetch_channels_video_async`).

On `wasm32-unknown-unknown`, the native transport, `reqwest` and file-backed
upload sources are omitted automatically (`cfg(not(target_arch = "wasm32"))`)
with no extra Cargo features. Build with `default-features = false` and select
a `getrandom` 0.4 backend in the application crate (for browser/IWA
targets, add `getrandom = { version = "0.4", features = ["wasm_js"] }` and
`RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`; for custom runtimes, use
`RUSTFLAGS='--cfg getrandom_backend="custom"'`).

`request(async |request| ...)` runs one scoped operation (an
`AsyncAccountRequest`) on the configured transport. Whatever the operation
returned is visible inside the closure before the account update commits, so a
verified reply survives a later commit failure such as `AccountPersistenceFailed`
or a logout fence. With Tokio or a configured spawner, a submitted operation
still completes after its future is dropped, and its verified cookie is
committed. Without one (for example on wasm32 or a custom transport with no
spawner), the operation runs inline: don't drop it after submission.

The blocking APIs of 3.x (`request_blocking`, `open_push_connection_blocking`,
the `*_blocking` logout and shutdown forms, the blocking login methods, the
blocking `CdnClient` methods, `PreparedFileUpload`, the blocking downloaders,
and `NativeClient::new` / `from_account` without a transport) were removed in
4.0. The changelog names the async replacement of each.

`account_lease()` supplies a credential-free generation check for media
workers; it does not replace a request's final submission guard. Logout is
submitted at most once. Don't call `logout` or `shutdown` from inside an
account request: they wait for every earlier request to finish.

### Typed errors

Errors are `anyhow::Error`. These types say what happened without parsing the
message; each has a `find` function that looks through the whole error.

| Type | Meaning | Typical handling |
| --- | --- | --- |
| `ServiceRejected { service, code }` | A verified response carried a non-zero service code | Report it; `is_session_rejected(&error)` means the account needs a new login or renewal |
| `AccountInterrupted::Stopped` | The account was stopped, shut down or reserved for logout | End the loop quietly |
| `AccountInterrupted::CredentialsSuperseded` | A renewal accepted newer credentials | Open a new notification connection |
| `AccountInterrupted::Transferred` | Credentials were moved out with `quiesce_and_export` | Stop using this client |
| `NativeRequestNotSubmitted` | Nothing was handed to transport | Safe to submit again later |

```rust
match connection.poll(timeout) {
    Ok(notification) => handle(notification),
    Err(error) => match wechat_protocol::AccountInterrupted::find(&error) {
        Some(wechat_protocol::AccountInterrupted::Stopped) => return Ok(()),
        Some(wechat_protocol::AccountInterrupted::CredentialsSuperseded) => reconnect()?,
        _ if wechat_protocol::is_session_rejected(&error) => sign_in_again()?,
        _ => return Err(error),
    },
}
```

`AccountInterrupted` gives the reason only. Whether bytes were sent is a
separate question answered by `NativeRequestNotSubmitted`: an interruption
without that marker has an unknown outcome and must not be resent blindly.
`is_session_rejected` covers the session boundaries only; the same code from a
CDN request does not count.

From a repository checkout, run one of these examples:

```bash
cargo run --manifest-path packages/native-client-rust/Cargo.toml -p wechat-protocol --example qr_login
cargo run --manifest-path packages/native-client-rust/Cargo.toml -p wechat-protocol --example send_text -- RECIPIENT UNIQUE_TASK_ID "Hello from the Rust example"
cargo run --manifest-path packages/native-client-rust/Cargo.toml -p wechat-protocol --example sync_once
```

Each uses `ProtocolTransport::native()`, requests a fresh QR login for a test account, prints a private temporary
PNG path to open and waits for phone approval. The QR is removed after login;
credentials stay in memory. `send_text` submits once and prints the receipt;
`sync_once` summarizes one page without saving history or a cursor. These are
standalone examples, not consumers of an existing daemon session. A fresh login
may replace another active desktop login. `--help` makes no network requests.

The sender requires an exact username rather than a contact's display name.
A task ID is not a server idempotency guarantee: investigate an uncertain send
before running it again. Production applications must save the operation and
its timestamp before submitting and keep secret account state encrypted.

See the [Rust libraries guide](https://thisnick.github.io/agent-wechat/api/rust/#send-one-text-message)
for a short text-send example using an already authenticated account.

## Transport and supported operations

The transport authenticates the configured public server pins, handshake
Finished values, every GCM record, business signatures (credential 1), and
business GCM envelopes before decoding service messages. No insecure peer or
signature-bypass setting exists. Routing redirects are accepted only from
authenticated responses and are restricted to supported official domain suffixes.

The conditional LAN login challenge is experimental. Notification field17 is an
SKBuffer containing a non-store risk extension; state11 starts CGI22312 with
local IPv4 address/port entries, the current login identifier and a fresh
16-byte SKBuffer. A temporary TCP listener replies with a big-endian u32 total
length followed by JSON containing the returned opaque token and string
`scene: "xwechat"`. It never grants authorization; normal polling and final
authentication still apply. Listener/token state is never serialized and is
bounded by cancellation and the attempt deadline. Upload submission is attempted
once for an issued login identifier; an uncertain upload is not retried by the
repeatable polling path. `poll_login_guarded` lets an owner supply an earlier
deadline and nonblocking cancellation callback. This path has offline fixtures
and simulated-phone coverage; live phone/server acceptance remains unverified.

The crate includes QR login, QR polling/approval exchange, saved-device phone
approval, trusted AutoAuth renewal, NewSync cursor merging, heartbeat, text send,
known contact and group lookups, contact bootstrap pages, avatar bytes and voice
download chunks. The CDN module implements authenticated routing bootstrap,
encrypted range downloads, ordinary-file uploads with an initial 32 MiB plaintext
ceiling, supplied JPEG image variants and MP4/thumbnail uploads. Metadata finalizers cover
files, images, videos and bounded SILK voice notes. Cargo features control the
bundled native dependencies: `voice-silk` (default) compiles the bundled
portable SILK C SDK for `silk::encode` and `silk::decode` without loading an
official client codec. Omitting `voice-silk` skips the C SILK build while
keeping `silk::validate_framing`, `silk::wav`, voice bounds, and all protocol
codecs. The cryptographic primitives are pure Rust on every target and need no
feature; `pure-rust-crypto` selects nothing and is kept so that manifests
written for 3.x still resolve. The `crypto` module offers `crypto::Curve`,
`Ecdh::generate_for`, `Ecdh::from_private_for`, `crypto::cbc_encrypt`, and
`crypto::cbc_decrypt`. A separate core layer owns resizing, input conversion,
durable jobs, upload readback and uncertain-send handling. Sticker retrieval is
restricted to the verified original-byte CDN host, with pinned public DNS,
redirect refusal, MD5 validation and bounded full image decoding.

Sticker APIs also expose Saved list/metadata and mutations, direct original
uploads, public/account-added pack pages, details, captions, free-pack activation,
membership and single-intent GIF sends. `StickerId` and `StickerPackId` validate
caller identities. Retain raw mutation/send acknowledgements before interpreting
acceptance; the protocol crate does not supply an application recovery journal.

The daemon selects `StickerChunkSize::LongLink` for 128 KiB continuations on the
push connection. A single request can span multiple authenticated records.
When using `send_sticker_chunk_raw_with_size`, call `decode_acknowledgement` on
the same size for that reply. Short links and `send_sticker_chunk_raw` retain
8 KiB continuations. After a partial acknowledgement, resume at the returned
offset. Never resend a piece with an uncertain outcome on another connection.

The native ordinary-file implementation uses the reference client's default
four-phase `apply`/`uploadblock`/`fin`/`complete` carrier for files of 25 MiB
and above, and also selects it across the 16-byte PKCS#7 padding band just
below 25 MiB plaintext (`26,214,384..=26,214,399` bytes) where the ciphertext
reaches 25 MiB. The reference's binary-stream `uploadbig` carrier used only in
that 16-byte padding band is not implemented. Plaintext above 25 MiB selects
filetype 7 and final app-message field 6=7. Upload and download independently
select the authenticated safe C2C routing table with their respective operation
selectors; upload routing type 7 is separate from the request's actual filetype
5 or 7. Async multiphase uploads pipeline `uploadblock` requests and async
multi-range downloads pipeline range reads across up to four concurrent
connections. Filetype 7 readback uses `downloadbig`, exact encrypted and
plaintext sizes, source MD5 and caller-owned SHA-256 verification before final
submission. Ordinary image/video/voice upload limits remain 26,214,383 bytes.

`NativeClient::reserve_file_upload` submits CGI6691 once using a separate,
caller-persisted progress ID. Its `FileUploadReservation` contains secret token
material with redacted Debug and zeroization; protect it with the upload key,
source and final client ID. `send_file_with_reservation` emits the reservation
metadata and correlates the final CGI222 receipt. A response failure must not
cause a new reservation or final send. Existing no-reservation APIs retain their
previous wire form. Large-file cache hits and server retry/routing controls are
rejected rather than guessed. The path has synthetic schema/transfer tests and
an isolated native 32 MiB File Transfer PDF accepted with exact readback,
recipient opening and complete local writeback. Cold CLI/SDK byte and range
checks passed; recipient-exported SHA-256 remains unavailable.

## Call codecs

The `calls` module includes offline signaling and
incoming notification envelopes, personal Invite/Cancel/LiveSync codecs, selected
app-session negotiation and relay packet codecs under `calls`. These prepare and
validate owned bytes with account-generation bindings. The module alone does
not establish voice or video calls.
There is no call transport, codec negotiation, microphone/camera access or
`NativeClient` call method. Keys, media framing and session lifetimes must be
verified before connecting these building blocks to a live transport. Existing
voice-note and video-file methods remain attachment operations.

Results preserve unsigned 64-bit message IDs as decimal strings.
Unknown command payloads and contact fields remain available as original bytes.
All write/send methods submit once. A response failure after submission is an
uncertain outcome; the service owns durable intents and must not resend blindly.

`AccountState` and `LoginAttempt` are serializable **secret state**, with redacted
Debug implementations and zeroization on drop. Store them only in the encrypted
service vault. Do not return their serialized representation from public APIs.
The optional 32-byte official profile password and raw auth/account/network/AX
sections stay in that protected state. AuthSect field 9 changes the password only
when the native authentication update gate is set and the field is present.
`AccountState::from_baseline_json` converts an explicitly selected private
standalone checkpoint; it does not discover official profiles or read their files.

Tests include offline synthetic and known-answer checks. A separately authorized
isolated AMD64 validation also accepted one trusted AutoAuth renewal after an
authenticated session-expired response, a heartbeat and one NewSync page (125
commands, including 117 AddMsg records), using this Rust implementation with zero
QR requests, phone prompts or sends. Original account/checkpoint files were
unchanged. This is one test account/build result, not universal server acceptance.

The media network methods follow previously verified native recipes. Expanded
multi-range MP4 uploads still require isolated live validation. Group sends,
group creation, active push association and a long-lived longlink
reconnect supervisor remain outside the verified scope. Avatar bytes
still need full bounded image decoding in the caller. QR images receive bounded
PNG-header checks only; supplied JPEG upload variants are fully decoded with
pixel/allocation limits. MP4 preparation validates container signature, not full
audio/video decoding. Voice finalization accepts format-4 SILK notes of up to 60
seconds and 456,010 encoded bytes, a bound derived from 40 kbit/s in 20 ms packets
with 1.5x rate headroom; the bundled encoder can produce those from fresh PCM. It
lowers the rate of notes over 32 seconds, so they stay near 160 KB. A short-link request travels in one MMTLS record, so a note above
32 KiB is submitted as consecutive `uploadvoice` offset/length ranges of one client
message ID, with the end flag on the last range and the server message ID from an
earlier range carried forward. Notes of 137 to 142 KB, five ranges each, were sent
live and decoded whole by the receiving account. It does not record a microphone.

NewSync continuation follows raw returned versus sent cursor bytes; committed
cursors use the unsigned per-key maximum merge (or special -2006 replacement).
`wire::decode_add_message` retains fields 6/7 as numbered values. Present field 13
is also exposed as `server_sequence` after 319 exact retained-message joins all
matched the independently saved official `server_seq` value. Missing field 13
remains `None`, not zero, and this correlation does not validate arbitrary message
classes for official database writes. A group's actual member sender remains
unresolved until separate envelope/member validation. The supported incoming
path is bounded heartbeat selector hints (`selector & 7`) followed by NewSync
scene 7; a transport-ready longlink alone does not prove account push association.

The HTTP carrier is port 80 with authenticated MMTLS data. System DNS resolution
is outside a strict end-to-end deadline; subsequent connect/read/write and HTTP
requests are bounded. A caller cancellation does not recall a request already
handed to transport, so ownership and completion must remain with the service
actor.

Run `cargo test -p wechat-protocol` from the native Rust workspace. See `NOTICE`
for the public fixture license and pin provenance.
