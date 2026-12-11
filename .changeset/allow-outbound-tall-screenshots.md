---
"@agent-wechat/cli": patch
---

Allow sending and preparing Favorites note thumbnails for tall scrolling screenshots up to 32,768 pixels per edge (raised from 8,192), matching the inbound image inspection cap while keeping existing total-pixel (64 million for JPEG, 16,777,216 for other formats) and 128 MiB decode allocation bounds intact.
