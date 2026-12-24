---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Keep `idempotency_key_expired` and other store errors intact on `GET /v1/accounts/{account}/sends/by-idempotency-key` instead of masking them as `not_found`, and allow retrying unreceived single-media, batch, and text sends with their original idempotency key and uploaded sources after Check status confirms `404 not_found`.
