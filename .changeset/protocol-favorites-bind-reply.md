---
"@agent-wechat/rust-crates": patch
---

`wechat-protocol`: the tags in a `favorites_bind_tags` reply are no longer marked `deleted`. In that reply the field read as the deletion flag is 1 for a tag the request created.
