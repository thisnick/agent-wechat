---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Translate a text message with WeChat's own translation: `wx messages translate MESSAGE_ID --to en` or `POST /v1/accounts/{account}/messages/{message}/translate`. The result names the language it was translated from and has WeChat's credit, and the daemon doesn't store it. `wechat-protocol` gets `translate_texts` and `detect_text_language` for the requests behind it. Thanks @teest114514 for the original implementation.
