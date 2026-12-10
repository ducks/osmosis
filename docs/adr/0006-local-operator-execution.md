# ADR 0006: Local operator execution with native permissions

Status: accepted for the local CLI. Remote execution remains disabled.

## Decision and trust boundary

Provide `bridge local` as a trusted host-operator entry point. Its configuration explicitly selects `execution_scope: local_operator_native_permissions`. The operator can already launch Codex directly; this path adds durable task receipts, workspace/session routing, native review transport and restart handling without claiming stronger confinement than Codex itself supplies.

This scope is not accepted through MCP, service credentials, mailbox messages or the common adapter execution surface. The remote policy assessment remains fail-closed. The configured local workspace is pinned by path/device/inode and read/execute grants, but it is not represented as a sandbox around all native reads or external tools. This is a deliberate distinction from the stronger remote isolation requirement in the threat model, not evidence that that requirement is solved.

Only configured bridge-owned sessions can be executed. Native thread methods receive cwd or the mapped thread ID; turn submission sends the user context bundle as text. No model, system/developer instruction, tool, native permission, reviewer or approval overrides are accepted. Unknown/full-access sandbox variants fail closed. Known native user/automatic reviewers and approval policies retain their own behavior. We do not advertise human-attestation capabilities.

## Lifecycle

`local start` keeps thread creation and its first turn on one app-server connection. A real 0.173.0 trial showed that closing an empty thread leaves no rollout to resume. The native session mapping and task receipt commit before the first prompt, and receipts are flushed before native execution. Exact retries return the current receipt; they never automatically execute again. Creation/dispatch ambiguity remains visible rather than claiming exactly-once native effects.

Subsequent `submit` and `run` calls are separate: enqueue is durable and asynchronous, then an operator chooses a task to execute. Native resume returns identity/cwd/status/permissions for validation. A pre-resume `thread/read` is not required because this build can reject an unloaded thread. Active/unknown native status is rejected before prompting. There is no external live-session import or terminal takeover.

An OS file lock on the private SQLite database excludes competing bridge runtimes across processes. Hold it through recovery, native startup, execution and shutdown. SQLite's own locking remains independent. The file must be regular, singly linked and opened without following symlinks. Do not unlink/replace state while running. Other state databases and unrelated native clients are outside this lock.

Startup fences interrupted bridge dispatches into reconciliation. Queued work can be selected only by exact owner/task. Cancellation, expiry and workspace authorization are rechecked. Ambiguous submission or a lost native stream retains the session reservation. `local reconcile` uses only the exact stored native turn ID and bounded `thread/turns/list` terminal evidence; missing evidence never releases the task or causes a retry.

## Event delivery and limits

Events received before the turn-start RPC response are bounded and retained until durable turn acknowledgement, then handed to the driver. A resumed thread can emit non-task metadata for prior turns; these notifications are ignored and bounded, not mistaken for current completion. Actual task events and review requests still require matching native identities.

Native status/results are persisted through the existing connection-fenced driver. Artifact extraction and authoritative changed-file reporting remain pending, so results declare changes incomplete. Operator CLI output may contain requested summaries; tracing still excludes prompts, credentials and raw native errors. Python 3 is used only by the inert subprocess test fixture, not the bridge runtime.

## Evidence

The scripted-process test covers native request shapes, early event delivery, restart/follow-up, retry identity, workspace rejection and cross-process runtime exclusion. Native contract tests cover active-session rejection and exact-turn reconciliation. A real two-turn verification succeeded across separate bridge/app-server processes; see the [trial report](../research/2026-12-04-local-native-runtime.md).
