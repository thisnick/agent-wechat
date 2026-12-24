---
"@agent-wechat/cli": patch
---

Moments: if the account signs out while a like, unlike, comment or comment deletion is being sent, its result is no longer written to the profile afterwards. A comment WeChat accepted is still recorded as accepted and is not sent again.
