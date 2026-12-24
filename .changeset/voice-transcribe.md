---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Turn a voice note into text with WeChat's own transcription: `wx messages transcribe MESSAGE_ID` or `POST /v1/accounts/{account}/messages/{message}/transcribe`. The daemon downloads the note if needed and sends its audio to WeChat, and doesn't store the text. OpenClaw's own voice transcription is unchanged. `wechat-protocol` gets the requests behind it as `check_voice_trans`, `upload_voice_for_trans` and `get_voice_trans_result`. Thanks @teest114514 for the original implementation.
