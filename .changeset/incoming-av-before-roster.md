---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Fix an ordering bug where incoming direct calls could stop ringing after a few seconds when a `LiveSync` AV update arrived before the caller's member ID was bound by a roster update.
