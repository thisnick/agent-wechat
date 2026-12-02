---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Speed up large CDN file transfers and harden CDN retries: pipeline up to four concurrent block requests during async multiphase uploads (`uploadblock`) and up to four concurrent range requests during async multi-range downloads (`/downloadbig`, `/download`, `/downloadstorage`), force a fresh TCP connection (`Connection: close`) on CDN retries and endpoint failovers, deprioritize failed CDN IPs for 120 seconds, and add a fifth transport retry attempt (#868).
