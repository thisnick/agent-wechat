---
"@agent-wechat/desktop": patch
---

Retry desktop hub reads once after a brief disconnect. Requests that change data or carry uploads are not retried.
