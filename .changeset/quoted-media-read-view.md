---
"@agent-wechat/cli": patch
---

Resolve quoted message references through the owned profile reader (opened once) and read view for photo, video, voice, and media batch replies so concurrent profile writes no longer fail admission with `503 profile_busy` or copy the full profile.
