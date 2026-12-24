---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Set WeChat reminders about messages: `wx messages reminders add|list|remove`, or `GET` and `POST /v1/accounts/{account}/message-reminders` and `DELETE` on one of them. WeChat keeps the reminders, so the list has those set on a phone too. `wechat-protocol` gets `create_message_reminder`, `message_reminders` and `remove_message_reminder` for the requests behind it. Thanks @teest114514 for the original implementation.
