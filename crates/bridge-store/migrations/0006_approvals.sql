-- Connections are runtime-owned, not resumable permission grants.
CREATE TABLE approval_connections (
 task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id),
 connection_id TEXT NOT NULL,
 dispatch_token TEXT NOT NULL
);
CREATE TABLE approval_requests (
 id TEXT PRIMARY KEY NOT NULL,
 task_id TEXT NOT NULL REFERENCES tasks(id),
 connection_id TEXT NOT NULL,
 request_key TEXT NOT NULL,
 prompt_json TEXT NOT NULL CHECK(json_valid(prompt_json)),
 state TEXT NOT NULL CHECK(state IN ('pending','decided','consumed','resolved','invalidated')),
 response_json TEXT CHECK(response_json IS NULL OR json_valid(response_json)),
 created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
 UNIQUE(task_id, connection_id, request_key)
);
CREATE INDEX approval_requests_task ON approval_requests(task_id, created_ms, id);
