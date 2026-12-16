---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": minor
---

Make sent image copies the way the official WeChat clients do. A `standard` image send no longer uploads an original; before, it uploaded a 1,280-pixel JPEG that the message didn't offer. `original` sends a PNG unchanged instead of converting it to JPEG. The standard copy is a JPEG of up to 1,080 pixels on the short edge at quality 60. A PNG that needs no resizing stays a PNG, without its metadata, when a JPEG would save less than 10%. A JPEG source is always re-encoded for the standard copy, so it no longer carries the photo's camera or location details. The thumbnail is a 180-pixel JPEG at quality 70. Transparent areas become white instead of black. Sends whose upload finished before the update keep the copies they were made with; sends not yet uploaded use the new copies. `wechat-protocol` adds `PreparedStandardImageUpload` and `CdnClient::upload_standard_image_async`, and `PreparedImageUpload` accepts PNG originals and standard copies over 65,520 bytes.
