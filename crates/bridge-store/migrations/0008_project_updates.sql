CREATE TABLE project_subscriptions (
 owner TEXT NOT NULL,
 id TEXT NOT NULL,
 workspace_id TEXT NOT NULL REFERENCES workspaces(id),
 source_service TEXT NOT NULL REFERENCES services(id),
 recipient TEXT NOT NULL REFERENCES services(id),
 document TEXT NOT NULL CHECK(json_valid(document)),
 enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
 PRIMARY KEY(owner,id)
);
CREATE UNIQUE INDEX project_active_destination ON project_subscriptions(owner,workspace_id,source_service,recipient) WHERE enabled=1;
CREATE INDEX project_routes ON project_subscriptions(owner,workspace_id,source_service,enabled);
CREATE TABLE project_updates (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 owner TEXT NOT NULL,
 subscription_id TEXT NOT NULL,
 task_id TEXT NOT NULL REFERENCES tasks(id),
 request_json TEXT NOT NULL CHECK(json_valid(request_json)),
 status TEXT NOT NULL CHECK(status IN ('pending','published','stopped')),
 attempts INTEGER NOT NULL DEFAULT 0,
 next_attempt_ms INTEGER NOT NULL,
 message_id TEXT REFERENCES messages(id),
 reason TEXT,
 created_ms INTEGER NOT NULL,
 updated_ms INTEGER NOT NULL,
 UNIQUE(owner,subscription_id,task_id),
 FOREIGN KEY(owner,subscription_id) REFERENCES project_subscriptions(owner,id)
);
CREATE INDEX project_updates_due ON project_updates(owner,status,next_attempt_ms,sequence);
CREATE TABLE project_subscription_audit (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 owner TEXT NOT NULL,
 subscription_id TEXT NOT NULL,
 action TEXT NOT NULL,
 timestamp_ms INTEGER NOT NULL
);
