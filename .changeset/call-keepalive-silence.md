---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Send paced silent audio frames during active direct and older-style voice calls when no local audio frames are arriving (for example, when no media client is attached, the microphone is unavailable or disconnected, or local audio output is paused). Previously, sending nothing for about 31 seconds caused an official peer to end the call as interrupted.
