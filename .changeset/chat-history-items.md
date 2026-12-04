---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Show the messages inside a forwarded chat history as items (#828). A Combine and Forward message (`49/19`, or an expanded `49/40` stub) now carries `chatHistory`: its title, a `truncated` flag, and one item per forwarded message with an `id`, `kind`, `dataType`, sender name and ID, send time, title, text, file extension, advertised size, video length, link URL, and the items of a nested history. An item's ID is its position at each level joined by underscores, as the official client numbers them (`3_0` is the first message of the history nested as item `3`) and stays the same for the message. `wx messages get` prints the items as a tree with their IDs.

The message's `body` text now labels items that have no text: `[Image]`, `[Video]`, `[File] report.pdf`, `[Sticker]` and so on instead of `[media]`, and a file shows its name after `[File]`.
