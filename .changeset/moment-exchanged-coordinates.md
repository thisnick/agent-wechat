---
"@agent-wechat/cli": patch
"@agent-wechat/shared": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
---

The place of a Moments post whose saved latitude and longitude are exchanged is now read in the right order, when the saved latitude is beyond 90 degrees and so can't be one. Other exchanged pairs can't be recognized and stay as saved.
