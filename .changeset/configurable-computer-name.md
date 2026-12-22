---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": patch
"@agent-wechat/agent-wechat": patch
---

Allow configuring the device name (`computerName`) that the daemon reports to WeChat via `server/config.toml` or `AGENT_WECHAT_COMPUTER_NAME` (default `agent-wechat`, 1–100 UTF-8 bytes, no control characters), and use it across all logins and session renewals without subsystem suffixes. Deprecate and ignore `computerName` on `POST /v1/accounts/{account}/auth/login`, stop sending a hardcoded `computerName` from the OpenClaw plugin, and isolate the Desktop app's bundled hub from `AGENT_WECHAT_COMPUTER_NAME`.
