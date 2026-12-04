---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

Download the images, videos and files inside a forwarded chat history (#828). Each item that carries one has its own media routes: `GET /v1/accounts/{account}/messages/{id}/items/{itemId}/media` lists its copies and `POST …/items/{itemId}/media-transfers` downloads one, using the item IDs from the message's `chatHistory`. Media assets of an item carry `itemId`. The CDN file types follow the official client: an image's original asks for file type 1 and, when the CDN answers -5103017, once more for 2, kept as the standard copy; a thumbnail asks for its `thumbfiletype` when that is 1–3 (else 1), then 3; a video 4; a file 5 up to 25 MiB and 7 above. The copies are kept in the daemon's media files only (`officialWriteback: unsupported`) and are not downloaded automatically.

`GET /v1/accounts/{account}/messages/{id}/media` on a forwarded chat history now answers 409 `chat_history_item_required` instead of `unsupported_application_media`. `wx messages media` takes `--item <ID>`; without it, a chat history's message lists the items to choose from. The SDK adds `chatHistoryItemMedia` and `transferChatHistoryItemMedia`.
