---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

When several images and videos are sent together, an item whose connection drops before WeChat could have accepted the message (before upload or during post-upload readback) is now retried automatically in place up to two times with exponential backoff (2 s, then 8 s), preserving set order without consuming manual retry attempts. Once one item exhausts both automatic retries, later items skip automatic retries until an item succeeds again. Shutdown, disconnect, or network suspension during the wait pauses the batch so it resumes cleanly, and cancelling stops the wait. An item whose outcome is unknown still ends `needs_review` and is never retried automatically.
