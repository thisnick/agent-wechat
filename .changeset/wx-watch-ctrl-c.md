---
"@agent-wechat/cli": patch
---

`wx events watch` and `wx messages watch` no longer miss a Ctrl-C that arrives while an event is being printed or its cursor saved. Before, such a Ctrl-C was lost and the watch kept waiting for the next event. If the daemon can't install its Ctrl-C handler, the watch now reports the error instead of exiting as if interrupted.
