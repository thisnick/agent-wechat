---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Preserve original image quality automatically when forwarding a photo one by one (`--mode separate`) whose resolved source is a verified original copy, while keeping standard-only forwards at standard quality. Strip metadata chunks from unresized upright 8-bit PNGs before comparing against JPEG so compact palette and optimized PNGs are no longer replaced by larger lossy JPEGs.
