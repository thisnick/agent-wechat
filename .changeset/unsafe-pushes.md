---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": patch
"@agent-wechat/agent-wechat": patch
---

Add the opt-in `unsafe-read` scope, the dedicated one-way SSE stream (`GET /v1/accounts/{account}/unsafe/pushes/stream`), push inbox listing/detail/ack routes, raw saved non-call message reading (`GET /v1/accounts/{account}/unsafe/messages/{id}/raw`), and hidden `wx unsafe pushes` / `wx unsafe message-raw` CLI commands (including the direct no-shell external handler runner `wx unsafe pushes listen`).

Raw unrecognized pushes stay sealed in the sidecar (`agent/control.sqlite`) and are never written to the official profile; audio and video call signaling is excluded. User handlers only observe pushes `agent-wechat` does not handle and can never replace, delay, or veto built-in processing—when a future release learns to handle a push or card subtype, built-in processing takes over automatically and that push will no longer reach user handlers.
