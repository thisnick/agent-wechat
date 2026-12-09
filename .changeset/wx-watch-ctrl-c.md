---
"@agent-wechat/cli": patch
---

`wx events watch` and `wx messages watch` now always stop on Ctrl-C. Before, a Ctrl-C that arrived while an event was being printed or its cursor saved could be missed, and the watch kept waiting for the next event.
