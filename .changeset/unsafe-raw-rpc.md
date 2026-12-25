---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": patch
"@agent-wechat/agent-wechat": minor
---

Add the opt-in `allowUnsafeProtocol` server configuration switch, the dedicated `unsafe-rpc` and `unsafe-save` token scopes (which refuse the owner token and `admin` directly as an accident guard), the hidden `POST /v1/accounts/{account}/unsafe/rpc` route and `wx unsafe rpc` CLI command for raw authenticated short-link requests with body-free idempotency receipts and zero body logging, simulator support, and an OpenClaw gateway facade block on `/unsafe/*`.
