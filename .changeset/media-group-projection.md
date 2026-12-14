---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Keep photos and videos that were sent together as one group together, as the official client stores and lists them:

- **Profile**: a group member that arrives by sync (received, or sent from the phone) takes the group's time and the sort sequence after the previous member's, is marked in `packed_info_data` and recorded in `MessageGroupTimeInfo`, and keeps its group and `<media_expire_at>` when it is recalled. A member someone else sent is marked "not opened yet", so after a handoff the official client shows the group's size in bold until someone opens it there. A message that arrives in a second a group started in moves to the next second. Rows stored before this version are not changed.
- **Message pages**: one chat's messages are listed in sort-sequence order, and a page that ends inside a group runs on to the group's end (at most 100 more messages).
- **HTTP API & SDK**: messages carry `mediaGroup` with the group's `id`, `count` and `type`.
- **CLI**: `wx messages list` shows a grouped photo or video as `[Photo, group of 3]`.
- **`wechat-profile`**: adds `MediaGroup` (with `MediaGroup::with_media_expire_at`), `Message::media_group`, `apply_media_group_placement`, `apply_message_session_projection_with_unread_time`, `GroupPlacement`, `ProfileReader::media_group_extent`, `MEDIA_GROUP_TIME_SECONDS` and `MAX_MEDIA_GROUP_TAIL`.
