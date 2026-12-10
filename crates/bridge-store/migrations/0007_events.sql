CREATE TABLE event_subscriptions (
 id TEXT PRIMARY KEY,
 binding TEXT NOT NULL,
 owner TEXT NOT NULL,
 workspace_id TEXT NOT NULL,
 recipient TEXT NOT NULL,
 callback TEXT NOT NULL,
 secret TEXT NOT NULL,
 old_secret TEXT,
 rotation_until_ms INTEGER NOT NULL DEFAULT 0,
 expires_ms INTEGER NOT NULL,
 last_sequence INTEGER NOT NULL,
 revision INTEGER NOT NULL DEFAULT 0,
 attempts INTEGER NOT NULL DEFAULT 0,
 next_attempt_ms INTEGER NOT NULL DEFAULT 0,
 disabled INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX event_subscriptions_due ON event_subscriptions(binding, disabled, next_attempt_ms);
CREATE TABLE event_audit (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 subscription_id TEXT NOT NULL,
 action TEXT NOT NULL,
 timestamp_ms INTEGER NOT NULL
);
