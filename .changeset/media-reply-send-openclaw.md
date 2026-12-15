---
"@agent-wechat/agent-wechat": minor
---

Support replying to a saved message with photos, videos, voice notes, photo/video batches and Saved stickers in OpenClaw. When `replyTo` is set on a photo, video, voice note or multi-item photo/video batch send, the media send carries the quote (on the first item for photo/video batches and multi-voice sends) and any follow-up text is sent unquoted; plain file attachments send unquoted and place the quote on accompanying text (or refuse when no text is provided). The owner `sticker` action accepts `replyTo` for Saved sticker replies while continuing to refuse text or media alongside a sticker.
