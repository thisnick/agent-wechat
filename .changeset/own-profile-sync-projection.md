---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Project incoming NewSync own-profile commands (`1` `ModUserInfo`, `35` `ModUserImg`, and `44` `UserInfoExt`) directly into `contact.db`, `head_image.db`, and `own-profile-ext`, and refresh open profile views and avatars live over SSE when profile, avatar, or Moments cover changes arrive from another device.
