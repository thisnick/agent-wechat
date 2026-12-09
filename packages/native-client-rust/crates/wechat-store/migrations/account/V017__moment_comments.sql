-- One daemon-owned Moments comment and its idempotency key. The comment text
-- is sealed by Core; the client ID is kept before the comment is sent.
CREATE TABLE moment_comments(
    operation_id TEXT PRIMARY KEY REFERENCES operations(id),
    key_hash TEXT NOT NULL UNIQUE,
    request_hash TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN ('queued','submitting','succeeded','failed','needs_review')),
    client_id TEXT NOT NULL,
    encrypted_request BLOB NOT NULL
);
PRAGMA user_version=17;
