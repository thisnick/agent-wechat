---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
---

Parse WeChat due message reminder cards as `template_notification` summaries instead of URL-less article cards, and expose their reminded target chat and message through an optional additive `reminder` field on messages delivered on the built-in reminders and service-notifications chats (resolving local `messageId` when a single matching message is saved).
