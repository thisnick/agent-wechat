---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Accept incoming mobile- and desktop-initiated group voice and video call invitations (`voipmt`) on `/calls/socket` (`conference.invitations`) and `/calls/current`: tolerate optional group sender prefixes, auxiliary XML siblings (`multitalk_mode`, `banner`, `tipsbar`), whitespace-wrapped base64, voice `room_type = 2`, optional outer protobuf mirror fields (`f8`, `f4`, `f5`, `f2`), proto3 omitted `member_id = 0`, and unknown protobuf fields across all three layers; route conference invites and cancellations by `voipmt` / `voip-mt` identity rather than solely `@chatroom` `FromUserName`; broadcast empty invitations when pending group invitations expire; tag `voipmt`/`ilinkvoip` skipped controls; and count dropped live call notifications in memory.
