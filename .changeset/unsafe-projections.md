---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": patch
"@agent-wechat/agent-wechat": patch
---

Add the opt-in `unsafe-save` scope, local message projection and undo routes (`POST /v1/accounts/{account}/unsafe/projections/messages`, `DELETE /v1/accounts/{account}/unsafe/projections/{id}`), and hidden `wx unsafe project message|undo` CLI commands.

Projected messages are written to the exclusively owned official profile with body-free sidecar provenance (`origin: "unsafe_local"`, `unread: false`, zero sync cursor changes, zero downloads or network calls, ignored by OpenClaw), exclude call records and VoIP XML, can be undone per row before real sync arrives (undo never recalls on WeChat), and are automatically superseded whenever authoritative real sync delivers the same `(threadId, serverId)`—even on differing body, type, or time.
