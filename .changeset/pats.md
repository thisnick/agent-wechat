---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/agent-wechat": patch
"@agent-wechat/client-ui": minor
---

Pats (拍一拍) are received, shown, sent and recalled. A received pat, in a direct chat or a group, is stored the way the official client stores it, as a type 49 subtype 62 line, and no longer skipped. Reads give its sentence filled in with current names and a `summary` of kind `pat` (`fromId`, `pattedId`, `targetsSelf`, `template`, `suffix`); a group pat has no `senderId`. A pat never counts as unread and raises no desktop notification. Send one with `POST /sends` `{"kind": "pat", "threadId", "userId", "referenceMessageId"?}` or `wx messages send CHAT --pat USER [--pat-message MESSAGE]`; your own pat is stored from WeChat's reply. Recall your own pat within 120 seconds with the usual recall route. A recalled pat's row is deleted, as in the official client, and its `message.recalled` event says `removed: true`. The desktop app shows pats as centred grey lines, with "Pat" on a member's avatar menu and "Recall" on your own pat for two minutes. OpenClaw keeps pats in history but never starts a turn for one.
