---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
---

Add Minimized Groups (folded chats) to the desktop and web client UI:

- Collapsed chats (`folded: true`) are grouped under a single **Minimized Groups** row in the chat list, positioned at the newest folded chat's timestamp below pinned threads, with a quiet muted unread dot and latest preview, and excluded from loud main unread badges.
- Add the `/{server}/{account}/chats/minimized` drill-in route with a `← Minimized Groups` header, folded conversation list, empty state, and hover/context actions to move chats out of Minimized Groups, unmute, or pin.
- Add a **Minimize** toggle in Conversation Details below **Mute notifications** (`Pin → Mute → Minimize`), disabling Minimize with an accessible info popover when a chat is unmuted (`fold_requires_mute`) and surfacing `wecom_unpin_rejected` partial outcomes clearly.
- Accept `contact_mutation` receipts alongside `group_mutation` in thread preference controllers so WeCom pin, mute, and fold updates settle cleanly.
