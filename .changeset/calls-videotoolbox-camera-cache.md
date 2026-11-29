---
"@agent-wechat/desktop": patch
"@agent-wechat/cli": patch
---

Use macOS VideoToolbox hardware encoding (`hevc_videotoolbox` / `h264_videotoolbox`) for outgoing call video when available with automatic runtime fallback to `libx265`/`libx264` (and `WX_CALL_SW_ENCODE=1` opt-out), and cache FFmpeg camera listings with fresh enumeration before opening macOS cameras.
