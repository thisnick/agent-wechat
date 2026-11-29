---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Retry bodyless desktop hub `GET`/`HEAD` reads once after a brief transport disconnect without retrying mutations, uploads, or timeouts. Watch the bundled local hub process directly so unexpected exits, clean stops, port conflicts, and official WeChat conflicts surface a `Troubleshoot` link to a dedicated Troubleshoot section in Desktop settings (with manual Start, Restart, Stop, Cancel, and issue-reporting controls instead of silent auto-restarts), while keeping Settings, hub switching, and Quit responsive during slow startups.
