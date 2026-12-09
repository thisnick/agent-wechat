---
"@agent-wechat/cli": patch
---

A contact whose pushed update and lookup reply both carry field controls this build can't read no longer stays uncertain. Before, the lookup counted the unreadable reply as an answer and stopped, so the chat's mute read as unknown, its pin was unknown, and privacy reads and edits failed with `contact_privacy_unresolved` until a readable update arrived. Now the lookup is retried on its usual schedule (up to eight attempts, with a growing delay). When it gives up, for this or any other reason, the mute, pin and privacy that the queuing update marked uncertain show the saved values again. Marks a newer update set stay. A `contacts.lookup` event reports each unreadable reply (`state: "retrying"`) and each lookup that gives up (`state: "dropped"`), with the contact, the reason and the attempt count.
