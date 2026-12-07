---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": minor
---

Saved stickers stored as WXGF version 0, most of them in practice, now get previews instead of failing with `wxgf_invalid`. `wechat-media` reads WXGF the way the official client does (container versions 0 to 5) and takes the still from the first frame's colour stream rather than the largest video-like chunk. `inspect_image` checks only the WXGF header, so every WXGF original stored before is still accepted; previews refuse grid-tiled and VVC images with `wxgf_unsupported`. New in `wechat-media`: `wxgf_hevc_still`, which returns the first frame as HEVC parameter sets and slices for a platform decoder. New in `wechat-protocol`: `CustomStickerMetadata::sources()`, which reads a Saved sticker's encrypted and external download sources. Sticker downloads also accept hosts under `.weixin.qq.com` and `.qlogo.cn`.
