---
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
---

**Breaking change on the event stream:** the daemon no longer sends `contacts.updated`. A contact record changed by a sync with WeChat is now announced as `contact.updated`, with the same `contactId` and `origin` and a new `source` field set to `remote_sync`; a mute set here on a contact's chat is `contact.updated` with `operationId`, `action` `mute` and `origin` `native_mutation`. A client that listened for `contacts.updated` must listen for `contact.updated` instead, and can tell a contact-sync burst apart by `source`. Events stored before the upgrade keep their old kind, so replaying from an older cursor can still return `contacts.updated` rows. The SDK drops `ContactsUpdatedEvent` and adds `ContactChangeSource`.

`message.updated` now says why a message changed in more cases: `change` is `payment_status_changed` when a transfer or red packet changes status, `voice_note_finished` when a voice note that was still being recorded finishes, and `chat_history_expanded` when a forwarded chat history's full content is saved. Upload notices keep `file_upload_completed` and `file_upload_removed`; `change` is still omitted when the daemon doesn't know why. The SDK's `NATIVE_MESSAGE_CHANGE` lists the new values.
