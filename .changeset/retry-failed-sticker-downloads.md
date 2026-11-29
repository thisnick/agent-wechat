---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Received stickers download from every sticker CDN host in the official client's approved list. Newly accepted for any path: `snsvideo.hk.wechat.com`, `snsvideo.c2c.qq.com.cn`, `wxapp.tc.qq.com.cn`, `wxappthumb.tc.qq.com` and `wxappthumb.tc.qq.com.cn`. Newly accepted for the numeric `/stodownload` path only, like `vweixinf.tc.qq.com`: `weixinf.tc.qq.com`, `vweixinthumb.tc.qq.com` and their `.com.cn` names. These stickers previously failed with `sticker_source_not_allowed`.

A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`, so the desktop and web client show **Retry** for them. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.
