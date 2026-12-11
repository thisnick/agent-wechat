---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Client UI: keep conversations scrolled to the latest messages when images load and when sending new messages by preloading thumbnail previews before swapping out the loading skeleton, avoiding a brief error flash when cached assets start loading, and mounting each pending attachment as its own scroller item instead of an always-present empty placeholder.
