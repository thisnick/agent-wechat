---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Stopping or restarting the daemon while an outgoing photo, video, file, or voice send is queued or still preparing (or verifying an already-uploaded copy before submission), or while an attachment is downloading, now pauses the job so it resumes automatically on restart instead of failing with `media_worker_stopping`. Sends already in an uncertain upload, reservation, or submission phase still end `needs_review` and are never resent automatically.
