---
"@agent-wechat/agent-wechat": minor
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Add Official Accounts reading support: list, inspect, refresh and read the combined article feed (`wx official-accounts list|get|refresh|feed`), select secondary articles from multi-article pushes (`wx messages article <ID> --item <N>` and `GET /messages/{id}/article?item=<N>`), parse full multi-article pushes and template notification cards, and browse Official Accounts and their articles in the app's new Official tab.
