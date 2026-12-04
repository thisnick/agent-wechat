---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": minor
---

Send files over 25 MiB faster by no longer downloading the whole file again before the message is sent (#894). After a large upload the daemon used to download every byte back and compare its SHA-256, which on a slow download path added a third or more to the send. It now makes one request for the first 512 KiB, checks that the server reports the uploaded total size and MD5, and compares the decrypted bytes with the start of the source file. The official client sends the message without reading the upload back at all.

For these sends the job's `result.verifiedSha256` is now an empty list and `result.uploadReadbackScope` is `first_range`; `result.uploadReadbackVerified` is still `true`. Files of 25 MiB or less, images and videos are checked as before. The `wechat-protocol` crate gains `CdnClient::download_first_range_async`.
