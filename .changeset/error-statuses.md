---
"@agent-wechat/cli": patch
---

Report more API errors with their own code and a matching HTTP status instead of `500 operation_failed` (#965). Each of these is returned directly to the request that caused it:

- `503 service_stopping`: a group change, contact change, recall, forward or retry of a finished upload sent while the daemon is shutting down. Nothing was admitted; send it again once the daemon is back.
- `503 session_superseded` and `503 push_session_superseded`: the account's sign-in or connection changed while a live WeChat read ran (contact lookup and search, group member lookup, the sticker pack feed and pack contents). The same request can be sent again.
- `503 authorization_generation_changed`, `409 media_disconnected` and `409 completed_upload_retry_not_admitted`: answers to `POST /jobs/{id}/retry-completed-upload` when the sign-in changed during the retry, the account is disconnected, or the job cannot reuse its finished upload.
- `409 read_notification_boundary_unavailable`: marking a chat read when it has no saved message with a server ID to mark read through.
- `409 media_voice_length_missing` and `409 media_server_id_missing`: listing or downloading a voice note whose message lacks its length or server ID.
- `502 sticker_pack_list_rejected` and `502 sticker_pack_captions_rejected`: WeChat refused the sticker pack feed or a pack's captions.
- `404 sticker_pack_item_not_found`: an added-pack sticker's bytes asked for after the item left the official profile's pack.
- `409 profile_format_key_required`: finding an official profile when the daemon was started without a profile format key.

The SDK marks 4xx errors as not retryable, and `wx` exits with 9 instead of 3 for them. Codes that still mean an internal failure keep `500 operation_failed`.
