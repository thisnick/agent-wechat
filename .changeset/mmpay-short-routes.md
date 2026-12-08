---
"@agent-wechat/rust-crates": patch
---

`wechat-protocol`: short-link requests may now use the three WeChat Pay red packet routes (`/cgi-bin/mmpay-bin/receivewxhb`, `openwxhb` and `qrydetailwxhb`), matched exactly. Other `mmpay-bin` routes are still refused before anything is sent.
