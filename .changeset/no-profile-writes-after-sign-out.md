---
"@agent-wechat/cli": patch
---

After `wx auth logout --local`, the daemon no longer writes to the account's local profile. Before, work that was still waiting for WeChat when you signed out, such as a WeCom contact lookup, a transfer status check or a recall, could save its result afterwards. Results WeChat already accepted are kept and saved after the next sign-in.
