---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Keep the official client's "Minimized Groups" session row (`@placeholder_foldgroup`) current, as Linux does: each message saved into a folded chat (incoming, own, synced, system messages and pats) creates the row if needed and merges that message into it, in the same session transaction as the chat's own row. Its unread count grows by the unread the chat got for the message, its summary and time follow the newest message, its sender is the message's sender (a group member, not the group), and it is shown again (`is_hidden = 0`). Recalls, session repairs, folding, unfolding and reading leave it alone, and `GET /threads` still hides it. Within one sync batch spanning several folded chats the newest message wins, where the official client keeps the first chat in username order. `wechat-profile`'s `apply_message_session_projection` now writes this row and moved to its own module; its signature is unchanged.
