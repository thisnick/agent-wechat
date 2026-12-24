---
"@agent-wechat/cli": patch
---

After `wx auth logout --local`, the daemon no longer writes to the account's local profile. Before, work that was still waiting for WeChat when you signed out, such as a WeCom contact lookup, a transfer status check or a recall, could save its result afterwards. Recalls, group and contact changes, forwards and sticker lists that WeChat already accepted are kept and saved after the next sign-in. For sent media, run `wx media-jobs repair-writeback` after signing in. A transfer status or a Moments change is corrected when it is next read from WeChat.
