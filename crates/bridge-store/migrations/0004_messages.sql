CREATE TABLE messages (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 id TEXT UNIQUE NOT NULL,
 owner TEXT NOT NULL,
 workspace_id TEXT NOT NULL REFERENCES workspaces(id),
 recipient TEXT NOT NULL REFERENCES services(id),
 idempotency_key TEXT NOT NULL,
 request_hash TEXT NOT NULL,
 document TEXT NOT NULL CHECK(length(CAST(document AS BLOB)) <= 67584),
 UNIQUE(owner, idempotency_key)
);
CREATE INDEX messages_mailbox ON messages(owner, workspace_id, recipient, sequence);
CREATE TABLE message_audit (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 message_id TEXT NOT NULL REFERENCES messages(id),
 owner TEXT NOT NULL,
 action TEXT NOT NULL CHECK(action = 'message_stored'),
 timestamp_ms INTEGER NOT NULL CHECK(timestamp_ms >= 0)
);
