//! Named SQL queries shared across `wechat-store` modules, kept under the
//! 200-column formatting rule and indexed against schema v18.

/// Every stream stored in `apply_intents`. Including `stream IN (...)` lets
/// SQLite seek `apply_intents_stream(stream, state, created_at, id)` instead
/// of scanning all projected rows.
pub(crate) const APPLY_INTENT_STREAMS_SQL: &str =
    "'message','contact','openim','stickers','sticker_packs','moments'";

pub(crate) const RUNTIME_PREFIX_BOUNDED: &str =
    "SELECT key,value FROM runtime WHERE key>=?1 AND key<?2 ORDER BY key LIMIT ?3";
pub(crate) const RUNTIME_PREFIX_UNBOUNDED: &str =
    "SELECT key,value FROM runtime WHERE key>=?1 ORDER BY key LIMIT ?2";
pub(crate) const RUNTIME_KEYS_BY_PREFIX_BOUNDED: &str =
    "SELECT key FROM runtime WHERE key>=?1 AND key<?2 ORDER BY key";
pub(crate) const RUNTIME_KEYS_BY_PREFIX_UNBOUNDED: &str =
    "SELECT key FROM runtime WHERE key>=?1 ORDER BY key";
pub(crate) const BIG_XML_JOBS: &str = "SELECT key,value FROM runtime \
     WHERE key>='big-xml-expand:' AND key<'big-xml-expand;' \
     ORDER BY rowid LIMIT 1000";
pub(crate) const PENDING_READS: &str =
    "SELECT count(*) FROM runtime WHERE key>='read-pending:' AND key<'read-pending;'";
pub(crate) const PENDING_READ_INTENTS: &str = "SELECT substr(key,14),value FROM runtime \
     WHERE key>='read-pending:' AND key<'read-pending;' \
     ORDER BY key LIMIT 100";
pub(crate) const PENDING_METADATA: &str = "SELECT substr(p.key,18),r.value \
     FROM runtime p JOIN runtime r ON r.key='metadata-receipt:'||substr(p.key,18) \
     WHERE p.key>='metadata-pending:' AND p.key<'metadata-pending;' \
     ORDER BY p.key LIMIT 1000";
pub(crate) const MEDIA_SOURCE_IDS_BOUNDED: &str =
    "SELECT id FROM media_sources WHERE id>=?1 AND id<?2 ORDER BY id LIMIT ?3";
pub(crate) const MEDIA_SOURCE_IDS_UNBOUNDED: &str =
    "SELECT id FROM media_sources WHERE id>=?1 ORDER BY id LIMIT ?2";
pub(crate) const FORGET_AUTHORIZATION: &str =
    "DELETE FROM runtime WHERE key IN ('account-state','validated-generation') \
     OR (key>='qr:' AND key<'qr;')";
pub(crate) const PROTECTED_STATE_EXISTS: &str =
    "SELECT EXISTS(SELECT 1 FROM runtime WHERE key<'retention-day:' OR key>='retention-day;') \
     OR EXISTS(SELECT 1 FROM outbox) \
     OR EXISTS(SELECT 1 FROM apply_intents) \
     OR EXISTS(SELECT 1 FROM media_sources) \
     OR EXISTS(SELECT 1 FROM media_jobs) \
     OR EXISTS(SELECT 1 FROM media_assets) \
     OR EXISTS(SELECT 1 FROM pagination_views) \
     OR EXISTS(SELECT 1 FROM message_recalls) \
     OR EXISTS(SELECT 1 FROM outgoing_recalls) \
     OR EXISTS(SELECT 1 FROM group_mutations) \
     OR EXISTS(SELECT 1 FROM contact_mutations) \
     OR EXISTS(SELECT 1 FROM message_forwards) \
     OR EXISTS(SELECT 1 FROM moment_comments) \
     OR EXISTS(SELECT 1 FROM moment_posts) \
     OR EXISTS(SELECT 1 FROM call_sessions) \
     OR EXISTS(SELECT 1 FROM call_actions)";

pub(crate) const PENDING_SYNC_COUNT: &str = "SELECT count(*) FROM apply_intents \
     WHERE stream IN ('message','contact','openim','stickers','sticker_packs','moments') \
       AND state IN ('pending','blocked')";
pub(crate) const BLOCKED_SYNC_COUNT: &str = "SELECT count(*) FROM apply_intents \
     WHERE stream IN ('message','contact','openim','stickers','sticker_packs','moments') \
       AND state='blocked'";
pub(crate) const HAS_BLOCKED_SYNC: &str = "SELECT EXISTS(SELECT 1 FROM apply_intents \
     WHERE stream IN ('message','contact','openim','stickers','sticker_packs','moments') \
       AND state='blocked')";
pub(crate) const RETRY_BLOCKED_SYNC: &str = "UPDATE apply_intents SET state='pending' \
     WHERE stream IN ('message','contact','openim','stickers','sticker_packs','moments') \
       AND state='blocked'";

pub(crate) const SEND_JOBS_FOR_SOURCE_RELEASE: &str =
    "SELECT id,finished FROM (\
        SELECT j.id AS id,\
            (j.retryable=0 AND j.updated_at<=?1 AND (\
                j.state IN ('failed','cancelled') \
                OR (j.state='needs_review' AND coalesce(j.error_code,'')='review_expired') \
                OR (j.state='accepted' \
                    AND coalesce(json_extract(j.data_json,'$.result.profileProjection'),'') IN ('complete','not_applicable') \
                    AND coalesce(json_extract(j.data_json,'$.result.officialMediaWriteback'),'') IN ('complete','not_applicable'))\
            )) AS finished,\
            json_extract(j.data_json,'$.sourceId') AS source \
        FROM media_jobs j \
        WHERE j.kind='send' \
          AND j.state IN ('queued','running','accepted','available','failed','cancelled','needs_review','expired','unsupported')\
     ) WHERE finished=0 OR EXISTS(SELECT 1 FROM media_sources s WHERE s.id=source) \
     ORDER BY id";

pub(crate) const STICKER_PREP_SOURCES_FOR_RELEASE: &str =
    "SELECT json_extract(data_json,'$.sourceId'), \
        (retryable=0 AND updated_at<=?1 AND (\
            ((state IN ('failed','cancelled','unsupported','expired') \
              OR (state='available' AND (kind='sticker_prepare' OR json_extract(data_json,'$.profileWriteback')='complete'))) \
             AND (coalesce(json_extract(data_json,'$.serverAcceptance'),'')!='accepted' \
                  OR coalesce(json_extract(data_json,'$.profileWriteback'),'')='complete' \
                  OR length(payload)=0)) \
            OR (state='needs_review' AND coalesce(error_code,'')='review_expired')\
        )) \
     FROM media_jobs \
     WHERE state IN ('queued','running','accepted','available','failed','cancelled','needs_review','expired','unsupported') \
       AND kind IN ('sticker_prepare','sticker_send') \
       AND json_type(data_json,'$.sourceId')='text'";

pub(crate) const EXPIRE_STICKER_PREP_ASSETS: &str =
    "SELECT a.id,a.payload_file,a.metadata_json FROM media_assets a \
     WHERE a.message_id IS NULL \
       AND json_extract(a.metadata_json,'$.preparationExpiresAt')<=?1 \
       AND json_extract(a.metadata_json,'$.state')='available' \
       AND NOT EXISTS(\
           SELECT 1 FROM media_jobs j \
           WHERE j.state IN ('queued','running','needs_review','accepted','available','failed','cancelled','expired','unsupported') \
             AND json_extract(j.data_json,'$.preparationId')=json_extract(a.metadata_json,'$.jobId') \
             AND (j.state IN ('queued','running') \
                  OR (j.state='needs_review' AND coalesce(j.error_code,'')!='review_expired') \
                  OR j.retryable=1 \
                  OR (j.kind IN ('sticker_saved','sticker_acquire') \
                      AND length(j.payload)>0 \
                      AND json_extract(j.data_json,'$.serverAcceptance')='accepted' \
                      AND coalesce(json_extract(j.data_json,'$.profileWriteback'),'')!='complete'))\
       ) LIMIT ?2";
