---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Decode strict video stream-copy verification single-threaded (`-threads 1`) so FFmpeg's frame-threaded H.264 decoder cannot miss concealed damaged B-frames and accept a damaged video without re-encoding it.
