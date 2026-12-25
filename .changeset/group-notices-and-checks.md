---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Read group notices and safety checks that WeChat sends as system controls, and report more about messages and refused sends.

- A renamed group, an invitation and similar notices appear in the chat as system messages. They were skipped.
- The result of WeChat's safety check of a message, such as a shared link it wants shown folded, is saved with the message and returned as `security`. A `message.updated` event reports it with `change: "security_checked"`.
- System controls whose sender is the group itself are read. They were skipped as unreadable.
- A message has `serverSequence`, the number WeChat gave it in the account's sync.
- A send that WeChat refused has `serviceCode`, WeChat's own code, next to `errorCode`.
- `wechat-profile` can read and save a message's safety check (`MessageSecurity`, `apply_message_security`).
