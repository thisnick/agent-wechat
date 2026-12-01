---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Calls: send video with less delay. Frames used to wait for the frames after them in several places; now each one is sent as soon as it is encoded. Measured from camera to encoder output, this takes about 370 ms off the desktop app and 170 to 200 ms off `wx calls`. Video the daemon converts takes about 200 ms less, and received video it converts to JPEG about 65 ms less. On macOS, hardware encoding now calls VideoToolbox directly instead of through FFmpeg, which takes another 0.2 s off.
