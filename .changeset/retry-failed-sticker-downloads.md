---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Received stickers download from every sticker CDN host in the official client's approved list, plus the emoticon path on `mmbiz.qpic.cn`. These stickers previously failed with `sticker_source_not_allowed`.

- Any path: `snsvideo.hk.wechat.com`, `snsvideo.c2c.qq.com.cn`, `wxapp.tc.qq.com.cn`, `wxappthumb.tc.qq.com` and `wxappthumb.tc.qq.com.cn`.
- The numeric `/<region>/<id>/stodownload` path only, like `vweixinf.tc.qq.com`: `weixinf.tc.qq.com`, `vweixinthumb.tc.qq.com` and their `.com.cn` names.
- `mmbiz.qpic.cn/mmemoticon/<id>/<digits>` only.

A failed sticker download can be requested again, as images and voice notes already could: a new transfer request starts a fresh download instead of returning the failed job. Failed image, voice note and sticker assets now report `retryable: true`. The desktop and web client show **Retry** for them, and the OpenClaw media tools start the fresh download instead of reporting the old failure. Inbound message delivery still reports the earlier failure without fetching again. **Retry** also reruns a cancelled download. Automatic downloads no longer restart a download that already failed or was cancelled.
