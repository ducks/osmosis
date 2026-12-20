# ADR 0001: Service-neutral contracts, native execution

Date: 2026-11-30. Status: proposed for implementation; based on Phase 0 research.

## Context

The user wants to riff in ChatGPT and hand context to Codex easily, and ultimately connect other services. A service may support messaging without execution, or artifacts without resumable sessions. We must preserve these differences rather than simulate a universal agent.

## Decisions

1. Register services with stable IDs, adapter kind, owner, and explicit capability records. `list_agents` is the agent-capable view. Do not require a non-agent service to invent a session. Keep opaque native IDs inside adapter mappings.
2. Provide common adapter operations for capabilities, session discovery/read/create/resume, task submission, events, cancellation, and artifact retrieval. Each capability reports supported/unsupported/temporarily unavailable plus relevant constraints. Unsupported operations return a typed error. Adapter-native event details remain namespaced and bounded.
3. Use official Codex app-server stdio initially. Native Codex owns inference, tools, history, and sandbox decisions; bridge owns transport, routing, authorization, task receipts, and artifact access. Do not wrap a raw model API to impersonate Codex.
4. Use explicit versioned context bundles and persistent mailboxes. The original pull-only scope is extended by ADR 0008 for opt-in events and the 2026-12-16 membrane plan for configured project updates (`../membrane.md`). Unconfigured fan-out, recursive delegation, conversation scraping and hidden-prompt transfer remain excluded. Hosted notification support must be verified for the selected transport.
5. Bind to loopback by default. Remote callers require authentication and per-resource authorization. Prefer the documented private tunnel; it does not replace application authorization.
6. Retain native approvals. Add an authenticated local CLI approval workflow; no permission changes through message content. If a native request cannot be represented safely, return a blocked/unsupported outcome rather than approve it.

## Proposed MCP contract

All requests/responses will be Serde types with generated JSON Schema, bounded strings/arrays, validated enums, and versioned envelopes. Authorization uses authenticated identity, never caller-provided sender names. Read tools still require access grants. Pagination cursors are opaque and bound to caller/query.

| Tool | Principal input → output | Class |
| --- | --- | --- |
| `list_agents` | filter/cursor → permitted agent page | Read |
| `get_agent_capabilities` | agent ID → capabilities/constraints/version | Read |
| `list_sessions` | agent/workspace IDs, cursor → authorized session summaries/coverage | Read |
| `get_session` | session ID → metadata and current task reference | Read |
| `create_session` | agent ID, configured workspace ID, idempotency key → bridge/native session mapping | Mutation |
| `delegate_task` | session ID, context bundle, idempotency key, bounded timeout → durable task receipt | Execution |
| `resume_session` | session ID, follow-up bundle, parent task ID, idempotency key → durable task receipt | Execution; resume then submit |
| `get_task_status` | task ID → state/progress/approval-needed/error | Read |
| `get_task_result` | task ID, cursor → terminal summary, artifact refs, changes, completeness | Read |
| `cancel_task` | task ID → cancellation-request receipt | Mutation |
| `send_message` | recipient, lineage, typed payload, idempotency key → stored message receipt | Mutation; never executes |
| `read_messages` | mailbox/cursor → message page/next cursor | Read; no implicit acknowledgement |
| `list_artifacts` | authorized session/task filter, cursor → metadata page | Read |
| `get_artifact` | artifact ID, bounded offset/length → content chunk/digest | Read; no arbitrary paths |

Use structured errors such as `unsupported_operation`, `unauthenticated`, `permission_denied`, `not_found`, `session_busy`, `approval_required`, `adapter_unavailable`, `incompatible_protocol`, `deadline_exceeded`, `idempotency_conflict`, and `outcome_unknown`. Avoid leaking whether an unauthorized ID exists. Include safe diagnostic IDs, not raw credentials or prompts. A nonterminal result request returns state, not an invented final answer.

The message envelope includes `schema_version`, `message_id`, `correlation_id`, authenticated `sender`, `recipient`, nullable `session_id`/`task_id`, `parent_message_id`, `message_type`, UTC timestamp, typed payload, artifact references, and delivery status. Types: task, result, question, decision, review, error, status. Status means stored/available/expired or explicit acknowledged delivery where supported; reading is not proof of human review. Task-type mailbox messages are data, not task submissions.

## Persistence and lifecycle

Use SQLite tables for service registrations, session mappings, tasks, messages, artifacts, grants, audit events, and schema migrations. Store only bridge-owned context/results plus references to native history. Foreign keys and transactions preserve lineage; restrict database and artifact directory permissions. Persist minimal audit metadata separately from sensitive payloads.

Task states: queued → dispatching → running ↔ waiting_for_approval → succeeded/failed/cancelled/timed_out. Add `reconciling` and `outcome_unknown` for crash ambiguity. Persist task and idempotency record atomically before dispatch. Key scope is principal + operation + idempotency key; store a canonical request hash and reject key reuse with different content.

Record native session/turn IDs as soon as acknowledged. A crash between external acceptance and local commit cannot be made atomic by SQLite. Reconcile supported native history/status; never blindly replay an ambiguous prompt. Restart preserves mappings, not in-memory futures. Resumption and cancellation require renewed authorization. A timeout requests native interruption; if termination cannot be confirmed, retain the uncertainty and prevent conflicting execution.

Default to one active task per session and a bounded global concurrency limit. Acquire workspace exclusivity when changes need reliable attribution. Track a pre-task baseline so pre-existing dirty files are not claimed as generated work. Snapshot explicitly approved artifact bytes into bridge-controlled storage with size limits, digests, and grants; do not serve mutable agent-selected paths directly.

## Workspace boundaries

The proposed workspace remains:

```text
crates/bridge-protocol       shared typed wire contracts, no Codex types
crates/bridge-core           adapter contracts, authorization, task lifecycle
crates/bridge-store          SQLite repositories and migrations
crates/bridge-mcp            MCP tools and authenticated transport
crates/bridge-cli            administration, doctor, approval workflow
crates/bridge-adapter-codex  native protocol, mapping, approvals, events
crates/bridge-testkit        deterministic mock adapter and contract fixtures
docs/  examples/  tests/
```

Do not introduce an adapter plugin loader, distributed scheduler, TUI, generic workflow language, or model router for the first pair. Generality comes from optional capabilities and neutral data, not implementing every possible service now.

## Consequences

Some tasks need a local human approval while ChatGPT is inactive. Unsupported services expose fewer operations. ChatGPT needs explicit tool calls to retrieve mail and results. These limitations are visible, auditable, and preferable to silently changing harness behavior.
