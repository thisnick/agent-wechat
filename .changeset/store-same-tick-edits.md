---
"@agent-wechat/cli": patch
---

The daemon now notices an outside edit to an account or registry database that keeps the file's length and lands within one timestamp tick of its own last write. It admits the database again instead of reusing its cached connection.
