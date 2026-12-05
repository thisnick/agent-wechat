---
"@agent-wechat/cli": patch
---

Two requests now report the right error (#971):

- A signed-out account gets `409 auth_required` from the sticker actions, as it does from other sends: sending a sticker, downloading a sticker pack, adding, moving or removing a custom sticker, adding or removing a sticker pack, and starting a sticker sync, which returned `500 operation_failed`. Downloading a custom sticker or a pack preview whose bytes aren't cached yet also returns `409 auth_required` instead of starting a download that failed later; cached bytes still complete without a sign-in.
- Marking a chat read (`POST /threads/{thread}/read-state`) for a chat the account doesn't have returns `404 not_found`, as `GET /threads/{id}` does. A chat that exists but has no saved message with a server ID still returns `409 read_notification_boundary_unavailable`.
