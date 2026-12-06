---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/agent-wechat": patch
"@agent-wechat/rust-crates": minor
"@agent-wechat/shared": minor
---

A received file now replaces its upload notice in place, as the official client does, instead of showing as a second message. While the sender uploads, the notice reads `[File uploading] name` with `summary.size`, the chat list shows `[File] name`, and asking for its attachment returns `file_upload_pending` (409). When the file arrives, the same message ID becomes the file, the chat keeps its place and unread count, and the daemon emits `message.updated` with `change: "file_upload_completed"`. A notice whose file arrived first, or in the same sync, or that is delivered again after its file, is dropped; when the file was already saved or was recalled first, the notice is deleted and announced with `change: "file_upload_removed"`; a file that names a message that isn't a notice is skipped with its raw bytes kept; a recall aimed at the replaced notice within 300 seconds reaches the file. Only new messages are reconciled: notices already saved stay as they are.

The client shows a file still uploading as a file card marked "Uploading…" with no actions, which turns into the normal file card. `wx messages list` prints the notice's size. OpenClaw never starts a turn for the notice and takes in the completed file as one incoming file.

`wechat-profile` gains `apply_file_upload_completion` with `FileUploadCompletion`, which overwrites an upload-notice row with its file, and `apply_file_upload_notice_removal`.
