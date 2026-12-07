---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` reads Favorites: `NativeClient::favorites_info` (storage usage), `favorites_sync_page` (one page of the item or tag sync stream, with skipped commands returned with their raw bytes) and `favorites_batch_get` (item details, with each item's edit count). The push decoder now reports Favorites change notices (push command 192) whatever stream they name; `Notification::is_favorites_notice` tells them apart.
