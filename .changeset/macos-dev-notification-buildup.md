---
"@agent-wechat/desktop": patch
---

When the Mac app runs without an app bundle, for example under `tauri dev`, alerts you don't click no longer pile up background threads and timers. Clicking one of those alerts no longer opens the chat or call. The downloaded app uses Apple's current notification system and is unchanged.
