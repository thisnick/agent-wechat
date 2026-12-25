---
"@agent-wechat/agent-wechat": patch
---

Use OpenClaw's async realtime voice provider and session lookup APIs (`resolveConfiguredRealtimeVoiceProviderAsync` and `getSessionEntryAsync`) and `onPreparedAgentRunStart` for voice consultations, keeping fallbacks for older supported OpenClaw releases, and validate against OpenClaw 2026.12.20.
