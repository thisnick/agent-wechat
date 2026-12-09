---
"@agent-wechat/cli": minor
---

`wx favorites add` and `POST /v1/accounts/{account}/favorites` also add pictures and videos. As the official client does, the files and their thumbnails are looked up on the Favorites CDN and uploaded there first when not found; a file not saved yet is downloaded from the chat first. A failed upload is reported as `favorite_media_upload_failed` and adds nothing. When WeChat refuses an add because it did not find an uploaded file, the next add of that message uploads the files again and repeats the same request.
