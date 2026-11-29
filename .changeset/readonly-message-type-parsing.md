---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/cli": patch
---

Parse stored VoIP call records (type `50`) and read-only AppMsg subtypes (`24` notes, `33`/`36` Mini Programs, `63` Channels Live, `2000` WeChat Transfers with status/amount/memo, and `2001` Red Packets and group Split Bills) into structured `MessageSummary` payloads while omitting private transport IDs, payment tokens, and upgrade links.
