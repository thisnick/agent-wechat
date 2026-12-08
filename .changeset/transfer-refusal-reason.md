---
"@agent-wechat/cli": patch
---

A refused transfer accept or refuse now says why in `refusal`: `real_name_required` when the account hasn't completed real-name verification for WeChat Pay (the refusal seen in live testing), or `other`. WeChat's own message stays in `errorMessage`.
