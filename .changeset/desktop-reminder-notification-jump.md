---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Clicking a desktop notification for a due message reminder now opens the original chat at the reminded message (using the structured `reminder` target exposed on due reminder cards), falling back with the reminder list's notice wording if the message cannot be found in history and suppressing notices if the jump is cancelled.
