---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Add Official Account custom menu inspection (`wx official-accounts menu <ID>`), idempotent menu clicks (`wx official-accounts menu click <ID> --button-id <N> --key <KEY>`), and read-only subscribe-message notification settings (`wx official-accounts notices <ID>`), along with the matching HTTP routes, TypeScript SDK methods, and Linux-verified `wechat-protocol` codecs. Thanks to `@teest114514` for the initial menu-click and subscribe-message protocol work in #1455.
