---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Client UI: standardize native modal dialogs across chats, contacts, groups, calls, Moments, Favorites, stickers, articles, and red packets onto a shared `<Dialog>` primitive with unified framing and `::backdrop`, top-layer `showModal()` lifecycle, focus restoration, drag-release-safe backdrop dismissal, and synthetic portal event isolation.
