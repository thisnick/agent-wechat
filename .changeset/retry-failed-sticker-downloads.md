---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`, so the desktop and web client show **Retry** for them. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.
