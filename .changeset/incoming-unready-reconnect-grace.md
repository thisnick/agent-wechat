---
"@agent-wechat/cli": patch
---

Hold acknowledged incoming direct and legacy voice call offers across brief listener reconnect gaps (up to 5 seconds, bounded by the offer's ring limit) instead of dropping the offer immediately when a listener reconnects between pre-answer polls, at poll handoff, or during the initial ringing ACK reply. Gaps longer than 5 seconds now also end the offer locally even during an in-flight pre-answer poll (rather than waiting for the poll to return), freeing the call slot without sending Reject, Exit, or VoipShutDown.
