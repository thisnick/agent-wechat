---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

List, pin and unpin messages at the top of a group with `wx groups pins list`, `add` and `remove`, the `/groups/{id}/pins` routes and the TypeScript SDK's `groupPins`, `pinGroupMessage` and `unpinGroupMessage`. Most message types can be pinned. A pin's text starts with an emoji for most types, such as 📎 for a file; a member's WeChat app can show its own wording instead. A group holds five pins, and a sixth is refused unless you allow it to replace the earliest one. The group's history now shows a notice when someone pins or unpins a message. `wechat-protocol` gains `GroupPin`, `GroupPinChange`, `group_pin_change_request`, `decode_group_pin_change`, `group_pin_list`, `decode_group_pin_list`, `decode_group_pins` and the `group_pin_change_raw` client call, and `wechat-profile` gains `ProfileReader::group_detail_record`, `group_detail_pin_list` and `merge_group_detail_record`. Thanks to @teest114514 for the original group management work (#1387).
