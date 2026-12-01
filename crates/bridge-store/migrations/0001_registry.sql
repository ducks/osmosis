CREATE TABLE services (
 id TEXT PRIMARY KEY NOT NULL,
 owner TEXT NOT NULL,
 document TEXT NOT NULL CHECK(json_valid(document))
);
CREATE TABLE session_mappings (
 id TEXT PRIMARY KEY NOT NULL,
 service_id TEXT NOT NULL REFERENCES services(id),
 owner TEXT NOT NULL,
 workspace_id TEXT NOT NULL,
 native_id TEXT NOT NULL,
 UNIQUE(service_id, native_id)
);
CREATE INDEX sessions_owner ON session_mappings(owner, service_id);
