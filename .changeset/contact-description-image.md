---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Set, read and clear a contact's private description and remark image with `wx contacts set --description`, `--remark-image` and `wx contacts remark-image`, the contact's `description` and `remarkImageRevision` fields, the `/contacts/{id}/remark-image` route and the TypeScript SDK. `wechat-protocol` gains the description request, the remark image upload, delete and download, and their replies; `wechat-profile`'s `ContactProfile` gains `remark_image_url`. Thanks to @teest114514 for the original protocol work (#1381).
