---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Stopping or restarting the daemon while an outgoing photo, video, file, or voice send is queued or still preparing (or verifying an already-uploaded copy before submission), while an attachment or favorite is downloading, or while a sticker job is in a safe non-submitting step now pauses the job so it resumes automatically on restart instead of failing. Sends and sticker actions already in an uncertain upload, reservation, or submission phase still end `needs_review` and are never resent automatically.
