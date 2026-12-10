---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Client UI: fix three WeCom (`@openim`) contact and chat bugs:

- Allow editing remarks on WeCom contacts that have a `privacyVersion` without Moments `privacy` settings, keeping Moments privacy controls hidden and settling remark saves cleanly when contact sync delivers the updated remark.
- Accept `contact_mutation` operation receipts for WeCom direct-chat pin and mute changes (across `awaiting_contact_sync`, already-applied no-ops, and superseded edits) while keeping strict account, target, action and state validation.
- Pass `groupId` when searching a WeCom (`@openim`) member from an ordinary `@chatroom` group (including from Conversation details' member list), and show a clear message when a WeCom lookup fails with `wecom_context_required`.
