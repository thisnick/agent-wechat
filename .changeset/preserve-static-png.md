---
"@agent-wechat/agent-wechat": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Keep compliant static PNG stickers byte-for-byte, including partial transparency, when preparing them without resizing. Keep resized static stickers in PNG format, reject oversized output and animated PNGs, and let OpenClaw download prepared PNGs with their original extension.
