# Implementation status

Branch: `feat/bridge-foundation`. Documentation/spec baseline: `1076912` on `main`.

## First increment

- Seven-crate Cargo workspace with pinned dependencies, Makefile and CI checks.
- Typed service, session, task, message, context and artifact contracts; caller inputs reject unknown fields. Runtime validation covers context/message size, pagination, task deadlines, idempotency-key shape and artifact byte ranges.
- Harness-independent adapter operations with explicit unsupported defaults. Support and ownership are separate checks.
- Deterministic discovery and service-only fixtures; neither runs models.
- SQLite migration for owner-scoped service registrations and native session mappings. Reopen tests preserve identity and reject cross-owner access and conflicting mappings.
- Fourteen planned MCP descriptors generated from Rust types, with input/output schemas and read/write hints. They are a design-time catalog, not live handlers.
- `bridge schema` and a partial `bridge doctor`. The real executable probe reported `codex-cli 0.169.1`; doctor correctly returned `ready: false` and exit code 1 because execution/auth/connectivity are not implemented.

## Verification

Passed with Rust/Cargo 1.94.1:

```sh
cargo check --workspace --locked --offline
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo build --workspace --release --locked --offline
```

Thirteen integration/contract tests passed. This is development evidence, not the real MVP acceptance run. CI configuration is checked in but has not run on a hosted runner.

The Nix lock uses the existing pinned nixpkgs revision `6510408d147d8c5e6d76043e899e9251756f6a75` from the local `nixos-mcp` development repository. An offline shell attempt began building uncached dependencies and was stopped. A subsequent evaluation attempt was blocked by permission to connect to the Nix daemon socket. Full Nix shell startup remains unverified in this environment.

## Durable task increment

Implemented after the foundation commit:

- Atomic task receipt and audit insertion with an idempotency key scoped to principal and operation. Canonical request hashing rejects reuse with changed content; retries preserve the original deadline and receipt.
- SQLite-enforced session reservation plus transactional queue/concurrency limits. Default limits are 100 queued tasks, two active dispatches and one unresolved task per session.
- Durable dispatch claims and opaque worker tokens. Native acknowledgements record the turn ID; completion must match that ID and the current worker token.
- Approval-wait tracking, cancellation intent and deadlines that include queue/approval time. Unstarted expired work becomes timed out. Active work remains unresolved until native termination evidence arrives; requesting cancellation does not manufacture that evidence.
- Explicit startup recovery fences old worker tokens and marks in-flight work for reconciliation. It never requeues an uncertain prompt. Terminal results can be reconciled against an already recorded native turn ID; missing turn identity stays unresolved.
- Owner-scoped task/result inspection and bounded task audit pagination. Audit fields contain fixed event names, resource identities, state and timestamps, not submitted prompts or native output.
- Migration upgrade/rollback and controlled-clock tests, including concurrent submissions/claims, cancellation/completion races and crashes simulated at persistence boundaries.

All 25 tests, formatting, strict Clippy and the release build passed for this increment. The tests use native-event fixtures and database reopen operations, not a real executing Codex process. The queue APIs are persistence primitives, not a running scheduler. The trusted local runtime must acquire exclusive ownership before startup recovery and use one consistent limits configuration. Ownership checks in the store do not replace the pending workspace/execution authorization layer.

Recovery cannot correlate an unacknowledged native turn by guessing from prompt text or timestamps. That case stays reserved pending a future explicit operator-resolution flow. Known native turn results can be recorded through the trusted reconciliation API; this is not an agent-accessible approval or execution tool.

## Workspace authorization and artifact increment

- Explicit persisted owner/service/workspace grants separate read, execute, message and artifact operations. Registration grants nothing; old sessions do not acquire grants through migration.
- Session mapping, submission, dispatch and artifact references check authorization. Task/session reads respect read revocation. Active execution revocation records cancellation intent; it does not claim the native process has stopped.
- Linux artifact source reads are anchored to directory descriptors with `openat2`. Traversal, symlinks, mount crossing, hard links, nonregular files, changed roots and oversized sources are rejected. Other platforms have no unsafe fallback.
- Artifact bytes and metadata are stored atomically in SQLite, with 10 MiB/file and 100 MiB/task limits, bounded ID-based retrieval, integrity checks and audit events. Source modifications and bridge restarts do not alter snapshots.
- Unix state directories must be private; database symlinks and hard links are rejected before opening. Operator-owned configuration and filesystem ancestors remain trusted.

All 36 tests, formatting, strict Clippy and the release build passed for this increment. See ADR 0002 for the storage decision. Native sandbox isolation remains unverified, and no permission grant enables the currently unsupported Codex execution adapter. Message grants are defined but mailbox persistence/operations are still pending.

## Next implementation work

1. Finish contract validation at ingress, including lineage/resource grants and schema-level constraints.
2. Implement native policy verification and human approval handling before enabling Codex execution.
3. Connect a bounded worker to the durable queue and the native app-server client, including exclusive runtime ownership, interruption and live reconciliation checks.
4. Add mailbox persistence/credentials, authenticated MCP handlers and ChatGPT connectivity.
5. Complete CLI administration and the real end-to-end acceptance run described in ARF.

The ARF documents remain planning drafts; none of the original eight MVP acceptance criteria is claimed complete. There is no listener, native-executing task worker, mailbox persistence, OAuth implementation or native turn execution in these increments.
