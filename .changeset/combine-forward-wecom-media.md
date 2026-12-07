---
"@agent-wechat/cli": patch
---

Combining a photo, video or file sent by a WeCom (Enterprise WeChat) user into a chat history no longer fails with `unsupported_combine_message_type`. As the official client does, the daemon downloads the item from WeCom and uploads it to the WeChat CDN before it sends the chat history, so recipients can open it. An item that can no longer be downloaded, or a file over 25 MiB, is sent as a text item (`[Image]`, `[Video]` or `[File]`) and the rest of the history is still sent. Such a forward needs the `media` scope. Received chat histories whose WeCom items carry only WeCom addresses can now be downloaded too.
