BEGIN;
ALTER TABLE access_tokens ADD COLUMN token_prefix TEXT;
ALTER TABLE access_tokens ADD COLUMN created_at INTEGER;
ALTER TABLE access_tokens ADD COLUMN last_used_at INTEGER;
ALTER TABLE access_tokens ADD COLUMN revoked_at INTEGER;
PRAGMA user_version=5;
COMMIT;
