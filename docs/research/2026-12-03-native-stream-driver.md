# Native request and turn-stream driver

## Implemented boundary

`NativeProcess::drive_acknowledged_turn` transfers an initialized app-server connection to the bounded stream driver in `bridge-adapter-codex::worker`. It requires an existing bridge dispatch, mapped native session and acknowledged native turn. This is an internal Rust runtime API, not a CLI command or MCP tool. Creating/resuming a native session, submitting its turn, and verifying effective permissions remain prerequisites that the current application does not implement.

The driver connects native approval requests to SQLite and local operator responses back to the same connection. It does not infer approval from mailbox messages, change native policy, claim human attestation or start additional turns. Typed worker limits configure polling, response-write timeout, interruption grace period and total event count.

Supported requests are command/file-change approvals and bounded blocking multiple-choice user-input forms. File-change review additionally requires native `item/started` evidence with paths, change kinds and diffs. That evidence accompanies the complete native request in the review preview. Missing evidence causes native cancellation and turn interruption rather than a blind approval option. Unsupported requests receive the existing native denial/error response and trigger interruption.

`serverRequest/resolved` withdraws requests. Responses are consumed before sending; duplicate callbacks and reconnects cannot automatically replay decisions. A replacement connection fences both responses and finalization/lost-connection persistence, preventing the old stream from overwriting its successor.

The JSONL reader retains partial frames across timer polling. Frame size, buffered patch evidence, collected assistant text, review count and total event count are bounded. Polling checks cancellation/deadline even while receiving events. Raw native errors and event payloads do not enter logs.

## Completion and interruption

An interruption RPC receipt is not terminal evidence. The driver waits for the matching `turn/completed` event; otherwise it records `outcome_unknown` after the grace period. EOF, malformed/foreign events, event floods and uncertain response delivery also leave the session reserved with an unknown outcome.

Matching terminal evidence persists results. Final-answer text is retained in event order; when phase metadata is absent, the last unclassified assistant message is the compatibility fallback. Raw native failure text is withheld. Artifact snapshots and filesystem diff collection remain unimplemented here: reported changes are explicitly incomplete.

Dropping the driver future is not graceful cancellation. The eventual runtime must keep it alive, request durable cancellation, and own startup recovery exclusively after process death. Precondition failures before binding do not consume events; the owning runtime remains responsible for reconciliation. This increment does not add a dispatch daemon or cross-process runtime lock.

## Verification

Nine tests use a scripted native peer over Tokio duplex byte streams and real SQLite. They cover fragmented requests across polling ticks, exact decision delivery, persistent output, native withdrawal, cancellation with/without terminal confirmation, missing/present proposed-diff evidence, user-input responses, legacy model output, disconnect, wrong-turn events, event floods and replacement-connection fencing.

These are protocol integration tests, not a real Codex model run. No real native approval was answered and no native policy was changed. The last actual model evidence remains the partial mailbox trial: Codex read context, then native `never` policy rejected the write.

## Remaining execution blocker

Reviewed 0.173.0 `ThreadStartResponse` and `ThreadResumeResponse` schemas expose legacy `sandbox` and `activePermissionProfile` provenance. `SandboxPolicy` provides read-only/workspace-write/full-access/external-sandbox variants but no resolved restricted-read grant list. The profile provides ID/inheritance, not effective grants. This does not establish the native read/external-tool boundaries required by the existing threat model.

`policy::assess_config` therefore still refuses execution. This increment is not an enabled native delegation worker, a successful native mailbox reply or Codex-to-Codex end-to-end interoperability. Dispatch needs verifiable isolation and exclusive runtime ownership, followed by a real run establishing the custom-MCP approval callback path.

Protocol evidence: local generated 0.173.0 schemas for item/turn events, `TurnInterruptParams`, `ServerRequestResolvedNotification`, and thread start/resume responses. Official reference: https://learn.chatgpt.com/docs/app-server#approvals
