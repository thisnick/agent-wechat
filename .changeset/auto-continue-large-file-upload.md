---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Automatically continue interrupted large-file uploads across graceful daemon stops and crashes using their saved upload reservation, instead of leaving recipients with an unfinished upload notice. Automatic continuation stops after 3 hours, after 3 attempts across restarts, when the prepared source is missing or changed, or on cancellation or sign-out (settling to `needs_review`), while manual retries of pre-submission failures are unaffected by the 3-hour automatic window and explicit reservation rejections from WeChat stay `failed` (`file_upload_reservation_rejected`, non-retryable, with `serviceCode` preserved). Jobs in `reserving` or `submitting` and all other uncertain sends remain in `needs_review` and are never resent automatically.
