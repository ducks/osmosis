CREATE TABLE workspaces (
 id TEXT PRIMARY KEY NOT NULL,
 owner TEXT NOT NULL,
 root_path TEXT NOT NULL,
 root_device TEXT NOT NULL,
 root_inode TEXT NOT NULL,
 UNIQUE(owner, root_path)
);
CREATE TABLE workspace_grants (
 workspace_id TEXT NOT NULL REFERENCES workspaces(id),
 owner TEXT NOT NULL,
 service_id TEXT NOT NULL REFERENCES services(id),
 permission TEXT NOT NULL CHECK(permission IN ('read', 'execute', 'message', 'artifact')),
 PRIMARY KEY(workspace_id, owner, service_id, permission)
);
CREATE TABLE permission_audit (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 owner TEXT NOT NULL,
 workspace_id TEXT NOT NULL REFERENCES workspaces(id),
 service_id TEXT REFERENCES services(id),
 action TEXT NOT NULL,
 permission TEXT,
 timestamp_ms INTEGER NOT NULL CHECK(timestamp_ms >= 0)
);
CREATE TABLE artifacts (
 id TEXT PRIMARY KEY NOT NULL,
 task_id TEXT NOT NULL REFERENCES tasks(id),
 owner TEXT NOT NULL,
 name TEXT NOT NULL,
 media_type TEXT NOT NULL,
 size INTEGER NOT NULL CHECK(size >= 0 AND size <= 10485760),
 sha256 TEXT NOT NULL,
 bytes BLOB NOT NULL CHECK(length(bytes) = size)
);
CREATE INDEX artifacts_task ON artifacts(owner, task_id, id);
