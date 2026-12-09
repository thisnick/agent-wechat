---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Music cards. `wx messages send --music <url> --title <title>` and `POST /v1/accounts/{account}/sends` with `kind: "music"` send a song card (subtype 3) in the layout the official client forwards one, with AppMsg type 3. `--music-video` (`"subtype": 76`) sends a music-video card, which the official desktop client can't send or show. Received song and music-video cards carry their song details in the message's link card (`link.music`), and music-video cards, which were not read before, now produce a link card. Nothing is fetched from a card's addresses. `wechat-protocol` adds the `music_card` module.
