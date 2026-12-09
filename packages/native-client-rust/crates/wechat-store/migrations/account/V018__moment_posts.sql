-- One daemon-owned Moments post job and its idempotency key. The plan
-- (request, prepared media, upload results) is sealed by Core; the client ID
-- is fixed before anything is sent. in_flight is 1 while an upload or the post
-- request is handed to WeChat and its outcome is not recorded.
CREATE TABLE moment_posts(
    operation_id TEXT PRIMARY KEY REFERENCES operations(id),
    key_hash TEXT NOT NULL UNIQUE,
    request_hash TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN ('pending','uploading','posting','done','failed','needs_review')),
    in_flight INTEGER NOT NULL DEFAULT 0 CHECK(in_flight IN (0,1)),
    client_id TEXT NOT NULL,
    -- The uploads the post names, as a JSON array of source IDs, so a
    -- finished job releases them after its sealed plan is compacted.
    source_ids TEXT NOT NULL DEFAULT '[]',
    encrypted_request BLOB NOT NULL
);
-- WeChat answers a repeated client ID with the post it already has, so no two
-- jobs may share one.
CREATE UNIQUE INDEX moment_posts_client_id ON moment_posts(client_id);
PRAGMA user_version=18;
