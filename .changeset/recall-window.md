---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
---

Fix recalls of old messages that did nothing but were reported as done. WeChat answers a recall that comes too late as if it had worked, so the message showed as recalled in your own history while the other person still had it. Such a recall is now refused with `recall_window_expired`, and nothing changes on either side. As in the official app, most messages can be recalled within 2 minutes of sending and files within 3 hours. Call records, transfers, red packets, and messages to official accounts or built-in chats such as File Transfer can't be recalled; those requests fail with `not_eligible`.
