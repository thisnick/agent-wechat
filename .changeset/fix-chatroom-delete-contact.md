---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Handle incoming sync command 4 (`DelContact`) for existing `@chatroom` groups the way the official Linux client does, instead of blocking projection with `unsupported_existing_contact_deletion`: active groups are marked left (`is_in_chat_room = 2`, bit 0 cleared in `flag`, `local_type = 2`) with the account removed from `chat_room.ext_buffer` and `chatroom_member` when a `chat_room` row exists (preserving the group row, session and chat history), and already-left groups are treated as a no-op. `wechat_profile::NativeGroupEdit::Leave` is updated to match the same writeback for user-initiated group leaves as well. Also treats a SQL `NULL` `flag` as `0` on non-group contact deletions instead of raising `contact_flags_unresolved`, and publishes the contact sync checkpoint alongside the message checkpoint at the end of projection recovery so previously blocked `contact` and `message` batches clear completely on restart or `projection/recover`.
