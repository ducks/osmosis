CREATE TABLE mailbox_credentials (
 id TEXT PRIMARY KEY NOT NULL,
 token_hash TEXT UNIQUE NOT NULL,
 owner TEXT NOT NULL,
 service_id TEXT NOT NULL REFERENCES services(id),
 workspace_id TEXT NOT NULL REFERENCES workspaces(id),
 send_to TEXT REFERENCES services(id),
 can_read INTEGER NOT NULL CHECK(can_read IN (0,1)),
 issued_ms INTEGER NOT NULL CHECK(issued_ms >= 0),
 expires_ms INTEGER NOT NULL CHECK(expires_ms > issued_ms),
 revoked_ms INTEGER
);
CREATE TABLE credential_audit (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 credential_id TEXT NOT NULL REFERENCES mailbox_credentials(id),
 owner TEXT NOT NULL,
 action TEXT NOT NULL CHECK(action IN ('issued','revoked')),
 timestamp_ms INTEGER NOT NULL CHECK(timestamp_ms >= 0)
);
