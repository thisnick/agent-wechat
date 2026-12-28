---
"@agent-wechat/cli": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Pictures you are looking at now download before the ones waiting behind them. The picture you opened comes first, then the ones in the open chat, then pictures you opened in other chats. Pictures nobody has seen, voice notes and files keep their order, and the one that has waited longest still gets a turn. API clients can say that a person is looking with `?view=screen` or `?view=open` on a picture's `media-transfers` request.
