---
"@agent-wechat/agent-wechat": patch
---

Avoid the deprecated synchronous `runtime.agent.session.getSessionEntry` call during OpenClaw tool visibility checks when `getSessionEntryAsync` is available (OpenClaw 2026.12.20+ and January 2027+), deciding visibility for owner-only tools (`wechat_contacts`, `wechat_contact_request`, `wechat_text_status`) from the synchronous tool context while keeping the strict asynchronous stored-session checks before and after every tool execution.
