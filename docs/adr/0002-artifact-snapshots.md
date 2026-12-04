# ADR 0002: Bounded SQLite artifact snapshots and explicit workspace grants

Date: 2026-12-02. Status: implemented for the local Linux storage layer.

## Decision

Configure workspaces through local operator APIs using a canonical directory path and its device/inode identity. Configuration grants no access. Grants are scoped to workspace, service, owner and operation: read, execute, message or artifact. This first version supports owners only; it does not implement cross-user sharing. These APIs are not exposed as MCP tools.

Session mapping and task submission require execute grants. Dispatch rechecks the grant inside its transaction. Revoked queued work fails without native dispatch; revocation on an active task records interruption intent. Reading task results or native session mappings requires read access. Artifact capture, listing, reads and context references require artifact access independently of read/execute grants. Existing databases receive no implicit grants when migrated.

Artifact sources use Linux `openat2` through rustix, relative to a pinned directory descriptor, with beneath, no-symlink, no-magic-link and no-mount-crossing resolution. Reject absolute/parent paths, hard links, nonregular files and oversized files. Compare source metadata before and after reading to reject observable concurrent changes. Reopening an export root must match its configured identity. Unsupported safe-open functionality fails closed; there is no canonicalize-then-open fallback for artifact paths.

Store immutable snapshot bytes in SQLite alongside their metadata. This avoids a second filesystem publication transaction and a crash window between writing an artifact file and committing its metadata. Capture is explicit and limited to 10 MiB per artifact and 100 MiB per task. Retrieval uses IDs, validates SHA-256 and returns at most 256 KiB per chunk. Reads and capture append metadata-only audit events. Replacing the source file cannot change a stored snapshot.

The SQLite parent directory must already be private on Unix. Reject symlinked or multiply linked database files. Local operator configuration and filesystem ancestors must remain trusted; this does not defend against a hostile process using the same OS account or an administrator replacing the state tree.

## Consequences

SQLite backups contain artifact bytes as well as prompts/results and must be treated as sensitive. Large artifacts are explicitly rejected; splitting or a separate content store is future work. Bounded source reads currently run synchronously while holding a database transaction, so a future server must route capture through a dedicated blocking worker. Remote transport and native execution remain unavailable until their own authorization paths are integrated.

These filesystem controls protect bridge exports. They do not restrict what a native agent or its external tools can access. Native sandbox/profile validation and human approval handling remain separate release gates.

## Evidence

Tests cover root replacement, symlink-swap races, traversal, hard links, FIFOs, public state directories, database links, source changes, restart persistence, revoked and foreign-owner access, artifact quotas, bounds and digest tampering. Linux is the tested platform. No native agent execution or ChatGPT integration is claimed by these tests.

## Local capture and retrieval implementation

The local CLI now offers explicit artifact grants, successful-task capture, listing and verified download. Snapshot bytes and successful task result references commit together. Exact task/path/content retries reuse the existing artifact; changed content creates a new immutable version. Captures are bounded to 1,000 snapshots per task as well as the existing byte limits.

This records an operator-selected snapshot at capture time, not proof of native generation. Result summaries and change-completeness claims remain unchanged. Downloads reauthorize each chunk, verify the assembled digest and publish a private file without overwriting an existing destination. Automatic native discovery and remote handlers remain pending. See `examples/local-artifacts.md`.
