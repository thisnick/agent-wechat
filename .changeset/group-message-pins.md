---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

List, pin and unpin messages at the top of a group with `wx groups pins list`, `add` and `remove`, the `/groups/{id}/pins` routes and the TypeScript SDK's `groupPins`, `pinGroupMessage` and `unpinGroupMessage`. Only text messages can be pinned; other pinned messages are listed and can be removed. `wechat-protocol` gains `GroupPin`, `GroupPinChange`, `group_pin_change_request`, `decode_group_pin_change`, `decode_group_pins` and the `group_pin_change_raw` client call. Thanks to @teest114514 for the original group management work (#1387).
