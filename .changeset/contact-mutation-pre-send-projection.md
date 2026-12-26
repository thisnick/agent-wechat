---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Mark Official Account menu clicks (`profileProjection: "not_applicable"`) at admission, clear `profileProjection` to `"not_applicable"` when unsubmitted contact mutations are cancelled, recovered, or failed before sending, allow interrupted `phase = "projecting"` menu clicks to recover without profile writes, and let legacy cancelled or non-partial failed contact mutations compact and retire normally instead of blocking rollback or staying pinned in retention.
