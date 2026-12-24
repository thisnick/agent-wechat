---
"@agent-wechat/agent-wechat": patch
---

Keep connecting when the contact sync position can't be saved to the official profile. Before, one failed save at sign-in stopped the contact sync there, so push never became ready. A save that failed halfway is finished later, also when a newer position has arrived since.
