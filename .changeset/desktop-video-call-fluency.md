---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
"@agent-wechat/cli": patch
---

Speed up desktop video calls by probing macOS VideoToolbox H.264/HEVC encoders, caching FFmpeg camera enumeration, producing an unrotated local self-view JPEG from the same Unix FFmpeg capture process, streaming desktop call video over raw binary Tauri channels, pre-warming audio on call start, and moving camera/audio switches off the call actor loop.
