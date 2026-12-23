---
"@agent-wechat/agent-wechat": patch
---

Wake the originating OpenClaw session when a call placed or joined through `wechat_call` ends by capturing the session event target at call start and delivering the outcome via `api.runtime.system.enqueueSessionEvent` (replacing the removed `requestHeartbeatNow` call, with a fallback for older hosts). Outbound and tool-joined calls now also report back when unanswered, cancelled, failed, or ended without a transcript summary.
