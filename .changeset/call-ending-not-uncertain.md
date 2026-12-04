---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Fix a call that ends as soon as it is placed, for example when the other side declines at once, sometimes reporting `uncertain` before `ended`. The client shows `uncertain` as a call whose outcome is unknown.
