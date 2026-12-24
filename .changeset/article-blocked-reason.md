---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

`wx messages article`, `wx favorites article` and `wx moments article`, and the matching HTTP routes, answer `article_blocked` if WeChat sends the read to its blocked-page notice instead of the article. This hasn't been confirmed with a real article yet. The command prints "WeChat blocked this page" and doesn't suggest a retry, and the app says that WeChat didn't open the article. Thanks to @teest114514.
