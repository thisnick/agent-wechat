---
"@agent-wechat/cli": patch
---

Hold acknowledged incoming direct and legacy voice call offers across brief listener reconnect gaps (up to 5 seconds, bounded by the offer's ring limit) instead of dropping the offer immediately when a listener reconnects between pre-answer polls or at poll handoff.
