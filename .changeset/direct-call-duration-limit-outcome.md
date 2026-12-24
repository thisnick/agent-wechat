---
"@agent-wechat/cli": patch
---

Report direct voice and video calls that reach the local call duration limit cleanly (`talk_fail = 0`) when media ran without error, and interrupt an in-flight direct `LiveSync` poll when the duration deadline expires. Calls that never started media or ended due to a media failure or owner disconnect still report `talk_fail = 1`.
