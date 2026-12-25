---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Prepare the playback copy of a sent video by the official Linux client's rules.

- Its longest edge was limited to 720 pixels, so a 1080 x 1920 video played at 404 x 720 on the receiving phone. The limit is now 1,280 pixels for videos up to two minutes and 960 pixels for longer ones, and a reduced frame's shorter edge is a multiple of 16.
- A video already within the size, frame rate and bitrate limits is no longer encoded again. Its metadata, such as the location, is still removed.
- Frame rate and bitrate no longer rise above the source's. A 24 fps, 450 kbit/s video was sent at 30 fps and nearly four times its size.
- HDR video is converted to standard range when FFmpeg has the `zscale` filter.
- A few damaged frames no longer stop a send.
- Preparation no longer decodes the whole source an extra time to count its frames.
