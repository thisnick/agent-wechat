---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Music cards: received song (subtype 3) and music-video (subtype 76) cards now carry their song details in the message's link card (`link.music`), and `POST /v1/accounts/{account}/sends` accepts `kind: "music"` to send one. Nothing is fetched from the card's addresses. Music-video cards (subtype 76), which were not read before, now also produce a link card.
