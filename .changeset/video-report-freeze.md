---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Report a frozen call video the way official clients do: once, when a picture ends the freeze, and no freeze for the wait before the first picture. A freeze itself no longer lowers the reported bandwidth. In group calls, a freeze that ends while another member's report is sent goes into the member's next report.
