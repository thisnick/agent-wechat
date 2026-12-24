---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/rust-crates": minor
---

Turn a voice note into text with WeChat's own transcription: `wx messages transcribe MESSAGE_ID` or `POST /v1/accounts/{account}/messages/{message}/transcript`. The daemon downloads the note if needed, sends its audio to WeChat and saves the text with the message, as the official app does. The message then has it as `transcript`, with the `provider` that made it, and asking again returns the saved text. OpenClaw's own voice transcription is unchanged. `wechat-protocol` gets the requests behind it as `check_voice_trans`, `upload_voice_for_trans` and `get_voice_trans_result`. `wechat-profile` reads and saves these results with `Message::saved_transcript`, `Message::saved_translation` and `apply_message_result`, and a recall now removes them, as in the official app. Thanks @teest114514 for the original implementation.
