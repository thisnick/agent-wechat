---
"@agent-wechat/cli": patch
---

When several images and videos are sent together, an item that the connection dropped before its upload began is now sent again once, in its place, so a short network fault no longer leaves a gap in a set. An item whose outcome is unknown is still never sent again.
