---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/shared": minor
---

Send a synced Favorites note as a native WeChat card with `wx favorites send`, the HTTP API or the TypeScript SDK. The note body and attachments must be cached locally. Retrying with the same idempotency key returns the original operation.

Reading a note with Chinese text or emoji near the start of the HTML body no longer panics.
