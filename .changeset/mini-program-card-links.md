---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/agent-wechat": minor
---

Expose read-only Mini Program card (`49/33` and `49/36`) link details (`appId`, `appUsername`, `pagePath`, and `hasShareToken`) on single-message reads (`GET /v1/accounts/{account}/messages/{id}` and `wx messages get`) without returning raw share tokens, while omitting them from message and chat lists, search, exports, events, quoted/combined cards, and OpenClaw inbound model text.
