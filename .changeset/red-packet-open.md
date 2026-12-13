---
"@agent-wechat/cli": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
---

Add ordinary WeChat Red Packet inspection and opening across protocol, daemon HTTP API, CLI (`wx`), and desktop/web UI, following the official Linux 4.1.13.26 client (`receivewxhb`, `openwxhb`, and `qrydetailwxhb`, with status persisted to `redEnvelopeTable` in `general.db`):

- **Protocol & profile**: Add `wechat_protocol::red_packets` (`receive_red_packet`, `open_red_packet`, `query_red_packet_detail`) and `wechat_profile::apply_red_packet_action_update`.
- **HTTP API & SDK**: Add `GET /v1/accounts/{a}/messages/{id}/red-packet` (`read` scope) and `POST /v1/accounts/{a}/messages/{id}/red-packet/open` (`admin` scope), plus `redPacket()` and `openRedPacket()` on `NativeWeChatClient`.
- **CLI**: Add `wx messages red-packet show` and `wx messages red-packet open`.
- **Desktop & web UI**: Make ordinary Red Packet message bubbles interactive with a cover and receipt-details modal (including Open action, refusal/uncertain notices, claim records, and pagination), backed by stateful simulator fixtures.

Verified live against WeChat Pay servers on Linux for direct one-to-one red packets (`receivewxhb`, `openwxhb`, `qrydetailwxhb`, repeat-open settlement, and `redEnvelopeTable` writeback); group lucky-draw and refusal paths are covered by unit and simulator tests.
