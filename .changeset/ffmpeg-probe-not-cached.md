---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Calls: when FFmpeg can't be started, or its encoder check fails or runs out of time, that result is no longer kept until restart, so the next video call checks again and finds FFmpeg's encoders. Starting FFmpeg also retries for a moment when Linux reports the file busy, which happens right after it is written.
