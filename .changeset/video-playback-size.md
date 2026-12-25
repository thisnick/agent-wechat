---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Prepare the playback copy of a sent video by the official Linux client's rules.

- Its longest edge was limited to 720 pixels, so a 1080 x 1920 video played at 404 x 720 on the receiving phone. The limit is now 1,280 pixels for videos up to two minutes and 960 pixels for longer ones, and a reduced frame's shorter edge is a multiple of 16.
- A video already within the size, frame rate and bitrate limits is no longer encoded again. Its container and per-stream metadata, chapters, extra tracks and H.264 SEI units are still removed, and an oversized copy falls back to encoding within the 25 MiB cap.
- Frame rate and bitrate no longer rise above the source's, including for slower unevenly timed videos. A 24 fps, 450 kbit/s video was sent at 30 fps and nearly four times its size.
- HDR video (HLG and PQ) is converted to standard-range BT.709 using `zscale` when available, with a built-in `lut3d` fallback when FFmpeg lacks `zscale`.
- Up to 10% damaged frames no longer stop a send, while sources with more than 10% damaged video or audio frames are refused.
- Preparation no longer decodes the whole source an extra time to count its frames.
