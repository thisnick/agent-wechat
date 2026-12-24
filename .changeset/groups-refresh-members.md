---
"@agent-wechat/cli": patch
---

`wx groups refresh` now reads the group's member list too, so it corrects a saved list of administrators that was out of date. It also renews the session once when WeChat says in the group details reply that the session has ended, instead of failing.
