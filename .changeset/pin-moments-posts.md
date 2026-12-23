---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Moments: pin your own posts. `wx moments pin POST_ID` and `wx moments unpin POST_ID`, `PATCH /v1/accounts/{account}/moments/{id}` with `{"pinned": true}` or `{"pinned": false}` (scope `send`) and the SDK's `setMomentPinned` pin a post to the top of your album or take the pin away, and return the post. Repeating a request is harmless, so none takes an idempotency key. Each post gains `pinned`, and `wx moments list --author WXID --pinned` or `GET /v1/accounts/{account}/moments?author=WXID&pinned=true` lists the posts someone pinned. Pins are saved in the profile where the official Linux client saves them.

In the Rust crates, `wechat-protocol` adds `moments_pin` and `moments_pinned` with their codecs, and `UserPage` gains `pinned`, `pinned_next` and `pinned_skipped`; `wechat-profile` adds `stage_moment_pin`, `apply_moment_pin`, `apply_pinned_moments`, `MomentTimeline::pinned` and `MomentPost::is_top`.

Thanks @teest114514 for the first version of the pin request, in #1394.
