---
"@agent-wechat/cli": patch
---

Normalize display rotation when finalizing saved call video recordings (`video-rx-track-*.mp4`) so constant-portrait and mid-call phone-rotation recordings play upright in ordinary media players: constant-orientation H.264/H.265 streams use lossless stream copy with MP4 display rotation, mixed-orientation streams re-encode upright across mid-call rotation and resolution changes with stream-copy fallback, and mid-call recording starts request a fresh keyframe and omit empty video tracks.
