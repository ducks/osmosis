# ADR 0012: Durable project task-result publication

Status: implemented locally, 2026-12-18. Live native-to-hosted notification validation remains pending.

## Decision

Add an operator-only project subscription mapping owner/workspace/source service to a destination mailbox. This is persistent routing, separate from the expiring HTTP callback subscriptions in ADR 0008. It grants no new authority and is not configurable through agent messages or MCP.

The shared terminal-task audit path inserts bounded completion snapshots into an outbox in the same transaction as the task result. This covers native completion, review-driver completion, reconciliation, queued cancellation/expiry and rejected dispatch. Uncertain outcomes are excluded. Routing is opt-in; no route means no outbox record. An active route observes tasks completing after registration, including already-running tasks.

SQLite is both the task store and authoritative mailbox, so a publisher can insert a message and record its receipt atomically. Extract the existing message insertion into a transaction-aware internal helper and reuse its authorization, lineage, artifact, quota and idempotency rules. Avoid a separate claim/acknowledgment protocol for this local boundary. Network event delivery remains a later, independent operation.

Each publication holds a write transaction. A savepoint contains mailbox insertion; rejection rolls it back before saving a bounded retry or stopped status. A database error rolls back everything. Stable update keys, a unique route/task constraint and serialized publication prevent duplicate logical messages. A unique active destination constraint prevents two route IDs from duplicating a source/destination pair.

Configuration and disable race safely with completion/publication through the same transaction boundary. Disable cancels pending publication; it cannot recall already committed messages. Exact configuration retries never reactivate a disabled route or backfill historical results. Routing/settings changes require a new subscription ID.

## Operation

Local task commands perform a bounded publication pass after execution, cancellation or reconciliation. A separate `updates run --watch` worker handles remaining backlog and retries without running models or taking native runtime ownership. Quota and batch limits are externally configured. No daemon or live routing is installed automatically.

Generated results are explicitly bridge/owner-authored, with task/session lineage. Native task prompts and raw history are excluded. Result text is bounded at a UTF-8 boundary. Artifact references reflect the completion snapshot; later captures require a separate explicit workflow. Publication checks source read access and destination read/message access; artifact references retain their existing additional grant checks.

Failures cannot undo a committed task result. Stopped updates and retry state are inspectable without result bodies. Database inability to commit the terminal task/outbox transaction fails that transaction rather than manufacturing success. Pending/delivered records currently have no automatic retention policy, consistent with existing mailbox retention limits.

## Backend contract and limits

Four new storage operations expose configure, disable, status and atomic publication. A separate explicit `add_mailbox_recipient` operation provisions a new destination with read/message grants in an existing owner workspace; it never overwrites registration or restores revoked grants. The CLI exposes that action as `updates provision-recipient`. Unsupported backends reject them through the existing capability boundary. A backend advertising this feature must also integrate terminal transition capture atomically; implementing only the four methods without hooks is insufficient. This increment supplies SQLite only.

This is task-result publication, not generalized context synchronization, a workflow language, remote execution ingress or a verified ChatGPT notification path. The existing connection metadata's automatic-project-update flag does not attest to configured local routing or a running publisher. Use `updates status` for route state. Future credential-scoped routing discovery should distinguish local publication, transport notification and consumer processing.

See `examples/project-updates.md` for operator commands and `crates/bridge-store/tests/project_updates.rs` for failure-boundary tests.
