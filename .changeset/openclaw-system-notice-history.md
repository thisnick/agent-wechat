---
"@agent-wechat/agent-wechat": patch
---

Show readable system notice text in OpenClaw history, search, and message lookup tools (for open-policy chats and the archive tools; current-chat tools still omit system notices in allowlist chats because a notice has no sender) instead of the unsupported-message placeholder, keeping the placeholder when a notice has no text, and mark returned lookup results as untrusted external content.
