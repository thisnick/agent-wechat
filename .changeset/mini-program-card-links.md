---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Expose read-only Mini Program card (`49/33` and `49/36`) link details in an optional `miniProgram` object (`appId`, `appUsername`, `pagePath`, and `hasShareToken`) on single-message reads (`GET /v1/accounts/{account}/messages/{id}` and `wx messages get`) without returning raw share tokens. `summary` stays identical between list and single-message reads, and `miniProgram` is omitted from message and chat lists, search, exports, events, quoted/combined cards, and OpenClaw inbound model text.
