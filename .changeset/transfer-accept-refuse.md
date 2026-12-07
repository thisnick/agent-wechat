---
"@agent-wechat/cli": minor
---

Accept or send back a WeChat Pay transfer you received: `wx messages transfer accept <ID> --server-id <SERVER_ID>` and `wx messages transfer refuse`, or `POST /v1/accounts/{a}/messages/{id}/transfer/accept` and `/transfer/refuse` (`admin` scope). This moves real money. As the official client does, the daemon checks the transfer is still pending, sends the action once, then checks again and saves the status in the profile. The result's `outcome` is `done`, `refused` (with WeChat's reason, for example no real-name verification for WeChat Pay), `settled` (already settled, nothing sent) or `unknown` (the reply was lost and the transfer still shows pending; check your phone). Running it again is safe because it checks first. Opening red packets isn't supported.
