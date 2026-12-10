# ADR 0005: Native request review bound to a live connection

Status: accepted for storage, codecs and local operator CLI. An internal native stream driver now uses the queue; native dispatch and real approval delivery remain unverified.

## Boundary

Codex's `never` policy rejects actions without issuing an approval callback. A bridge review queue cannot override that policy. The queue accepts only requests actually emitted by a native harness. Agent messages, context bundles and model-written descriptions never become permissions. No MCP tool can submit review decisions.

The initial Codex codecs cover command/file-change one-time decisions and blocking, bounded multiple-choice `item/tool/requestUserInput` forms. Session-wide acceptance, policy amendments, secrets, free-form input and automatic resolution timers are unsupported. MCP elicitation is not interpreted as approval. Native request IDs retain their JSON string/number distinction.

The official app-server documentation describes app-tool approval through user-input requests. This is not evidence that the local custom MCP write from our CLI trial will use the same callback. That path still requires a real app-server trial. Reference: https://learn.chatgpt.com/docs/app-server#approvals

## Durable state and fencing

Migration 0006 stores the original native preview, offered choices, task, connection and request identity. The adapter-neutral protocol does not encode Codex method names as core operations. Requests are bounded to 64 KiB and 100 per task, including previous connections. Identical request repeats are idempotent; changed content under the same connection/request ID is rejected.

A trusted worker binds a fresh opaque review connection after native turn acknowledgement. Requests must match the mapped native session and acknowledged turn. Binding a replacement connection invalidates previous requests. Neither connection handles nor dispatch tokens are serialized to CLI/MCP clients.

Decisions and consumption recheck execution grants, task state, cancellation, deadline and the connection's dispatch fence in SQLite transactions. Local inspection additionally requires read permission. Invalidation is computed on inspection when a task has been cancelled, completed, recovered, timed out or lost its grant; historical payloads remain available to authorized readers. Startup recovery must still be called by an exclusively owned runtime before it accepts work. Opening a read-only inspector is not recovery.

Responses transition from decided to consumed before a transport write. Consumed means reserved for one delivery attempt, not confirmed received or executed. An ambiguous write is never automatically replayed. Native `serverRequest/resolved` withdraws the request even if no operator has responded. Neither a decision nor that notification proves task completion or resumption; the worker needs separate native evidence to change task state. Lost transport requires task fencing/reconciliation, not continuing with the old handle.

## Local review

`bridge approvals list --state PATH --principal OWNER --task TASK` returns bounded history and effective status. `bridge approvals respond` takes those arguments plus `--id REQUEST`. It displays the complete stored payload as JSON, offers only native choices, and requires typing the request ID before committing. There is no noninteractive accept flag. Terminal control characters in untrusted text are JSON-escaped.

The terminal requirement prevents accidental piped acceptance; it does not attest that a person is present. Same-UID local processes with state access are inside the operator trust boundary. We do not advertise Codex's experimental `requiredHumanApproval` capability based on this CLI. A live worker must supply an appropriate review path before any such claim.

Audit events record request/decision lifecycle through their task without prompt, response or credential contents. Sensitive previews and answers stay in the private state database. They are deliberately displayed only to the local reviewer.

## Verification and remaining work

Contract tests cover exact native answer encoding and unsupported forms. Store tests cover ownership, native identity, changed request replay, one-time consumption, native withdrawal, reconnection, startup recovery, cancellation, deadline, completion and revoked execution grants. CLI tests reject noninteractive responses. Migration upgrade/rollback includes 0006.

The subsequent stream-driver increment connects native callbacks and terminal persistence through an internal Rust API. No executing dispatch worker is enabled. It does not unblock the `never` CLI trial or establish Codex-to-Codex, ChatGPT-to-Codex, or native write success. See the [stream-driver evidence](../research/2026-12-03-native-stream-driver.md) for tests and remaining runtime/isolation prerequisites.
