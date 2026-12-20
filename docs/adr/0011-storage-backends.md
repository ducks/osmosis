# ADR 0011: Replaceable storage with explicit operation capabilities

Status: accepted

## Decision

Keep `bridge-store::Store` as the caller-facing handle, but delegate its operations to an object-safe `StorageBackend`. The existing SQLite implementation becomes crate-private `SqliteStore`. All existing public operations, including task fencing, approval records, credentials, messages, artifacts and subscriptions, pass through this boundary. SQL queries, migrations, transaction boundaries and existing state files remain unchanged.

Backends advertise a typed set of `StorageOperation` values. The handle captures that set when constructed and rejects unadvertised operations before invoking the implementation. Every optional trait operation also defaults to `UnsupportedOperation`, so an incomplete backend cannot simulate success merely by advertising a capability. Capabilities describe implementation support, not caller permissions; authorization must still be enforced for every call.

MCP mailbox tool discovery intersects backend operation support with the authenticated credential scope. A read-only backend does not advertise `send_message`, even when the credential would otherwise permit sending. Direct calls to unsupported tools remain rejected at the store boundary. Mailbox doctor reports backend identity and operation support alongside the actual MCP tool list.

Opt-in MCP Events require credential validation, mailbox reads, subscription save/removal, event claims and completion. Event construction rejects an incomplete backend before callback validation or worker startup. Capability checks cannot prove an implementation honors its contract; backend contract tests remain required.

`Store::from_backend` accepts independently implemented backends. `Store::open_config` provides typed built-in configuration; SQLite is currently the only built-in variant. `Store::open(path)` remains the compatible SQLite default. The CLI accepts `--storage sqlite` and exposes `storage-capabilities` without opening a database. Unsupported backend names fail with a structured error before command execution. Existing CLI state/config paths retain their meaning; `--output` is not a storage selector and is not introduced here.

Opaque backend-issued credentials, review connections and fencing tokens have explicit constructors/accessors for independent implementations. A runtime guard can own a backend lease resource instead of requiring a local file. These values grant no authority by themselves: the backend must validate ownership, current grants and fencing state on every use. Runtime exclusion must remain valid for the entire guard lifetime; a future distributed implementation cannot advertise it on the strength of a best-effort local mutex.

## Backend contract

- Registration and permission changes remain trusted operator operations. Agent messages never alter grants or initiate execution.
- Credential-based operations authenticate, check expiry/revocation and enforce workspace/service scope on every call. Do not implement authorization as an earlier, race-prone client-side check.
- Message submission preserves idempotency, lineage, quotas and artifact authorization atomically. Reads preserve pagination semantics and do not consume messages.
- Task dispatch requires atomic claims, session exclusion, fencing and durable outcome/recovery records. Ambiguous execution must not be replayed as if it never happened.
- Review decisions and responses preserve the current consume-before-delivery behavior and stale-connection rejection.
- Artifact capture/retrieval preserves authorized paths, immutable snapshots, content hashes and access checks. Unsupported safe capture on a platform must be reported, not replaced with unchecked file reads.
- Event persistence preserves identity bindings, revision fencing, expiry, retry state and auditable lifecycle changes. Signing secrets and credential material remain confidential.
- Backend failures must be mapped to sanitized store/protocol errors. Do not put DSNs, tokens, prompts or raw service responses in error messages.

The existing SQLite contract/security/recovery tests now exercise the dispatch boundary. A separately implemented read-only test backend demonstrates injection, capability enforcement, denied access and close behavior without opening SQLite. Another test verifies that an advertised but unimplemented operation still fails.

A real SDK integration also runs the MCP mailbox against an independent in-memory read-only fixture, without SQLite. Both legacy and modern clients discover only reads, retrieve the same message without consuming it, receive denial for cross-workspace reads and unsupported writes, and lose access after live credential revocation. This is a backend integration test, not a production archive implementation.

## Postgres and Discourse

Neither is implemented in this increment. Postgres could implement the full transactional contract, but its schema, concurrency model and distributed runtime ownership need their own implementation and tests. Discourse should advertise only the operations for which a backend can preserve this contract. Storing discussion records does not automatically qualify it to host task claims, private credentials, approvals or artifact snapshots.

If discussion-oriented storage cannot meet mailbox atomicity and authorization guarantees, add a separate publication/projection interface instead of weakening the authoritative store. A future composite may retain execution/security state in a database and publish selected records elsewhere, but it must define delivery and failure semantics explicitly. No cross-backend transaction or automatic publication is implied here.

## Limits

This is an in-process Rust extension boundary, not a dynamic plugin loader. New built-in backends require implementation, registration and compilation; users would then select them through configuration. Shared record types still live in `bridge-store`, and its compatibility error enum still includes SQLite-specific source variants. Backend implementations do not receive a SQL connection or transaction through the trait. Extracting a separate dependency-light storage API crate can follow if an actual external backend warrants it.
