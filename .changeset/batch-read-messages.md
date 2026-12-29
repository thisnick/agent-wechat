---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Read up to 100 saved messages in one request with `POST /v1/accounts/{account}/messages/batch` (`{"messageIds": [...]}`) or `wx messages batch ID...`, and `client.messagesBatch` in `@agent-wechat/shared`. Found messages come back in the order their IDs were first given, and IDs not saved locally are listed in `missingIds` without failing the request. The endpoint reads saved history only and never downloads from WeChat.
