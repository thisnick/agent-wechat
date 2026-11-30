---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Calls connect, answer and hang up faster: call requests on the async transport reuse the account's recent security handshake, for at most 15 minutes, instead of doing a new one for every request. If a request's exchange with the server fails, the next one starts with a new handshake; the failed request is never resent.
