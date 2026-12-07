---
"@agent-wechat/cli": minor
---

Add `wechat-hub`, a Rust crate that starts the backend inside another Rust program. `start(options)` opens the data folder, serves the HTTP API on a loopback port and returns the address, the API token, `stopped()` and `shutdown()`. It isn't on crates.io: add it by Git at a release tag. `wx serve` now runs on the same crate, with no change in behavior.
