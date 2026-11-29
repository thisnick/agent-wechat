---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Switch desktop call and local preview JPEG IPC to raw binary Tauri channels (`InvokeResponseBody::Raw`) with `document.visibilitychange` pause, strict 1-batch `requestAnimationFrame` ack credit (1500 ms visible stall net), and per-attach generation error gating.
