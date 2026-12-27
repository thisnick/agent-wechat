---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

The daemon now raises its own limit on open files when it starts. On macOS, the desktop app's hub started with a limit of 256, which one signed-in account could use up while the app loaded chats and contacts. The hub then failed requests with `profile_unavailable` or `operation_failed` and stopped answering, including `GET /health`, until the app was restarted.
