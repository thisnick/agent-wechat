---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Calls: let a client say whether it watches the incoming video. `call.watch` and `wx calls session watch on|off` turn it off and on during a video call, for everyone or for one participant. While it is off, the daemon doesn't decode or deliver the video, asks for a lower bitrate in direct calls, and unsubscribes from the participant in group calls.
