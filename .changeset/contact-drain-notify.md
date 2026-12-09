---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": minor
---

Run the contact drain (CGI 8674) the way the official client does. Any ReliableNotify (longlink 356, action 11) whose biz bitmask has bit 11 now starts it, not only a notice whose mask is exactly 2048. One example is a notice seen right after connecting with bits 7, 11, 20 and 29 set. The drain also starts when the notice has no notify data, or its notify sequence has no bit in common with `0x20004`. Its request now echoes the notice's notify sequence in field 3 on scene 3 and keeps it on scene 4 pages. The drain after login sends scene 7 with field 3 = 0, where every page used to send scene 3 or 4 with the fixed value `0x20004`. Notify data that doesn't parse starts neither the contact drain nor WeCom contact sync, as on the official client. Queued contact notices keep the newest notify sequence. `wechat-protocol` adds `contact_sync::sync_request` and `Notification::is_contact_notice`, and documents the earlier `contact_sync::request` and `CONTACT_SELECTOR`, which this build no longer uses.
