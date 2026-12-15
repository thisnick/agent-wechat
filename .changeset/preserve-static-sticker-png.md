---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": minor
"@agent-wechat/agent-wechat": patch
---

Keep still PNG stickers as PNG when preparing them, so soft transparent edges survive. Preparation removes metadata such as text, EXIF and color profiles, encodes a resized PNG again, and converts to GIF only when the PNG would be over 1 MiB. Animated PNGs are refused instead of being flattened to one frame. OpenClaw downloads a prepared PNG with a `.png` extension. `wechat-media` adds `prepare_sticker_file_keeping_png`. Thanks @muzi-xiaoren and @HypoxanthineOvO.
