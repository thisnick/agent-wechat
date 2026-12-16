---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/cli": patch
---

Show compact quote previews above photo, video, sticker, voice, and media-set replies in the client UI (resolving loaded originals locally, keeping sender attribution when unloaded, and displaying recalled wording when recalled, with click-to-jump). Allow replying from the composer with photos, videos, voice notes, media sets, or saved stickers without typing text (keeping text required for plain files and older hubs), showing the quote on pending media previews and clearing the reply after sending. Advertise `quotedMediaSend` and `quotedMediaSendScopes` in daemon account capabilities.
