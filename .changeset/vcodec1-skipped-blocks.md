---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Calls: show incoming video from phones with far fewer misplaced blocks. Phones often send WeChat's own Vcodec1 format, where a block marked as skipped does not move; the converted H.264 stream let decoders guess a movement for it.
