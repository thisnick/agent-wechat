---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/cli": patch
---

When a call client sends audio faster than it plays and fills the daemon's eight-second queue, the media socket now sends `call.error` with code `capacity` before it closes, and the daemon logs `media-pcm-queue-full`. Previously the call ended without a reason. The limit is unchanged: clients keep longer replies in their own buffer and send them as they play. Audio sent while a call is ending no longer fills the queue.
