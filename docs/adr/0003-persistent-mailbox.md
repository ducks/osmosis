# ADR 0003: Workspace-scoped persistent mailbox

Status: accepted for the internal persistence layer; remote ingress remains pending.

## Decision

Store messages and their submission audit events in the same SQLite transaction. Assign identity, sender principal, timestamp and availability inside the trusted bridge boundary. Accept no caller-supplied sender or delivery status. The current principal represents the local owner; it does not prove which service process authored a message. Service-bound credentials and narrower sender scopes are required before exposing this API to agents.

Every send/read request names an explicit workspace and recipient service, even if no native session exists. Both must belong to the principal and have read/message grants. This supports non-agent services without inventing native sessions. Same-owner services can exchange messages only within their granted workspaces; cross-owner sharing is not implemented.

Native session and task references must resolve to the same authorized workspace. A task reference requires its actual session ID. Replies require an existing same-workspace parent and matching correlation/session IDs; a later task in the same session can continue that lineage. Parent recipient grants are checked before the parent can be referenced. Artifact IDs in both the envelope and task context require grants on their source session and recipient workspace. Retrieval checks those grants again. A page containing a now-inaccessible reference fails closed; the reader is not silently told that the message never existed.

Message content stays untrusted. A `task` message does not enqueue work. A `decision` message does not approve commands or alter permissions. No path from mailbox insertion calls a worker, adapter or permission setter.

## Delivery and limits

The mailbox is pull-only. `available` means persisted and retrievable; it does not mean read by a model, acknowledged by ChatGPT, or used to wake a conversation. Reads are non-consuming. Pagination uses monotonically assigned insertion sequence, not wall-clock timestamps. Cursors are sequence offsets scoped by the authorized query, not capabilities. Each page is a consistent database read; separate pages do not promise a frozen snapshot.

Idempotency keys are scoped to the owner and message operation. Reusing a key with different workspace, recipient, content or references conflicts. Retries renew grants and return the original receipt without inserting another audit row.

The request body is bounded to 64 KiB, stored envelopes to 66 KiB, and reads to 100 messages. `MailboxLimits` supplies an operator-configured count limit per owner/workspace/recipient, default 1,000 and supported range 1–100,000. Writers must use consistent configuration. Quota checks and insertion share an immediate transaction. Full mailboxes reject new messages; existing receipts are retained. Automatic expiry, retention, deletion and compaction are not implemented. These are release requirements, not reasons to silently drop messages.

## Local inspection

`bridge messages list` opens an existing private state database and applies the normal store authorization checks. Its principal flag selects the trusted local operator's scope; it is not an authentication mechanism. This command must not be repurposed as an agent-facing identity assertion. Database opening can apply migrations. The command prints requested message data to stdout and fixed errors to stderr; it does not log payloads through Tracing.

Tests exercise real SQLite persistence and the CLI, including races and revocation. They do not establish a native Codex-to-ChatGPT workflow or remote authentication.
