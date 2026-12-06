---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/cli": patch
"@agent-wechat/shared": patch
---

OpenClaw now gives the model a shared sticker (app message subtype 8) as an image, as it does for an ordinary sticker, instead of "[Unsupported WeChat app message subtype 8]"; `wechat_history` lists it as a sticker. The other upload-notice form (131), Relative Card records (2002) and the other transfer form (2011) never start a turn and are left out of group context, like upload notices, transfers and red packets already. `wx messages list` prints `[File]`, `[Sticker]`, `[Chat History]`, `[Mini Program]` or `[Channels]` for an app message with no text, instead of `[Shared content]`.
