---
"@agent-wechat/desktop": patch
---

Report the local hub's own startup diagnostic instead of a raw pipe error when the bundled `wx` hub exits before the desktop app finishes writing the access key to stdin, and stop the child process and clear its starting PID if writing the key fails while the child is still running.
