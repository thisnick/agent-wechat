---
"@agent-wechat/cli": patch
---

Bound `agent/control.sqlite` sidecar growth and eliminate full-table scan stalls during retention and media polling:

- Register `event:thread-fold:`, `event:openim-contact:`, `event:thread-openim:`, and `openim-flag-change:` in `runtime_keys` so they age out cleanly instead of growing indefinitely.
- Prune finished `download` jobs in `media_jobs` and recreatable message attachment rows in `media_assets` (profile-backed `available`, byte-less `pending`/`expired`/`failed`/`cancelled`/`unsupported`, and voice rows without inline audio) after 7 days without adding entries to `retired_keys`.
- Bound sidecar-only cached message media (`payload_file` for received stickers, link thumbnails, quoted images, and chat-history items) to 1,000 rows, 128 MiB, and 30 days (oldest-accessed first), unlinking evicted files and clearing finished download jobs so a later listing shows `pending` and can re-fetch them.
- Bound `skipped-control:` and paired `sync-control:` rows to at most 32 newest samples per command form, 512 total, and 30 days (`favorite-skipped:` to 512 total and 30 days), while preserving raw bytes for unfinished/blocked batches and recall evidence.
- Shorten post-projection `runtime` windows from 30 days to 7 days (1 day for strictly intra-batch/contact phase markers) and compacted `apply_intents` / keyless `operations` from 30 days to 7 days; serialize `incoming-group-receipt:`, `incoming-group-superseded:`, and `metadata-wire:` raw bytes as compact base64 while remaining compatible with 4.4.0 downgrades.
- Replace index-defeating `substr()` / `LIKE` prefix scans (`runtime_prefix`, `big_xml_jobs`, `pending_metadata`, `pending_read_intents`, `pending_reads`, `media_source_ids_with_prefix`, `forget_authorization`) and `remove_idle_assets`'s correlated `media_jobs` scan with indexed range lookups, and enable `PRAGMA auto_vacuum = INCREMENTAL` for newly created account stores.
