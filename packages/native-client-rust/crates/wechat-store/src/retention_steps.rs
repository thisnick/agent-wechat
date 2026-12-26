//! The row steps of one retention pass (see [`super`]): each removes,
//! compacts or retires at most its share of the step's row budget.
use super::*;
use rusqlite::Transaction;

/// Whether `select` finds a row.
fn finds(tx: &Connection, select: &str, args: impl rusqlite::Params) -> Result<bool> {
    Ok(tx.query_row(&format!("SELECT EXISTS({select})"), args, |r| r.get(0))?)
}

/// Run `write`, which ends in `IN`, on the rows `select` picks, only when it
/// picks one. An `UPDATE` or `DELETE` takes SQLite's write lock even when it
/// matches nothing, and most passes have nothing to do (#988).
fn write_found(
    tx: &Connection,
    write: &str,
    select: &str,
    args: impl rusqlite::Params + Copy,
) -> Result<usize> {
    if !finds(tx, select, args)? {
        return Ok(0);
    }
    Ok(tx.execute(&format!("{write} ({select})"), args)?)
}

/// Record today's marker unless a marker for today or a later date exists.
/// Markers older than [`MARK_DAYS`] are removed; the newest always remains.
pub(super) fn mark_day(tx: &Connection, now: i64) -> Result<()> {
    let today = day_key(now, 0);
    let marks = "SELECT rowid FROM runtime WHERE key>=?1 AND key<?2";
    if !finds(tx, marks, params![today, MARK_END])? {
        tx.execute(
            "INSERT INTO runtime(rowid,key,value) SELECT (SELECT COALESCE(MAX(rowid),0)+1 FROM runtime),?1,x'31'",
            [today],
        )?;
    }
    let old = day_key(now, MARK_DAYS);
    write_found(
        tx,
        "DELETE FROM runtime WHERE rowid IN",
        marks,
        params![MARK_PREFIX, old],
    )?;
    Ok(())
}

/// Drop the sealed request and reply of uncertain records past the review
/// window or beyond the newest [`REVIEW_LIMIT`] in their family.
pub(super) fn expire_reviews(
    tx: &Transaction,
    account: &str,
    now: i64,
    budget: &mut i64,
) -> Result<usize> {
    let before = cutoff(now, REVIEW_DAYS);
    let stamp = at(now, 0).to_rfc3339();
    let mut expired = 0;
    for id in ids(
        tx,
        "SELECT id FROM (SELECT id,created_at,ROW_NUMBER() OVER (ORDER BY created_at DESC,id DESC) AS n FROM outbox WHERE state='needs_review' AND length(payload)>0) WHERE created_at<=?1 OR n>?2 ORDER BY created_at,id LIMIT ?3",
        params![before, REVIEW_LIMIT, (*budget).max(0)],
    )? {
        // A send held at logout was never submitted; keep that known outcome.
        tx.execute(
            "UPDATE outbox SET payload=x'',error_code=CASE WHEN error_code='logout_before_submission' THEN error_code ELSE 'review_expired' END WHERE id=?1",
            [&id],
        )?;
        crate::outbox::event(tx, &crate::operations::read_send(tx, account, &id)?)?;
        expired += take(budget, 1);
    }
    // A sticker send WeChat accepted stays whole for the full window however
    // many newer jobs there are: its plan is the only record local repair can
    // add the message from. Its payload is empty once nothing can be repaired.
    for id in ids(
        tx,
        "SELECT id FROM (SELECT id,updated_at,ROW_NUMBER() OVER (ORDER BY updated_at DESC,id DESC) AS n, \
             kind='sticker_send' AND length(payload)>0 \
             AND coalesce(json_extract(data_json,'$.serverAcceptance'),'')='accepted' \
             AND coalesce(json_extract(data_json,'$.profileWriteback'),'')!='complete' AS repairable \
         FROM media_jobs WHERE state='needs_review' AND coalesce(error_code,'')!='review_expired') \
         WHERE updated_at<=?1 OR (n>?2 AND NOT repairable) ORDER BY updated_at,id LIMIT ?3",
        params![before, REVIEW_LIMIT, (*budget).max(0)],
    )? {
        // A send keeps its plan until its uploads are released: the plan is
        // the only record of every upload it used.
        tx.execute(
            "UPDATE media_jobs SET payload=CASE WHEN kind='send' THEN payload ELSE x'' END,error_code='review_expired',retryable=0,updated_at=?2 WHERE id=?1",
            params![id, stamp],
        )?;
        crate::media::job_event(tx, account, &crate::media::read_job(tx, &id)?)?;
        expired += take(budget, 1);
    }
    for (table, blobs) in [
        (
            "group_mutations",
            "encrypted_request=x'',encrypted_receipts=x''",
        ),
        (
            "contact_mutations",
            "encrypted_request=x'',encrypted_receipts=x''",
        ),
        (
            "message_forwards",
            "encrypted_request=x'',encrypted_receipts=x''",
        ),
        ("outgoing_recalls", "encrypted_request=x''"),
        ("moment_comments", "encrypted_request=x''"),
        ("moment_posts", "encrypted_request=x''"),
    ] {
        let rows = {
            let mut query = tx.prepare(&format!(
                "SELECT id,kind FROM (SELECT o.id AS id,o.kind AS kind,o.updated_at AS ts,ROW_NUMBER() OVER (ORDER BY o.updated_at DESC,o.id DESC) AS n FROM {table} t JOIN operations o ON o.id=t.operation_id WHERE t.phase='needs_review' AND length(t.encrypted_request)>0) WHERE ts<=?1 OR n>?2 ORDER BY ts,id LIMIT ?3"
            ))?;
            let rows = query.query_map(params![before, REVIEW_LIMIT, (*budget).max(0)], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, kind) in rows {
            tx.execute(
                &format!("UPDATE {table} SET {blobs} WHERE operation_id=?1"),
                [&id],
            )?;
            tx.execute(
                "UPDATE operations SET state='expired',result_json=json_set(result_json,'$.code','review_expired','$.reviewExpired',json('true')),updated_at=?2 WHERE id=?1",
                params![id, stamp],
            )?;
            operation_event(tx, &id, &kind, "expired", &stamp)?;
            expired += take(budget, 1);
        }
    }
    // Startup recovery already ends every unfinished call; this covers a
    // process that stays up. One unresolved call at most can exist.
    expired += take(
        budget,
        write_found(
            tx,
            "UPDATE call_sessions SET state='ended',local_end_reason='review_expired',updated_at=?1 WHERE call_id IN",
            "SELECT call_id FROM call_sessions WHERE state='needs_review' AND updated_at<=?2",
            params![now, now.saturating_sub(REVIEW_DAYS * DAY)],
        )?,
    );
    Ok(expired)
}

/// Reduce finished records to their receipts once nothing reads their sealed
/// bytes any more.
pub(super) fn compact(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let before = cutoff(now, WHOLE_DAYS);
    let reviewed = cutoff(now, REVIEW_DAYS);
    let mut compacted = 0;
    // Recall evidence and the voice fallback read only the newest message
    // batches. Projection has already written inline voice to the profile.
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE apply_intents SET payload=x'' WHERE id IN",
            &format!(
                "SELECT id FROM apply_intents \
                 WHERE stream IN ({}) AND state='projected' AND length(payload)>0 \
                 AND (stream!='message' OR id NOT IN (SELECT id FROM apply_intents WHERE stream='message' ORDER BY created_at DESC,id DESC LIMIT ?1)) \
                 ORDER BY created_at,id LIMIT ?2",
                crate::APPLY_INTENT_STREAMS_SQL
            ),
            params![RECENT_MESSAGE_BATCHES, (*budget).max(0)],
        )?,
    );
    // An accepted text send keeps its text until the profile has it.
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE outbox SET payload=x'' WHERE id IN",
            "SELECT id FROM outbox WHERE length(payload)>0 AND created_at<=?1
                AND (state IN ('failed','cancelled') OR (state='accepted' AND EXISTS(SELECT 1 FROM runtime WHERE key='send-projected:'||outbox.id)))
                LIMIT ?2",
            params![before, (*budget).max(0)],
        )?,
    );
    // The same finished tests that release uploads, once a send's upload is
    // gone: the plan is the only record of every upload it used, and uploads
    // are released before this runs.
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE media_jobs SET payload=x'' WHERE id IN",
            "SELECT id FROM media_jobs WHERE length(payload)>0 AND retryable=0 AND updated_at<=?1 AND (
                (kind='send' AND (state IN ('failed','cancelled')
                    OR (state='needs_review' AND coalesce(error_code,'')='review_expired')
                    OR (state='accepted' AND coalesce(json_extract(data_json,'$.result.profileProjection'),'') IN ('complete','not_applicable')
                        AND coalesce(json_extract(data_json,'$.result.officialMediaWriteback'),'') IN ('complete','not_applicable')))
                    AND NOT EXISTS(SELECT 1 FROM media_sources s WHERE s.id=json_extract(media_jobs.data_json,'$.sourceId')))
            ) LIMIT ?2",
            params![before, (*budget).max(0)],
        )?,
    );
    // A finished sticker job's plan is read again only by local writeback
    // repair, while it was accepted but not yet written to the profile (for the
    // review window at most, unless it finished as `available`), and,
    // for an acquisition, by a later pack add that reuses one of the newest
    // owned archives of that pack. A finished acquisition of a pack that was
    // not added needs no writeback, and a failed one without an owned archive
    // cannot be repaired: repair never starts a transfer. The review window
    // also ends an accepted job that could be retried; without its plan it no
    // longer can. The row's update time is kept: it orders the newest
    // acquisitions.
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE media_jobs SET payload=x'',retryable=0 WHERE id IN",
            &format!("SELECT id FROM media_jobs WHERE length(payload)>0 AND updated_at<=?1
                AND (retryable=0 OR (updated_at<=?3 AND coalesce(json_extract(data_json,'$.serverAcceptance'),'')='accepted'
                    AND coalesce(json_extract(data_json,'$.profileWriteback'),'')!='complete'))
                AND kind IN ('sticker_pack','sticker_saved','sticker_send','sticker_acquire')
                AND state IN ('available','failed','cancelled','expired','unsupported')
                AND NOT (coalesce(json_extract(data_json,'$.serverAcceptance'),'')='accepted' AND coalesce(json_extract(data_json,'$.profileWriteback'),'')!='complete'
                    AND (state='available' OR updated_at>?3)
                    AND NOT (kind='sticker_acquire' AND state='available' AND json_extract(data_json,'$.profileWriteback')='not_applicable')
                    AND NOT (kind='sticker_acquire' AND state!='available' AND NOT EXISTS(SELECT 1 FROM media_assets a
                        WHERE a.id=media_jobs.id||'_archive' AND json_extract(a.metadata_json,'$.state')='available')))
                AND NOT (kind='sticker_acquire' AND state='available' AND id IN ({}))
            LIMIT ?2", reused_acquisition_ids()),
            params![before, (*budget).max(0), reviewed],
        )?,
    );
    for (table, blobs, phases, keep_projections) in [
        (
            "group_mutations",
            "encrypted_request=x'',encrypted_receipts=x''",
            "'succeeded','failed','cancelled'",
            "'pending','awaiting_contact_sync'",
        ),
        (
            "message_forwards",
            "encrypted_request=x'',encrypted_receipts=x''",
            "'succeeded','failed','cancelled'",
            "'pending','partial','awaiting_contact_sync'",
        ),
        (
            "outgoing_recalls",
            "encrypted_request=x''",
            "'succeeded','failed'",
            "'pending','awaiting_contact_sync'",
        ),
        (
            "moment_comments",
            "encrypted_request=x''",
            "'succeeded','failed'",
            "'pending'",
        ),
        // A finished post's plan is read by nothing: its profile writes run
        // once, right after WeChat accepts it.
        (
            "moment_posts",
            "encrypted_request=x''",
            "'done','failed'",
            "'pending'",
        ),
    ] {
        compacted += take(
            budget,
            write_found(
                tx,
                &format!("UPDATE {table} SET {blobs} WHERE operation_id IN"),
                &format!("SELECT t.operation_id FROM {table} t JOIN operations o ON o.id=t.operation_id
                    WHERE length(t.encrypted_request)>0 AND t.phase IN ({phases}) AND o.updated_at<=?1
                    AND coalesce(json_extract(o.result_json,'$.profileProjection'),'') NOT IN ({keep_projections}) LIMIT ?2"),
                params![before, (*budget).max(0)],
            )?,
        );
    }
    // Cancelled and non-partial failed contact mutations never await local
    // profile projection; keep failed rows whole only while waiting on contact
    // sync (such as a partial privacy update).
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE contact_mutations SET encrypted_request=x'',encrypted_receipts=x'' WHERE operation_id IN",
            "SELECT t.operation_id FROM contact_mutations t JOIN operations o ON o.id=t.operation_id
                WHERE length(t.encrypted_request)>0 AND o.updated_at<=?1
                AND ((t.phase='succeeded' AND coalesce(json_extract(o.result_json,'$.profileProjection'),'') NOT IN ('pending','awaiting_contact_sync'))
                    OR (t.phase='failed' AND coalesce(json_extract(o.result_json,'$.profileProjection'),'')!='awaiting_contact_sync')
                    OR t.phase='cancelled') LIMIT ?2",
            params![before, (*budget).max(0)],
        )?,
    );
    // Ended calls keep their action IDs and outcomes, never their bytes.
    compacted += take(
        budget,
        write_found(
            tx,
            "UPDATE call_actions SET encrypted_request=NULL,encrypted_reply=NULL WHERE rowid IN",
            "SELECT a.rowid FROM call_actions a JOIN call_sessions s ON s.call_id=a.call_id WHERE s.state='ended' AND s.updated_at<=?1
                AND (a.encrypted_request IS NOT NULL OR a.encrypted_reply IS NOT NULL) LIMIT ?2",
            params![now.saturating_sub(WHOLE_DAYS * DAY), (*budget).max(0)],
        )?,
    );
    Ok(compacted)
}

/// Remove compacted receipts past their window, retiring their keys and IDs.
pub(super) fn retire_receipts(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let mut retired = 0;
    // A batch ID only detects an exact repeat of a batch, which the server
    // sends only after an older cursor. The received cursor is saved with the
    // batch and only moves forward.
    retired += take(
        budget,
        write_found(
            tx,
            "DELETE FROM apply_intents WHERE id IN",
            &format!(
                "SELECT id FROM apply_intents \
                 WHERE stream IN ({}) AND state='projected' AND created_at<=?1 AND length(payload)=0 \
                 LIMIT ?2",
                crate::APPLY_INTENT_STREAMS_SQL
            ),
            params![cutoff(now, RAW_DAYS), (*budget).max(0)],
        )?,
    );
    retired += retire_send_receipts(tx, now, budget)?;
    retired += remove_moment_comments(tx, now, budget)?;
    retired += retire_mutation_receipts(tx, now, budget)?;
    Ok(retired)
}

fn retire_send_receipts(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let mut retired = 0;
    let old_sends = cutoff(now, SEND_RECEIPT_DAYS);
    let sends = {
        let mut query = tx.prepare(
            "SELECT id,idempotency_key FROM outbox WHERE length(payload)=0 AND created_at<=?1 LIMIT ?2",
        )?;
        let rows = query.query_map(params![old_sends, (*budget).max(0)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, key) in sends {
        retire(tx, SEND_KEY, &key, now)?;
        retire(tx, SEND_ID, &id, now)?;
        tx.execute(
            "DELETE FROM runtime WHERE key IN ('send-projected:'||?1,'send-projection:'||?1,'send-projection:'||?1||':message-started','pat-send-reply:'||?1,'send-service-code:'||?1)",
            [&id],
        )?;
        tx.execute("DELETE FROM outbox WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    let jobs = {
        let mut query = tx.prepare(
            "SELECT id,idempotency_key FROM media_jobs \
             WHERE ((kind='send' AND length(payload)=0 AND retryable=0 AND state IN ('accepted','failed','cancelled','needs_review')) \
                OR (kind='send_batch' AND state IN ('accepted','partial','failed','cancelled','needs_review'))) \
               AND updated_at<=?1 LIMIT ?2",
        )?;
        let rows = query.query_map(params![old_sends, (*budget).max(0)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, key) in jobs {
        retire(tx, MEDIA_KEY, &key, now)?;
        if let Some(send) = key.strip_prefix("send:") {
            retire(tx, SEND_KEY, send, now)?;
        }
        retire(tx, MEDIA_ID, &id, now)?;
        tx.execute(
            "DELETE FROM runtime WHERE key IN ('media-projection:'||?1,'sticker-send:'||?1,'job-event:'||?1) \
             OR (key>='media-projection:'||?1||':' AND key<'media-projection:'||?1||';')",
            [&id],
        )?;
        tx.execute("DELETE FROM media_jobs WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    let forwards = {
        let mut query = tx.prepare(
            "SELECT f.operation_id,f.key_hash FROM message_forwards f JOIN operations o ON o.id=f.operation_id WHERE length(f.encrypted_request)=0 AND o.updated_at<=?1 LIMIT ?2",
        )?;
        let rows = query.query_map(params![old_sends, (*budget).max(0)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, key) in forwards {
        retire(tx, FORWARD_KEY, &key, now)?;
        retire(tx, OPERATION_ID, &id, now)?;
        tx.execute(
            "DELETE FROM runtime WHERE key >= 'forward-projection:'||?1||':' AND key < 'forward-projection:'||?1||';'",
            [&id],
        )?;
        tx.execute("DELETE FROM message_forwards WHERE operation_id=?1", [&id])?;
        tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    let posts = {
        let mut query = tx.prepare(
            "SELECT m.operation_id,m.key_hash FROM moment_posts m JOIN operations o ON o.id=m.operation_id WHERE length(m.encrypted_request)=0 AND o.updated_at<=?1 LIMIT ?2",
        )?;
        let rows = query.query_map(params![old_sends, (*budget).max(0)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, key) in posts {
        retire(tx, MOMENT_POST_KEY, &key, now)?;
        retire(tx, OPERATION_ID, &id, now)?;
        tx.execute("DELETE FROM moment_posts WHERE operation_id=?1", [&id])?;
        tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    Ok(retired)
}

fn retire_mutation_receipts(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let mut retired = 0;
    let old = cutoff(now, MUTATION_RECEIPT_DAYS);
    for (table, family) in [
        ("group_mutations", GROUP_KEY),
        ("contact_mutations", CONTACT_KEY),
    ] {
        let rows = {
            let mut query = tx.prepare(&format!(
                "SELECT t.operation_id,t.key_hash FROM {table} t JOIN operations o ON o.id=t.operation_id WHERE length(t.encrypted_request)=0 AND o.updated_at<=?1 LIMIT ?2"
            ))?;
            let rows = query.query_map(params![old, (*budget).max(0)], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, key) in rows {
            retire(tx, family, &key, now)?;
            retire(tx, OPERATION_ID, &id, now)?;
            tx.execute(&format!("DELETE FROM {table} WHERE operation_id=?1"), [&id])?;
            tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
            retired += take(budget, 1);
        }
    }
    for id in ids(
        tx,
        "SELECT r.operation_id FROM outgoing_recalls r JOIN operations o ON o.id=r.operation_id WHERE length(r.encrypted_request)=0 AND o.updated_at<=?1 LIMIT ?2",
        params![old, (*budget).max(0)],
    )? {
        for key in ids(
            tx,
            "SELECT key_hash FROM recall_keys WHERE operation_id=?1",
            [&id],
        )? {
            retire(tx, RECALL_KEY, &key, now)?;
        }
        retire(tx, OPERATION_ID, &id, now)?;
        tx.execute("DELETE FROM recall_keys WHERE operation_id=?1", [&id])?;
        tx.execute("DELETE FROM outgoing_recalls WHERE operation_id=?1", [&id])?;
        tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    for id in ids(
        tx,
        &format!(
            "SELECT id FROM operations \
             WHERE kind IN ({KEYLESS_OPERATIONS}) \
               AND state IN ({FINAL_OPERATION_STATES}) \
               AND updated_at<=?1 LIMIT ?2"
        ),
        params![cutoff(now, RAW_DAYS), (*budget).max(0)],
    )? {
        retire(tx, OPERATION_ID, &id, now)?;
        tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
        retired += take(budget, 1);
    }
    Ok(retired)
}

/// Remove finished download jobs older than [`IDLE_ASSET_DAYS`] (and retryable
/// failed, cancelled, expired or unsupported download jobs older than
/// [`RECEIPT_DAYS`]), along with their `job-event:` runtime note, once no newer
/// renewal link (`download:{asset_id}:after:{id}`) points past them. Neither
/// the key nor the job ID is added to `retired_keys`, so the attachment can
/// always be fetched again cleanly.
pub(super) fn remove_download_jobs(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    if *budget <= 0 {
        return Ok(0);
    }
    let mut removed = 0;
    for id in ids(
        tx,
        "SELECT id FROM media_jobs \
         WHERE state IN ('available','failed','cancelled','expired','unsupported') \
           AND kind='download' \
           AND ( \
             (retryable=0 AND updated_at<=?1) \
             OR (retryable=1 AND state!='available' AND updated_at<=?2) \
           ) \
           AND NOT EXISTS( \
             SELECT 1 FROM media_jobs s \
             WHERE s.idempotency_key='download:' \
               ||coalesce(json_extract(media_jobs.data_json,'$.assetId'),'') \
               ||':after:'||media_jobs.id \
           ) \
         LIMIT ?3",
        params![
            cutoff(now, IDLE_ASSET_DAYS),
            cutoff(now, RECEIPT_DAYS),
            (*budget).max(0)
        ],
    )? {
        tx.execute("DELETE FROM runtime WHERE key='job-event:'||?1", [&id])?;
        tx.execute("DELETE FROM media_jobs WHERE id=?1", [&id])?;
        removed += take(budget, 1);
    }
    Ok(removed)
}

/// Remove recreatable message attachment rows older than [`IDLE_ASSET_DAYS`]
/// when no download job or queued automatic download names them:
/// - profile-backed `available` `image` and `voice` rows (`profile_key='message'`,
///   recreatable directly from the official profile; sent stickers with
///   `profile_key='sticker-message:...'` are kept);
/// - byte-less non-voice `pending`, `expired`, `failed`, `cancelled` or
///   `unsupported` rows.
///
/// Aged `file`/`video` profile-backed rows (which need XML `md5` verification)
/// and byte-less `voice` rows (which need `inline: None` verification) are
/// pruned after unsealing their plans in `wechat-core` via
/// [`Store::recreatable_plan_candidates_after`] and
/// [`Store::delete_recreatable_media_asset`].
///
/// Their IDs are not added to `retired_keys`: listing the message's media
/// deterministically recreates the same ID from the official profile.
pub(super) fn remove_idle_assets(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    if *budget <= 0 {
        return Ok(0);
    }
    let mut removed = 0;
    for id in ids(
        tx,
        "SELECT id FROM media_assets a \
         WHERE message_id IS NOT NULL \
           AND updated_at<=?1 \
           AND ( \
             (profile_key='message' AND kind IN ('image','voice') \
              AND payload IS NULL AND payload_file IS NULL \
              AND json_extract(metadata_json,'$.state')='available') \
             OR (payload IS NULL AND payload_file IS NULL AND profile_key IS NULL \
                 AND kind!='voice' \
                 AND json_extract(metadata_json,'$.state') \
                     IN ('pending','expired','failed','cancelled','unsupported')) \
           ) \
           AND NOT EXISTS( \
             SELECT 1 FROM media_jobs j \
             WHERE j.idempotency_key='download:'||a.id \
                OR (j.idempotency_key>='download:'||a.id||':after:' \
                    AND j.idempotency_key<'download:'||a.id||':after;') \
           ) \
           AND NOT EXISTS( \
             SELECT 1 FROM media_jobs j \
             WHERE j.state IN ('queued','running') \
               AND json_extract(j.data_json,'$.assetId')=a.id \
           ) \
           AND NOT EXISTS( \
             SELECT 1 FROM runtime r \
             WHERE r.key IN ('received-media:'||a.id,'received-voice:'||a.id) \
           ) \
         LIMIT ?2",
        params![cutoff(now, IDLE_ASSET_DAYS), (*budget).max(0)],
    )? {
        tx.execute("DELETE FROM media_assets WHERE id=?1", [&id])?;
        removed += take(budget, 1);
    }
    Ok(removed)
}

/// Evict sidecar-only cached message attachments (`payload_file` with
/// `officialWriteback='unsupported'`: received stickers, link thumbnails,
/// quoted images, chat-history items) past [`SIDECAR_MEDIA_DAYS`],
/// [`SIDECAR_MEDIA_MAX_COUNT`] or [`SIDECAR_MEDIA_MAX_BYTES`], oldest-accessed
/// first. Deletes any finished download job for each evicted asset so a later
/// listing shows `pending` and can fetch fresh bytes. Returns the removed row
/// count and payload filenames to unlink after the transaction commits.
pub(super) fn prune_sidecar_media_assets(
    tx: &Transaction,
    now: i64,
    budget: &mut i64,
) -> Result<(usize, Vec<String>)> {
    if *budget <= 0 {
        return Ok((0, Vec::new()));
    }
    let old = cutoff(now, SIDECAR_MEDIA_DAYS);
    let (total_rows, total_bytes, oldest): (i64, i64, Option<String>) = tx.query_row(
        "SELECT count(*), \
                coalesce(sum(coalesce(json_extract(metadata_json,'$.byteLength'),0)),0), \
                min(updated_at) \
         FROM media_assets \
         WHERE message_id IS NOT NULL AND payload_file IS NOT NULL AND profile_key IS NULL \
           AND json_extract(metadata_json,'$.officialWriteback')='unsupported'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let over_age = oldest.as_deref().is_some_and(|ts| ts <= old.as_str());
    if total_rows == 0
        || (!over_age
            && total_rows <= SIDECAR_MEDIA_MAX_COUNT
            && total_bytes <= SIDECAR_MEDIA_MAX_BYTES)
    {
        return Ok((0, Vec::new()));
    }
    let candidates = {
        let mut q = tx.prepare(
            "SELECT a.id, a.payload_file, a.updated_at, \
                    coalesce(json_extract(a.metadata_json,'$.byteLength'),0) \
             FROM media_assets a \
             WHERE a.message_id IS NOT NULL AND a.payload_file IS NOT NULL \
               AND a.profile_key IS NULL \
               AND json_extract(a.metadata_json,'$.officialWriteback')='unsupported' \
               AND NOT EXISTS( \
                 SELECT 1 FROM media_jobs j \
                 WHERE j.state IN ('queued','running') \
                   AND json_extract(j.data_json,'$.assetId')=a.id \
               ) \
               AND NOT EXISTS( \
                 SELECT 1 FROM runtime r \
                 WHERE r.key IN ('received-media:'||a.id,'received-voice:'||a.id) \
               ) \
             ORDER BY a.updated_at ASC, a.id ASC \
             LIMIT ?1",
        )?;
        let rows = q.query_map([(*budget).max(0)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut remaining_rows = total_rows;
    let mut remaining_bytes = total_bytes;
    let mut removed = 0;
    let mut files = Vec::new();
    for (id, file, updated_at, byte_len) in candidates {
        if *budget <= 0 {
            break;
        }
        let evict = updated_at <= old
            || remaining_rows > SIDECAR_MEDIA_MAX_COUNT
            || remaining_bytes > SIDECAR_MEDIA_MAX_BYTES;
        if !evict {
            break;
        }
        delete_finished_download_jobs_for_asset(tx, &id)?;
        tx.execute("DELETE FROM media_assets WHERE id=?1", [&id])?;
        let still_referenced: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_assets WHERE payload_file=?1) \
             OR EXISTS(SELECT 1 FROM media_sources WHERE payload_file=?1)",
            [&file],
            |r| r.get(0),
        )?;
        if !still_referenced {
            files.push(file);
        }
        remaining_rows -= 1;
        remaining_bytes = remaining_bytes.saturating_sub(byte_len.max(0));
        removed += take(budget, 1);
    }
    Ok((removed, files))
}

fn delete_finished_download_jobs_for_asset(tx: &Transaction, asset_id: &str) -> Result<()> {
    let job_ids = ids(
        tx,
        "SELECT id FROM media_jobs \
         WHERE kind='download' AND state NOT IN ('queued','running') \
           AND (idempotency_key='download:'||?1 \
                OR (idempotency_key>='download:'||?1||':after:' \
                    AND idempotency_key<'download:'||?1||':after;'))",
        [asset_id],
    )?;
    for job_id in job_ids {
        tx.execute("DELETE FROM runtime WHERE key='job-event:'||?1", [&job_id])?;
        tx.execute("DELETE FROM media_jobs WHERE id=?1", [&job_id])?;
    }
    Ok(())
}

/// Cap `skipped-control:` (and paired `sync-control:`) to at most
/// [`SKIPPED_CONTROL_PER_FORM`] newest samples per command form and
/// [`SKIPPED_CONTROL_TOTAL`] total, and cap `favorite-skipped:` to
/// [`SKIPPED_CONTROL_TOTAL`] newest entries (owner decision 2026-12-10).
pub(super) fn prune_skipped_controls(tx: &Transaction, budget: &mut i64) -> Result<usize> {
    if *budget <= 0 {
        return Ok(0);
    }
    let mut removed = 0;
    let skipped_count: i64 = tx.query_row(
        "SELECT count(*) FROM runtime WHERE key>='skipped-control:' AND key<'skipped-control;'",
        [],
        |r| r.get(0),
    )?;
    if skipped_count > SKIPPED_CONTROL_PER_FORM {
        let excess = {
            let mut q = tx.prepare(
                "SELECT rowid, key FROM ( \
                   SELECT rowid, key, \
                     ROW_NUMBER() OVER ( \
                       PARTITION BY \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.commandId') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.messageType') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.classification') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                               AND json_array_length(json_extract(CAST(value AS TEXT),'$.operationIds'))>0 \
                              THEN json_extract(CAST(value AS TEXT),'$.operationIds') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.systemKind') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.peerKind') END, \
                         CASE WHEN json_valid(CAST(value AS TEXT)) \
                              THEN json_extract(CAST(value AS TEXT),'$.reason') END \
                       ORDER BY rowid DESC \
                     ) AS form_rank, \
                     ROW_NUMBER() OVER (ORDER BY rowid DESC) AS total_rank \
                   FROM runtime \
                   WHERE key>='skipped-control:' AND key<'skipped-control;' \
                 ) WHERE form_rank>?1 OR total_rank>?2 \
                 ORDER BY rowid ASC LIMIT ?3",
            )?;
            let rows = q.query_map(
                params![
                    SKIPPED_CONTROL_PER_FORM,
                    SKIPPED_CONTROL_TOTAL,
                    (*budget).max(0)
                ],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if !excess.is_empty() {
            let unfinished = ids(
                tx,
                &format!(
                    "SELECT id FROM apply_intents \
                     WHERE stream IN ({}) AND state IN ('pending','blocked')",
                    crate::APPLY_INTENT_STREAMS_SQL
                ),
                [],
            )?;
            let recalls: BTreeSet<Vec<u8>> = {
                let mut q = tx.prepare(
                    "SELECT value FROM runtime \
                     WHERE key>='recall-control:' AND key<'recall-control;'",
                )?;
                let rows = q.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (rowid, key) in excess {
                removed += tx.execute("DELETE FROM runtime WHERE rowid=?1", [rowid])?;
                if let Some(receipt) = key.strip_prefix("skipped-control:") {
                    let keep = unfinished.iter().any(|id| receipt.contains(id.as_str()))
                        || recalls.contains(receipt.as_bytes());
                    if !keep {
                        removed += tx.execute(
                            "DELETE FROM runtime WHERE key=?1",
                            [format!("sync-control:{receipt}")],
                        )?;
                    }
                }
                let _ = take(budget, 1);
            }
        }
    }
    if *budget > 0 {
        let fav_count: i64 = tx.query_row(
            "SELECT count(*) FROM runtime \
             WHERE key>='favorite-skipped:' AND key<'favorite-skipped;'",
            [],
            |r| r.get(0),
        )?;
        let fav_excess = fav_count.saturating_sub(SKIPPED_CONTROL_TOTAL).min(*budget);
        if fav_excess > 0 {
            removed += take(
                budget,
                tx.execute(
                    "DELETE FROM runtime WHERE rowid IN ( \
                       SELECT rowid FROM runtime \
                       WHERE key>='favorite-skipped:' AND key<'favorite-skipped;' \
                       ORDER BY rowid ASC LIMIT ?1 \
                     )",
                    [fav_excess],
                )?,
            );
        }
    }
    Ok(removed)
}

/// Remove sticker catalog previews whose preparation window has ended. The
/// catalog mints a preview ID per pack, image and day, so it never lists an
/// earlier day's ID again, and reading, downloading or fetching the content of
/// an expired preview already fails. A preview waits while a queued or running
/// download names it, or while it still holds bytes:
/// [`Store::expire_sticker_preparation_assets`] releases those first.
/// Their IDs aren't retired: nothing can reuse them, so a retired key would
/// only add a row for good. Reading one returns `not_found`.
pub(super) fn remove_expired_previews(
    tx: &Transaction,
    now: i64,
    budget: &mut i64,
) -> Result<usize> {
    let mut removed = 0;
    for id in ids(
        tx,
        // `_` is a LIKE wildcard; '`' is the byte after '_', ending the range.
        "SELECT id FROM media_assets a WHERE id>='sticker_preview_' AND id<'sticker_preview`' AND message_id IS NULL AND payload IS NULL AND payload_file IS NULL AND profile_key IS NULL AND json_extract(metadata_json,'$.preparationExpiresAt')<=?1 AND NOT EXISTS(SELECT 1 FROM media_jobs j WHERE j.state IN ('queued','running') AND json_extract(j.data_json,'$.assetId')=a.id) LIMIT ?2",
        params![now, (*budget).max(0)],
    )? {
        tx.execute("DELETE FROM media_assets WHERE id=?1", [&id])?;
        removed += take(budget, 1);
    }
    Ok(removed)
}

/// Maximum forward clock skew tolerated on a temporary note conflict-copy
/// dedup record's `createdAt` timestamp (5 minutes).
const NOTE_CONFLICT_CLOCK_SKEW_SECS: i64 = 5 * 60;

/// Remove metadata receipts and hydration checkpoints whose request finished,
/// QR images whose login finished, expired note conflict-copy dedup notes, and
/// expired pagination views. None is read again.
pub(super) fn remove_finished(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let mut removed = take(
        budget,
        write_found(
            tx,
            "DELETE FROM runtime WHERE rowid IN",
            "SELECT r.rowid FROM runtime r WHERE r.key>='metadata-receipt:' AND r.key<'metadata-receipt;'
                AND NOT EXISTS(SELECT 1 FROM runtime p WHERE p.key='metadata-pending:'||substr(r.key,18)) LIMIT ?1",
            [(*budget).max(0)],
        )?,
    );
    removed += take(
        budget,
        write_found(
            tx,
            "DELETE FROM runtime WHERE rowid IN",
            "SELECT r.rowid FROM runtime r WHERE r.key>='metadata-hydrated:' AND r.key<'metadata-hydrated;'
                AND NOT EXISTS(SELECT 1 FROM runtime p WHERE p.key='metadata-pending:'||substr(r.key,19)) LIMIT ?1",
            [(*budget).max(0)],
        )?,
    );
    removed += take(
        budget,
        write_found(
            tx,
            "DELETE FROM runtime WHERE rowid IN",
            "SELECT r.rowid FROM runtime r WHERE r.key>='metadata-unreadable:' AND r.key<'metadata-unreadable;'
                AND NOT EXISTS(SELECT 1 FROM runtime p WHERE p.key='metadata-pending:'||substr(r.key,21)) LIMIT ?1",
            [(*budget).max(0)],
        )?,
    );
    removed += take(
        budget,
        write_found(
            tx,
            "DELETE FROM runtime WHERE rowid IN",
            &format!(
                "SELECT r.rowid FROM runtime r WHERE r.key>='qr:' AND r.key<'qr;' AND NOT EXISTS(SELECT 1 FROM operations o
                    WHERE o.id=substr(r.key,4) AND o.kind='login' AND o.state NOT IN ({FINAL_OPERATION_STATES})) LIMIT ?1"
            ),
            [(*budget).max(0)],
        )?,
    );
    removed += take(
        budget,
        write_found(
            tx,
            "DELETE FROM runtime WHERE rowid IN",
            "SELECT rowid FROM runtime WHERE key>='favorite-note-conflict:' AND key<'favorite-note-conflict;'
                AND (NOT json_valid(CAST(value AS TEXT))
                     OR typeof(json_extract(CAST(value AS TEXT),'$.expiresAt'))!='integer'
                     OR typeof(json_extract(CAST(value AS TEXT),'$.createdAt'))!='integer'
                     OR json_extract(CAST(value AS TEXT),'$.expiresAt')<=?1
                     OR json_extract(CAST(value AS TEXT),'$.createdAt')<=?2
                     OR json_extract(CAST(value AS TEXT),'$.createdAt')>?3
                     OR json_extract(CAST(value AS TEXT),'$.expiresAt')>?4
                     OR json_extract(CAST(value AS TEXT),'$.expiresAt')<json_extract(CAST(value AS TEXT),'$.createdAt')) LIMIT ?5",
            params![
                now,
                now.saturating_sub(DAY),
                now.saturating_add(NOTE_CONFLICT_CLOCK_SKEW_SECS),
                now.saturating_add(DAY),
                (*budget).max(0),
            ],
        )?,
    );
    removed += take(
        budget,
        write_found(
            tx,
            "DELETE FROM pagination_views WHERE id IN",
            "SELECT id FROM pagination_views WHERE expires_at<=?1 LIMIT ?2",
            params![now, (*budget).max(0)],
        )?,
    );
    Ok(removed)
}

/// Remove Moments comment jobs 7 days after they were created, whatever
/// their state: the owner's choice (2026-12-08), unlike the other job
/// families. A queued or submitting job that has not changed for as long
/// can't be running; it is ended first, as a restart ends it, so its last
/// event says how it stopped. Only the operation ID is retired, so reading it
/// reports `operation_expired`; the key is not, so a reused key starts a new
/// comment.
fn remove_moment_comments(tx: &Transaction, now: i64, budget: &mut i64) -> Result<usize> {
    let old = cutoff(now, MOMENT_COMMENT_DAYS);
    let stamp = at(now, 0).to_rfc3339();
    let rows = {
        let mut query = tx.prepare(
            "SELECT c.operation_id,c.phase,o.kind FROM moment_comments c JOIN operations o ON o.id=c.operation_id \
             WHERE o.created_at<=?1 AND (c.phase NOT IN ('queued','submitting') OR o.updated_at<=?1) LIMIT ?2",
        )?;
        let rows = query.query_map(params![old, (*budget).max(0)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut removed = 0;
    for (id, phase, kind) in rows {
        use crate::MomentCommentPhase as Phase;
        use wechat_error::codes;
        let ended = match Phase::from_name(&phase)? {
            Phase::Queued => Some((Phase::Failed, "not_attempted", codes::OPERATION_INTERRUPTED)),
            Phase::Submitting => Some((
                Phase::NeedsReview,
                "unknown",
                codes::SUBMISSION_OUTCOME_UNKNOWN,
            )),
            _ => None,
        };
        if let Some((phase, outcome, code)) = ended {
            let state = phase.operation_state();
            tx.execute(
                "UPDATE moment_comments SET phase=?2 WHERE operation_id=?1",
                params![id, phase.name()],
            )?;
            tx.execute(
                "UPDATE operations SET state=?2,updated_at=?5,\
                 result_json=json_set(result_json,'$.remoteOutcome',?3,'$.code',?4) WHERE id=?1",
                params![id, state, outcome, code.as_str(), stamp],
            )?;
            operation_event(tx, &id, &kind, state, &stamp)?;
        }
        retire(tx, OPERATION_ID, &id, now)?;
        tx.execute("DELETE FROM moment_comments WHERE operation_id=?1", [&id])?;
        tx.execute("DELETE FROM operations WHERE id=?1", [&id])?;
        removed += take(budget, 1);
    }
    Ok(removed)
}

/// An aged message attachment whose safe pruning depends on inspecting its
/// sealed download plan in `wechat-core`: either a profile-backed `file`/`video`
/// (verifying XML `expected_md5 == profile_key`) or a byte-less `voice` row
/// (verifying `inline` is `None`).
#[derive(Clone)]
pub struct RecreatableAssetCandidate {
    pub record: MediaAssetRecord,
    pub profile_key: Option<String>,
    pub updated_at: String,
}

impl Store {
    /// Aged message attachments after `after` in ID order whose pruning requires
    /// opening their sealed plan (`file`/`video` profile-backed rows and
    /// byte-less `voice` rows). Reads only.
    pub fn recreatable_plan_candidates_after(
        &self,
        account: &str,
        now: i64,
        after: &str,
        limit: usize,
    ) -> Result<Vec<RecreatableAssetCandidate>> {
        self.control(account, |db| {
            let rows = {
                let mut query = db.prepare(
                    "SELECT id, profile_key, updated_at FROM media_assets a \
                     WHERE message_id IS NOT NULL \
                       AND updated_at<=?1 AND id>?2 \
                       AND payload IS NULL AND payload_file IS NULL \
                       AND ( \
                         (profile_key IS NOT NULL AND kind IN ('file','video') \
                          AND json_extract(metadata_json,'$.state')='available') \
                         OR (profile_key IS NULL AND kind='voice' \
                             AND json_extract(metadata_json,'$.state') \
                                 IN ('pending','expired','failed','cancelled','unsupported')) \
                       ) \
                       AND NOT EXISTS( \
                         SELECT 1 FROM media_jobs j \
                         WHERE j.idempotency_key='download:'||a.id \
                            OR (j.idempotency_key>='download:'||a.id||':after:' \
                                AND j.idempotency_key<'download:'||a.id||':after;') \
                       ) \
                       AND NOT EXISTS( \
                         SELECT 1 FROM media_jobs j \
                         WHERE j.state IN ('queued','running') \
                           AND json_extract(j.data_json,'$.assetId')=a.id \
                       ) \
                       AND NOT EXISTS( \
                         SELECT 1 FROM runtime r \
                         WHERE r.key IN ('received-media:'||a.id,'received-voice:'||a.id) \
                       ) \
                     ORDER BY id LIMIT ?3",
                )?;
                let mapped = query.query_map(
                    params![cutoff(now, IDLE_ASSET_DAYS), after, limit as i64],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()?
            };
            rows.into_iter()
                .map(|(id, profile_key, updated_at)| {
                    Ok(RecreatableAssetCandidate {
                        record: crate::media::read_asset(db, &id)?,
                        profile_key,
                        updated_at,
                    })
                })
                .collect()
        })
    }

    /// Delete a verified recreatable message attachment row if its `updated_at`
    /// and `plan` have not changed and no download job or auto-download note
    /// appeared in the meantime. Does not add to `retired_keys`.
    pub fn delete_recreatable_media_asset(
        &self,
        account: &str,
        id: &str,
        expected_updated_at: &str,
        expected_plan: &[u8],
    ) -> Result<bool> {
        self.control(account, |db| {
            let deleted = db.execute(
                "DELETE FROM media_assets \
                 WHERE id=?1 AND updated_at=?2 AND plan=?3 \
                   AND message_id IS NOT NULL AND payload IS NULL AND payload_file IS NULL \
                   AND NOT EXISTS( \
                     SELECT 1 FROM media_jobs j \
                     WHERE j.idempotency_key='download:'||media_assets.id \
                        OR (j.idempotency_key>='download:'||media_assets.id||':after:' \
                            AND j.idempotency_key<'download:'||media_assets.id||':after;') \
                   ) \
                   AND NOT EXISTS( \
                     SELECT 1 FROM media_jobs j \
                     WHERE j.state IN ('queued','running') \
                       AND json_extract(j.data_json,'$.assetId')=media_assets.id \
                   ) \
                   AND NOT EXISTS( \
                     SELECT 1 FROM runtime r \
                     WHERE r.key IN ('received-media:'||media_assets.id,'received-voice:'||media_assets.id) \
                   )",
                params![id, expected_updated_at, expected_plan],
            )?;
            Ok(deleted > 0)
        })
    }
}
