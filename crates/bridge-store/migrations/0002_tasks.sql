CREATE TABLE tasks (
 id TEXT PRIMARY KEY NOT NULL,
 owner TEXT NOT NULL,
 session_id TEXT NOT NULL REFERENCES session_mappings(id),
 service_id TEXT NOT NULL REFERENCES services(id),
 operation TEXT NOT NULL CHECK(operation IN ('delegate', 'resume')),
 idempotency_key TEXT NOT NULL,
 request_hash TEXT NOT NULL,
 request_json TEXT NOT NULL CHECK(json_valid(request_json)),
 state TEXT NOT NULL CHECK(state IN ('queued', 'dispatching', 'running', 'waiting_for_approval', 'reconciling', 'succeeded', 'failed', 'cancelled', 'timed_out', 'outcome_unknown')),
 created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
 deadline_ms INTEGER NOT NULL CHECK(deadline_ms > created_ms),
 dispatch_token TEXT,
 native_turn_id TEXT,
 cancel_reason TEXT CHECK(cancel_reason IN ('user', 'deadline')),
 result_json TEXT CHECK(result_json IS NULL OR json_valid(result_json)),
 UNIQUE(owner, operation, idempotency_key)
);
CREATE UNIQUE INDEX tasks_session_reserved ON tasks(session_id)
 WHERE state NOT IN ('succeeded', 'failed', 'cancelled', 'timed_out');
CREATE INDEX tasks_queue ON tasks(state, created_ms, id);
CREATE TABLE audit_events (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 task_id TEXT NOT NULL REFERENCES tasks(id),
 owner TEXT NOT NULL,
 action TEXT NOT NULL,
 state TEXT NOT NULL,
 timestamp_ms INTEGER NOT NULL CHECK(timestamp_ms >= 0)
);
CREATE INDEX audit_task_owner ON audit_events(owner, task_id, sequence);
