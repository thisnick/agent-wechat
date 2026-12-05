---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Ring for as long as the official WeChat clients do, and end an unanswered call the way they do (#969). An incoming direct call now stays answerable for 58 seconds from when it arrives (a conference invitation for 45), instead of 30 seconds from when it was sent, and an invitation sent more than 60 seconds ago is ignored. When nobody answers in time, the daemon now tells WeChat that it stopped ringing, as the official clients do, instead of dropping the call silently. An outgoing call that nobody answers within 60 seconds is now cancelled as unanswered rather than as hung up, and those 60 seconds now count from when the Invite is submitted, as in the official clients, instead of from WeChat's reply to it.
