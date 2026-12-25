---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Prepare the playback copy of a sent video at the official Linux client's size. Its longest edge was limited to 720 pixels, so a 1080 x 1920 video played at 404 x 720 on the receiving phone. The limit is now 1,280 pixels for videos up to two minutes and 960 pixels for longer ones, and a reduced frame's shorter edge is a multiple of 16.
