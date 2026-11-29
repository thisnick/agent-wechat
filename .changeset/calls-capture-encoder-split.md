---
"@agent-wechat/desktop": patch
---

Split desktop local camera capture from wire video encoding (`LocalCameraCapture`) so self-view streams directly from Stage 1 unrotated MJPEG without a second H.26x decode subprocess on macOS, Linux, or Windows, and mid-call encoder swaps or VideoToolbox fallbacks do not reopen the camera.
