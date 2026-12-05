---
"@agent-wechat/cli": patch
---

Receiving messages writes to the local database less often (#979). A received text's event and the record that it was applied are now saved together, a batch's live or catch-up label is saved with the batch, and the mark that catch-up has finished is not saved again once set: one received text now takes 7 write transactions instead of 10, and 10 texts 25 instead of 37. Saving the batch label with the batch also means a batch received just before the daemon stops is no longer treated as catch-up when it is applied after a restart.
