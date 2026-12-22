---
"@agent-wechat/cli": minor
"@agent-wechat/agent-wechat": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Add end-to-end support for WeChat partial-text quoted replies (`<partialtext>`): verify and expose selected quoted excerpts on receive (`NativeQuoteReference.partial`) across text and photo/video/sticker replies, pass quoted excerpts accurately to OpenClaw agents, send verified partial quotes via API (`QuoteSendReference.partial`) and CLI (`wx messages send --quote-text/--quote-occurrence`, `wx stickers send`), and add a selection-hover Quote pill and partial-quote composer preview in the client UI.
