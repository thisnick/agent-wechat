---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/cli": patch
---

Parse shared contact cards across message types `42` (personal, Official Account, Photo Account), `66` (WeCom / OpenIM), and `67` (WeCom Customer Support) into structured `MessageSummary::ContactCard` payloads, including `@chatroom` / `@im.chatroom` prefix handling, verified Official Account metadata, WeCom organization labels (`openimdesc`), and quoted `42` / `66` cards.
