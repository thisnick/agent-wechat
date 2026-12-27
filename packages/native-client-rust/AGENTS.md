# Native Rust workspace guide

These instructions apply to `packages/native-client-rust/`. Follow the
repository's root `AGENTS.md` as well.

## Crates

Each crate has one job. A crate may depend only on crates above it in this
table, and the "Uses" column lists the ones it depends on today.

| Crate | Job | Uses | Published |
| --- | --- | --- | --- |
| `wechat-error` | The error codes the daemon's crates raise and the API reports, and the `ErrorCode` type. Nothing else | none | no |
| `wechat-platform` | OS boundaries: private files, permissions, network interfaces, Windows calls | none | yes |
| `wechat-media` | Inspecting media bytes: images, video containers, WXGF; preparing stickers | platform (not on wasm) | yes |
| `wechat-protocol` | WeChat transport, authentication and wire codecs. No storage | platform (not on wasm), media | yes |
| `wechat-profile` | Reading and writing official-format profiles. See its own `AGENTS.md` | platform, media | yes |
| `wechat-store` | Our own data: the account registry and each account's sidecar (pending work, receipts, idempotency, recovery). Its migrations are here | error, platform, media | no |
| `wechat-calls` | Call session and audio/video building blocks. No devices, no storage | protocol (optional, on by default, not on wasm) | yes |
| `wechat-call-contracts` | Messages and binary framing of the calls WebSocket | calls | no |
| `wechat-audio` | Microphone and speaker devices | none | no |
| `wechat-call-client` | Client side of a call for `wx` and the desktop app: WebSocket, audio and camera capture, mixing, decoding | calls, call-contracts, audio | no |
| `wechat-miniprogram` | Reading downloaded Mini Program packages. No network, no storage, and it never runs their code | none | no |
| `wechat-core` | Account actors: sync, sending, media jobs, calls. Joins protocol, profile and store | platform, media, miniprogram, protocol, profile, store, calls, call-contracts | no |
| `wechat-api` | The daemon's HTTP API, events and calls WebSocket. Generates the TypeScript contracts (`contracts.rs`); some payload types are defined in `wechat-core` | core, store, profile, calls, platform | no |
| `wechat-hub` | Starts and stops the whole backend in one process: store, account runtime and HTTP API. `wx serve` runs on it, and other Rust programs embed the backend with it. Its public items are an interface listed under `interfaces/crates/` | api, core, store, platform | no: other programs add it by Git at a release tag |
| `wechat-simulator` | A local stand-in for the WeChat upstream that exchanges decoded messages (no WeChat transport), and the `wx-dev` and `wx-calls-fixture` executables | api, core, store, profile, protocol, platform | no |
| `wx` (package `wx-native`) | The CLI and daemon executable | error, hub, api, core, store, profile, media, miniprogram, platform, calls, audio, call-client | no |

- Put new code in the crate whose job it matches. Don't put a type in a crate
  only because other crates can already reach it: `wechat-platform` is not a
  home for shared types that have nothing to do with the OS.
- If nothing fits, say so and propose where it should go before adding a crate
  or a dependency between crates.
- A published crate has users outside this repository. See "Published crates"
  under "Code health" in the root `AGENTS.md` before changing its public items.
- Keep the table current when a crate is added, or its job or dependencies
  change.

## Keep `wechat-protocol` async and pure Rust

Since 4.0 (`#701`), `wechat-protocol` has no blocking I/O API and no OpenSSL
dependency. Every `NativeClient` is bound to a `ProtocolTransport`.

1. **Use the `crypto` module.** Do not add an OpenSSL dependency or
   `openssl`-typed signatures to `wechat-protocol`. (SQLCipher in
   `wechat-profile` and `wechat-store` remains OpenSSL-backed separately.) The
   `pure-rust-crypto` feature selects nothing; it is kept so manifests and CI
   commands that name it still resolve.
2. **Use the async `ProtocolTransport` / `HttpTransport` APIs.** Put protocol,
   framing, validation, and state-machine logic in shared sans-I/O cores
   (`mmtls::SessionCore`, `DownloadState`, upload builders) so it works on both
   native and `wasm32-unknown-unknown`. Do not add blocking
   `std::net::TcpStream` or `reqwest::blocking` paths, or `spawn_blocking`
   wrappers around protocol requests.
3. **Keep `wasm32-unknown-unknown` clean.** Verify that `wechat-media` and
   `wechat-protocol --no-default-features --features pure-rust-crypto` pass
   `wasm32-unknown-unknown` Clippy (`-D warnings`) when changing shared code.
4. **Test primitives against published vectors.** A cryptographic primitive
   needs a known-answer test whose expected values come from a public standard
   (RFC, NIST), cited in a comment, not from this crate's own output.

## Runtime notes

Every key written to an account's `runtime` table belongs to a kind listed in
`crates/wechat-store/src/runtime_keys.rs`, with its key shape, retention, growth
and reason. Retention reads lifetimes from that list.

- A new kind of key needs an entry. A kind that grows with traffic must either be
  removed by retention, be removed by another cleanup (`OtherCleanup`), be kept
  on purpose (`Archive`, naming the decision) or be a tracked `Leak("#issue")`.
- Keep variable parts bounded and hashed when they can contain `:` or grow.
  `put_runtime` refuses keys over `MAX_RUNTIME_KEY`.
- `scripts/smoke/soak.mjs` repeats activity against the simulator and fails on a
  key of no kind, queued work that never drains, per-entity notes that keep
  growing, traffic notes that grow faster over time, leftover admission copies,
  requests while idle, or store work beyond the limits pinned in the script
  (the background loops running, connections, writes and statements per loop
  pass while idle, the hub's own connections and writes per operation, empty
  write transactions), which it reads from `wx-dev hub`. It also counts the
  hub's Moments requests against its Moments activity (`soak-moments.mjs`):
  one sync per Moments notice, one post read per notice, one request per like,
  unlike, comment or comment deletion, and no sync key behind one already
  returned. It checks the bytes each saved sync position costs in the official
  profile (`soak-positions.mjs`), once from a nearly full profile store, and that no
  worker pass ends in an error while push is connected. Beside it,
  `scripts/smoke/soak-extremes.mjs` drops the connection, delivers days of
  messages at once and opens a very large account, and pins what each request
  reads of the profile's databases and how many files the hub holds open. When a
  change makes a request read more there, look for the statement the failure
  names before raising its limit. Let CI run both on pull requests and nightly
  (`soak.yml`) instead of running them locally unless reproducing a soak failure.
