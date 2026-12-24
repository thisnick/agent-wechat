---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Recall up to 100 messages of one chat together with `wx messages recall ID... --server-id SERVER_ID...` or `POST /v1/accounts/{account}/messages/recall`. WeChat gets one request for all of them, and the result has one entry per message, because messages of the same batch can end differently. If one of them is too old to recall, nothing is recalled and the error names the messages that are too old. `wechat-protocol` gets `recall_messages` for the same request. Thanks @teest114514 for the original implementation.
