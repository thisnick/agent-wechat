---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Call requests (dial, answer, sync and hang up) on the async transport reuse the account's cached connection ticket, like other requests, instead of doing a security handshake for every request. A call request uses a ticket only while it is under 15 minutes old, and a failed request drops the ticket without being sent again.
