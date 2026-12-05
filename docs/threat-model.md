# Initial threat model

Status: design requirements, not implemented controls. See the [feasibility report](feasibility.md).

## Assets and boundaries

Protect source files, local credentials, native histories, context bundles, task execution authority, mailbox identities, artifacts, and audit integrity. Boundaries are ChatGPT/client → authenticated MCP ingress → core authorization → local adapter/native harness → filesystem and external tools. SQLite and artifact storage are separate sensitive assets. Tunnel control-plane credentials and application OAuth credentials serve different purposes.

Trust the configured local operator and explicitly configured native harness. Treat remote tool inputs, agent messages, repository content, native outputs, artifact names, and claimed identities as untrusted. A hostile process with the same OS account can generally tamper with local files; defending against that requires OS isolation beyond SQLite permissions.

| Threat | Required mitigation | Verification |
| --- | --- | --- |
| Remote unauthorized execution | OAuth token validation and principal/workspace execution grants; deny by default | Missing, expired, wrong-audience, wrong-scope, revoked, and cross-user requests |
| Prompt injection / forged approvals | Separate data and authorization; agent credentials cannot approve or re-delegate; authenticated local native-approval response | Mailbox text saying “approved” never changes permissions |
| Filesystem traversal or symlink race | Resolve configured roots; descriptor-relative access with beneath/no-follow enforcement where supported; snapshot regular files; reject special files | `..`, absolute paths, symlink swaps, hard-link concerns, device/FIFO files, inaccessible roots |
| Native read access outside workspace | Verify actual native read/write policy and external tool reach; refuse insufficient isolation or require explicitly configured OS isolation | A real native task cannot read a secret fixture outside authorized roots |
| Excessive native permissions | No arbitrary config/env/command pass-through; retain approval mechanisms; validate policy before create/resume | Full-access configuration or unsupported restrictions blocks execution |
| Confused deputy / ID guessing | Authorize every object and lineage edge; sender comes from credential; no raw native-ID access bypass | Other principal's task/session/artifact/mailbox denied |
| Duplicate execution after retry/crash | Durable idempotency receipt, request hash, bounded queue, uncertain outcome reconciliation | Crash before/after native dispatch and before mapping commit |
| Concurrent mutation | Per-session lock, controlled workspace access, external-session handoff; explicit busy errors | Two clients cannot silently dispatch competing bridge turns |
| Denial of service | Request/artifact limits, queue quotas, pagination, deadlines, concurrency caps, bounded event buffers | Oversized inputs, event floods, hung adapters, slow consumers |
| Secret leakage | No payloads/tokens in Tracing by default; protected state/artifact directories; configurable retention | Capture logs from credential-bearing and sensitive-prompt fixtures |
| Local HTTP attacks | Authentication even on loopback HTTP, Host/Origin validation, no cookie-only implicit authority; no permissive CORS | Malicious browser origin and DNS rebinding cases |
| Artifact exfiltration / SSRF | Artifact IDs scoped to grants; no automatic URL fetch; size/content checks; audited explicit exports | External URL, unauthorized path, stale/replaced artifact rejected |
| Approval replay | Bind to native request/session/turn, one-time response, expiry, authenticated person | Old decision cannot approve a new request |

Workspace allowlisting controls what the bridge routes and serves. It does not automatically restrict what Codex can read or which external MCP tools Codex can call. Preserve native policy, but refuse execution where that policy is incompatible with the bridge's authorization. Report the exact limitation through `doctor`.

The bridge must not expose native `thread/shellCommand`, `command/exec`, `process/spawn`, generic filesystem APIs, configuration editing, or arbitrary shell execution through MCP. It delegates authorized tasks to the harness and handles native approval requests instead.

Audit submission, authorization outcome, native mapping, approval request/decision, cancellation, artifact export, and terminal state using principal, resource IDs, timestamps, policy version, and safe result codes. Local audit rows are not tamper-proof against the OS owner. Store required prompts/results as protected application data, not diagnostic logs; define retention and deletion behavior before release.

Residual risks include erroneous authorized code changes, external tools with permissions broader than the filesystem sandbox, side effects completed before cancellation, user oversharing in context bundles, and changed native configuration between runs. Surface these in task results and validation evidence without claiming transaction rollback or perfect context fidelity.

## Implemented mailbox boundary

The internal mailbox now checks owner/workspace/recipient grants and resource lineage, rechecks referenced artifact grants on retrieval, and assigns the sender from trusted ingress. Messages remain inert data. SQLite transactions enforce retry identity and quotas. `bridge messages list` is local operator administration; its explicit principal is not a credential. Service-bound local mailbox credentials and stdio MCP are now implemented (ADR 0004), with per-operation checks and tested live revocation. Authenticated loopback HTTP ingress is implemented with external OAuth introspection (ADR 0007). Live provider/tunnel validation, retention/deletion and an actual Codex-to-ChatGPT mailbox workflow remain pending. See ADR 0003 and the implementation status for tested scope.

## Local native-review queue

Native previews and option labels are untrusted data. The operator CLI renders them as JSON to escape terminal control characters, accepts only offered choices, and requires request-ID confirmation. It does not accept piped responses or expose a decision MCP tool. Terminal presence is not proof of human identity; same-UID processes with private-state access remain trusted host actors. No native human-attestation capability is advertised.

Requests bind to a task dispatch fence, exact native session/turn, and ephemeral connection. Reconnection and restart recovery fence old responses; cancellation, deadline, completion and grant revocation are rechecked when deciding and consuming. Consumption occurs before native delivery and is never automatically replayed after ambiguity. Native resolution withdraws outstanding requests without implying task completion. A lost transport must trigger runtime fencing/reconciliation. The queue now has an internal native event driver with connection-fenced completion and unknown-outcome persistence. Dispatch is still unavailable; protocol tests do not establish a successful live native approval exchange. See ADR 0005.

## Explicit local-native execution scope

ADR 0006 introduces an operator-only CLI under `local_operator_native_permissions`. Local processes with access to the private state/config are trusted host operators; this is not a remote authentication mechanism. Native sandbox/reviewer/approval settings remain authoritative. Workspace pinning governs bridge routing and export, not every read or external tool performed by Codex. The stronger native-read isolation requirement above continues to apply before enabling remote delegation and is not claimed satisfied by this local scope.

The worker takes an OS lock on its state database through recovery and execution, selects only the requested owner/task, validates session/workspace identity, and never automatically replays ambiguous work. Independent databases and external native clients are not covered by this lock. Only bridge-created sessions are supported. Local start retries cannot enqueue an unrelated task under an existing session ID. Reconciliation requires exact recorded turn identity and native terminal evidence; absent evidence keeps the reservation. No MCP tool or mailbox message can issue local execution grants or invoke this CLI through the bridge server.

## Local artifact publication

The operator must grant artifact access separately from execution and choose an explicit relative path. Only successful task results can receive post-task snapshot references, committed atomically with captured bytes. This association does not prove generation or changed-file provenance. Identical retries are deduplicated after current authorization and source checks; different content retains a separate immutable version. Snapshot quotas also bound empty-file accumulation.

CLI download checks access on every bounded chunk, verifies the final digest, and writes a private temporary file before no-clobber publication. Existing output files/symlinks are not overwritten. Failure removes temporary output. Revocation cannot revoke bytes already retrieved legitimately. No artifact CLI command is exposed to MCP or triggered by agent message content.


Opt-in MCP Events introduce outbound callback requests and persisted signing secrets (ADR 0008). Exact operator-controlled host allowlists, public-address validation with DNS pinning, HTTPS, no redirects/proxies, signed challenge verification, expiry, local grant rechecks and bounded leases/retries protect this boundary. Callbacks carry IDs only. OAuth token revocation is not a background subscription revocation signal; unsubscribe or revoke the mailbox grant/credential to stop delivery. An already transmitted callback cannot be recalled. Event bodies are untrusted data, and automatic replies need workflow-level loop limits. Live ChatGPT event handling remains unverified.
