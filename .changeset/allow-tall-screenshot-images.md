---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Allow inspecting and profile-validating tall JPEG and PNG scrolling screenshots up to 32,768 pixels per edge while keeping existing download pixel limits (64 million pixels for JPEG, 16,777,216 for PNG) and 64 MiB decode allocation bounds unchanged (oversize `.dat` files above the transfer byte caps retain the bounded 128 MiB fallback decode). Profile read-back now uses the same validation limits and EOI/IEND trailer checks as downloads. Previously, still JPEGs taller than 8,192 pixels and PNGs taller than 4,096 pixels failed download validation with `image_decode_limit` (or `image_decode_failed` for PNGs), and profile writeback/readback capped JPEG/PNG at 20,000 pixels per edge with a 128 MiB full decode. Thanks @AllocatorXy!
