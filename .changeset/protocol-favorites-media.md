---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` adds what a picture or video favorite needs: `NativeClient::favorites_check_fast_upload` (CGI 8756), `CdnClient::upload_favorite_async` (Favorites CDN storage upload) with `favorites::PreparedFavoriteUpload`, `FavoriteFileDigest`, `favorite_file_key` and `FavoriteCdnFile`, and the `FavoriteMessageContent::Image` and `Video` variants with `FavoriteMediaContent`, whose data items name the uploaded files.
