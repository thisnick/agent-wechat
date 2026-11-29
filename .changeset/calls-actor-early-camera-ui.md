---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Speed up desktop call startup and keep controls responsive by moving audio and camera opening/switching off the main call actor, showing live full-stage self-view with a working camera toggle while ringing, and scoping media teardown to each call.
