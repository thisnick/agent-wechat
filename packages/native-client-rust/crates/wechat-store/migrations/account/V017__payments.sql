-- One daemon-owned action on a received transfer: a single submission, never resent.
-- The target claim holds until the service refused the action or nothing was sent;
-- then target_key is cleared so the transfer can be acted on again.
CREATE TABLE payment_actions(
    operation_id TEXT PRIMARY KEY REFERENCES operations(id),
    key_hash TEXT NOT NULL UNIQUE,
    request_hash TEXT NOT NULL,
    target_key TEXT UNIQUE,
    phase TEXT NOT NULL CHECK(phase IN ('queued','submitting','succeeded','failed','needs_review')),
    encrypted_request BLOB NOT NULL
);
PRAGMA user_version=17;
