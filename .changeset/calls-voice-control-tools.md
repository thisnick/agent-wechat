---
"@agent-wechat/agent-wechat": minor
---

Voice calls on Gemini Live and `gpt-realtime-2.1` can hang up and invite people without asking the agent. Anyone on the call can ask the speech model to hang up; it says goodbye first and hangs up once that has played, or straight away if someone talks over the goodbye, and in a conference only leaves. In a conference with owner tools, it can also ring group members listed in `outboundAllowTo`.
