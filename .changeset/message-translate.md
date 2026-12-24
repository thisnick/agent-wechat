---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Translate a message with WeChat's own translation: `wx messages translate MESSAGE_ID --to en` or `POST /v1/accounts/{account}/messages/{message}/translation`. It works for a text message, the text of a reply, and a voice note that was turned into text. The translation is saved with the message, as the official app does, and the message then has it as `translation`, with the `provider` that made it. Another language replaces it, and `--clear` or `DELETE` on the same route removes it. `wechat-protocol` gets `translate_texts` and `detect_text_language` for the requests behind it. Thanks @teest114514 for the original implementation.
