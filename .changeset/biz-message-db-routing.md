---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Write new official-account, service, notification and enterprise messages to `message/biz_message_0.db` instead of `message/message_0.db`, matching the official Linux client's message database routing. Existing profiles without `biz_message_0.db` initialize it on demand, and chats with earlier messages in `message_0.db` continue to read, search, page, recall and repair across both databases without duplicates. `wechat-profile` adds `BIZ_MESSAGE_DATABASE`, `is_business_message_peer`, `is_classified_account` and `apply_initialize_biz_messages`.
