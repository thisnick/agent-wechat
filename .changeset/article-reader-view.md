---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
---

Client UI: read Official Account articles inside the app. A shared link to `mp.weixin.qq.com` has a **Read** action under its card, which opens the article in a reader: its title, account, author and publish time, then the body with headings, lists, quotes, code, tables, links and pictures. The daemon fetches the page and returns Markdown, as `wx messages article` does; the app never loads the page itself and shows no HTML from it. **Open original** opens the page in the browser, as the card still does. A removed article, a refusal from WeChat and a signed-out account each say so, with **Try again** where reading again can help. In the desktop app, article pictures load directly over HTTPS from WeChat's image hosts (`mmbiz.qpic.cn`, `mmbiz.qlogo.cn`) without a referrer; pictures on other hosts or that don't load are shown as links. The simulator's `receive_media` control takes `article_link`, `article_link_removed`, `article_link_refused` and `web_link`.
