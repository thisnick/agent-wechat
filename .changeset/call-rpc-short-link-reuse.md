---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Calls connect, answer and hang up faster: call requests on the async transport reuse the account's recent security handshake, for as long as WeChat's server allows, instead of doing a new one for every request.
