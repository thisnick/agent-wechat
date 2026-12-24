---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
---

Manage a group you own: make a member an administrator or take the role away with `wx groups admins add` and `remove`, and set whether new members need approval with `wx groups join-approval`. The same changes are in the `/groups/{id}/administrators/{username}` and `/groups/{id}/join-approval` routes and the TypeScript SDK's `addGroupAdministrator`, `removeGroupAdministrator` and `setGroupJoinApproval`. Each change is reported as done only after the group, read again from WeChat, shows it. Groups now show `joinApproval`. `wechat-protocol` gains `group_administrator_request`, `group_join_approval_request`, `decode_group_administration`, `group_join_approval`, `decode_group_join_approval` and `Service::GroupAdministration`. Thanks to @teest114514 for the original group management work (#1387).
