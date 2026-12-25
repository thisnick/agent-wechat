---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": patch
"@agent-wechat/agent-wechat": minor
---

Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` token scope (which refuses the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.

Rollback note: earlier releases reject unknown keys in `server/config.toml` (`deny_unknown_fields`). If you add `allowUnsafeProtocol` (even `= false`) to `server/config.toml`, remove that line before downgrading to a previous version.
