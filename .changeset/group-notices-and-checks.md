---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": patch
---

Read group template notices and group-named system controls, and report WeChat's refusal code on refused text and media sends (thanks @lazyalex616).

- Group template notices such as a renamed group, an invitation or a QR code join appear in the chat as system messages, matching the official Linux client's supported template types and desktop plain-text fallback, and reading official-written rows that keep their group prefix. System notices (type 10000, both plain and template) never increment unread counts.
- Group system controls whose envelope names the group itself are handled instead of skipped as unreadable, and stored group pin notices with that prefix are read cleanly.
- Refused text sends expose WeChat's result code in `serviceCode` alongside `errorCode`, and refused media sends also expose it at `result.serviceCode`.
- `wechat-profile` allows an empty sender on projected system notices, matching the official client.
