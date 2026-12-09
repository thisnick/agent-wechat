---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": minor
---

Edit and remove WeCom (`@openim`) contacts the way the official client does. `PATCH /v1/accounts/{account}/contacts/{id}` sets or clears a WeCom contact's remark, `DELETE` removes the contact and keeps the chat history, and `PUT .../threads/{id}/pin` and `PUT .../threads/{id}/notifications` pin and mute a WeCom chat. Each sends one CGI 806 request, writes nothing locally, and finishes when contact sync brings the change; an edit replaced by a later edit of the same setting before sync finishes as `superseded`. The thread routes answer a WeCom chat with a contact operation carrying the same `action` and `targetId`, which `wx chats` and the TypeScript SDK accept. When sync pins or unpins a WeCom chat, its chat-list time moves to now, as in the official client, and WeCom chats now report `pinned` and `muted` in `GET /threads` and send `thread.updated` when either changes. WeCom contacts now return a `privacyVersion` for remark edits next to `privacyUnavailable`. WeCom contacts take no labels: setting them fails with `wecom_labels_unsupported` (400).

The `Idempotency-Key` header is now optional on `PATCH` and `DELETE /v1/accounts/{account}/contacts/{id}`: with one, a repeat returns the original operation; without one, each request is its own attempt.

`wechat-protocol` adds `openim::oplog_request` and `OpenImOplog` for the CGI 806 changes, and `wechat-profile` adds `apply_openim_pin_transition`.
