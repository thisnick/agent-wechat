---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Post to Moments and delete your own posts, as the official Linux client does. `POST /v1/accounts/{account}/moments` publishes a text post (`{"content": {"kind": "text", "text"}, "visibility", "mentions"}`) with visibility everyone, only me, visible to or hidden from chosen people and contact labels, and up to ten mentions. It takes an idempotency key and runs as a `moment_post` job: the same key and body return the same job, another body under the key is a conflict, and a post whose outcome is unknown stops at `needs_review` and is never sent again. Once WeChat accepts it, the feed's first page is read again and the post's publish record is kept in the profile, in the official `sns.db` format. `DELETE /v1/accounts/{account}/moments/{id}` deletes your own post, takes no key, and removes it from the feed and from the stored posts. The CLI adds `wx moments post` and `wx moments delete`, and the TypeScript SDK `postMoment` and `deleteMoment`.

`wechat-protocol` adds the post XML builder (`post_timeline_object`), the post request and reply (CGI 209, without the device report), the post client ID, and the post-deletion request (CGI 218), with `NativeClient` methods. `wechat-profile` adds `stage_publish_data`, `apply_moment_published` and `apply_moment_deleted`. The account sidecar gets migration 17 (`moment_posts`).
