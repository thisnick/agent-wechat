---
"@agent-wechat/cli": minor
"@agent-wechat/agent-wechat": minor
"@agent-wechat/desktop": minor
---

Raise the native direct and group call duration limit from 20 minutes to 24 hours (older-style incoming voice calls remain at 20 minutes), align the client UI cap warning to 23:55 and format multi-hour call timers as `HH:MM:SS`, and allow OpenClaw `calls.voice.maxDurationSeconds` up to 86,400 seconds (keeping the 3,600-second default).
