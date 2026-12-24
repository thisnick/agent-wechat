---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Video calls are less likely to fail with "ffmpeg has no available H265 encoder" when FFmpeg is slow to start on a busy computer. The checks for its encoders, decoders and options now share 10 seconds, instead of each having to finish within 3.
