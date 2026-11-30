---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Reduce post-drop video receive IDR hold and background keyframe request intervals, and enable slice-only 2-thread FFmpeg H.264/HEVC receive decoding without adding frame-threading buffering delay.
