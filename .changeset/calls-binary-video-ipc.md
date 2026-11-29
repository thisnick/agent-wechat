---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Reduce desktop video call and camera preview CPU and memory usage by streaming frames over binary IPC and pausing video rendering while the window is hidden or minimized while audio continues playing.
