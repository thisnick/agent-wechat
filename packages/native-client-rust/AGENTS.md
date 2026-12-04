# Native Rust workspace guide

These instructions apply to `packages/native-client-rust/`. Follow the
repository's root `AGENTS.md` as well.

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
  or requests while idle. Let CI run it on pull requests and nightly
  (`soak.yml`) instead of running it locally unless reproducing a soak failure.
