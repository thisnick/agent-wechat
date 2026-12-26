---
"@agent-wechat/client-ui": patch
---

Keep the inline translation language picker menu inside the message list (never covering the chat header or composer), dismiss it when its message scrolls out of view, and reposition open message menus (both the translation language picker and the message overflow menu) when content above changes height. Release follow-the-bottom chat scrolling when the reader drags the scrollbar or moves focus upward with Tab right after an automatic scroll.
