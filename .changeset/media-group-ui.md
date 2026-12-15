---
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/cli": patch
---

Client UI: display grouped photo and video sets (`mediaGroup`) as borderless adaptive collages in chat, and add a "Send as a set" option to the attachment tray when staging 3 or more photos and videos. Recalled set members keep their recall notice visible alongside remaining items, clicking any tile opens the existing flat conversation carousel at that item, Show message jumps back to and highlights the collage, partial batch sends show failed tile overlays with Retry unsent, and same-second message ordering now uses numeric `serverId`s so set tiles stay in order. Also wires `SendPlan.media_group` into outgoing profile projection in `wechat-core` so sent media sets store `<extcommoninfo><groupinfo>` and expose `mediaGroup` immediately. Thanks to @muzi-xiaoren for the original image grouping work (#1258).
