---
"@agent-wechat/cli": patch
---

Let other work on an account go ahead while an image is uploading (#941). An image send used to keep the account locked for its whole CDN upload and while it read the upload back, so other sends and changes on the same account waited behind a slow upload. Image sends now release the account while the bytes move, as file and video sends already did.

After each of those transfers the daemon checks that the account's login is unchanged, as it does for files and videos. If the account's credentials changed during the upload or readback, the job stops before sending the message, with state `needs_review` and error `media_authorization_changed`, and keeps the uploaded copies' details for review. A logout during either transfer also stops the job before it sends, as before.
