---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

List transfers still waiting for their receiver: `wx transfers list [--direction sent|received]` and `GET /v1/accounts/{a}/transfers` (`read` scope). Each item gives the direction, the deadline and the transfer's request message, which is what `wx messages transfer accept|refuse` takes. The list comes from the official client's transfer table, so it shows transfers still in play, not a history. Message pages now read the saved status of their transfers and red packets with one query per page instead of one per message. `wechat-profile` adds `ProfileReader::transfer_records`, `red_packet_records` and `pending_transfers`.
