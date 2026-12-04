---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
---

Client UI: show a forwarded chat history (Combine and Forward) as a card with its title and first lines, and open it in a viewer that lists each forwarded message with its sender and time. Images and videos show their thumbnails and open full size, files offer the usual Download action, links open their address, a nested chat history opens on its own screen with a way back, and other items show a labeled row. Unavailable, expired and failed copies say so plainly. The simulator's `receive_media` control takes `kind: "chat_history"` to deliver one with downloadable item media.
