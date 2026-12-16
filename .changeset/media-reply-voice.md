---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Send a voice note as a reply to an earlier saved message. `wx messages send --voice` accepts `--quote-message-id` and `--quote-server-id`, and `POST /v1/accounts/{account}/sends` with `kind: "voice"` accepts an optional `quote` (requiring both `read` and `send` scope). Each upload piece of a quoted voice note carries `<extcommoninfo><refermsg>` in CGI 127 field 24, and when audio longer than 60 seconds is split into multiple voice notes, only the first note carries the reply. `wechat-protocol` adds `VoiceUpload::with_quote`, `VoiceUpload::quote` and `send_voice_with_quote`.
