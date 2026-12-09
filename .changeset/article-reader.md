---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": minor
---

Read Official Account articles as Markdown. `GET /v1/accounts/{account}/messages/{id}/article` (scope `read`), `wx messages article MESSAGE_ID` and the SDK's `messageArticle` return the article a saved message links to: its title, author, account name, publish time and the body as Markdown. The daemon asks WeChat to open the page for the account, fetches it over HTTPS without running scripts, and stores nothing; only `mp.weixin.qq.com` links are read, and redirects that leave that host are refused. The address WeChat authorizes is a credential for the account's web session, so it stays inside the daemon and is never returned. New error codes: `article_link_required` (409), `article_unavailable` (502) and `article_upstream_rejected` (502).

`wechat-protocol` gains the `webview_a8key` module (the five `geta8key` requests, their route selection and the Linux web view's User-Agent) and `NativeClient::resolve_web_a8key`.
