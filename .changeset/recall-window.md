---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
---

Recalling a message after its recall time has passed is refused with `recall_window_expired`. Before, WeChat's answer to such a request was read as success: the message showed as recalled in your own history while the other person still had it.
