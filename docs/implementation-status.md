# Implementation status

## Current summary (2026-12-18)

Reviewed branch: `feat/storage-capability-ingress`, commit `7388ac0`. Formatting, strict Clippy and workspace tests passed during this review.

Hosted ChatGPT mailbox reads and replies through the personal stdio tunnel are now verified. The reply was retrieved through the local operator CLI with matching service attribution and parent/correlation lineage. See [evidence](research/2026-12-16-chatgpt-mailbox-roundtrip.md).

The product direction is a project membrane that keeps selected context current. Credential-scoped connection discovery and opt-in durable task-completion publication are now implemented locally; see [scope and sequence](membrane.md) and `.arf/specs/project-updates.arf`. This does not require enabling remote execution. Live ChatGPT event callbacks, general context synchronization and MCP task execution remain unverified or unimplemented.

The sections below are historical increment reports; their counts and pending integration claims describe their respective checkpoints. Foundation baseline: `1076912`.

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

All 36 tests, formatting, strict Clippy and the release build passed for this increment. See ADR 0002 for the storage decision. Native sandbox isolation remains unverified, and no permission grant enables the currently unsupported Codex execution adapter. Mailbox operations were still pending at this increment; see the mailbox increment below.

## Read-only Codex client increment

- A bounded stdio app-server client implements initialization, scoped thread discovery, metadata inspection without turns, and reduced policy diagnostics. No public raw RPC or turn-start API is exposed.
- Exact CLI version gating currently permits `codex-cli 0.173.0`. Schema inspection began against 0.169.1; the local CLI updated during development, and the gate rejected it until its generated schema was reviewed.
- Thread listing uses the explicit workspace, current account, indexed metadata only, and CLI/VS Code/exec/app-server source filters. Results from other workspaces are rejected; native history, previews and raw config are not returned.
- One MiB frames, bounded notifications and request deadlines constrain the connection. Timeout, transport failure and dropped requests invalidate it; uncertain requests are never replayed.
- Unexpected native requests during inspection receive cancellation/denial or an unsupported-method error. Approval codecs preserve the native request and distinguish numeric/string IDs, but only encode offered one-off accept/decline/cancel choices. These codecs are not a permission grant, durable approval queue or human interface.
- `bridge doctor --native --workspace PATH` opts into read-only native diagnostics. It never changes approval policy or declares execution readiness.

All 45 tests, formatting, strict Clippy and the release build passed for this increment. Eight new native contract tests use synthetic duplex peers built from the inspected protocol; they are not captured real execution traces. A ninth test checks the explicit-workspace CLI requirement.

The actual 0.173.0 app-server probe failed before initialization with a disconnected/startup error. Stderr is withheld to avoid exposing credentials or configuration. The earlier Phase 0 startup reported a read-only Codex state directory; this attempt does not independently establish the same cause. Native runtime compatibility and the real end-to-end workflow remain unverified. See [protocol validation](research/2026-12-02-native-client.md).

## Persistent mailbox increment

- Migration 0004 stores bounded messages, idempotency hashes and payload-free submission audit events atomically. Identical retries return the original ID/timestamp, including after restart; changed content conflicts.
- Message envelopes and send/read requests now require `workspace_id`. This is a development-time contract change; regenerate clients from `bridge schema`. Sender identity comes from the trusted ingress principal, never from message content.
- Workspace/recipient read and message grants are checked on send, retry and retrieval. Session/task references must exist, belong to the owner and match the workspace/session. Parent messages preserve correlation and session lineage. Artifact references, including those inside context bundles, require source and recipient artifact grants, checked again on retrieval.
- Pull-only keyset pagination uses insertion order and does not consume messages. `available` means retrievable, not acknowledged by ChatGPT. Task and decision payloads cannot invoke adapters or change permissions.
- Operator-configurable mailbox quota defaults to 1,000 messages per owner/workspace/recipient. Writes serialize quota checks with insertion; full mailboxes reject new content without eviction. Idempotent retries still succeed. All writers must use one consistent runtime quota configuration.
- `bridge messages list` inspects existing local state with explicit principal/workspace/recipient scopes. It is an operator administration command, not a credential interface. Sending and provisioning remain internal APIs.

Seven mailbox integration tests and one CLI integration test cover restart recovery, concurrent retries, quota races/configuration, grant revocation, lineage, artifact grants, and inert decision/task payloads. The CLI test reads a real SQLite database. All 53 workspace tests, formatting, strict Clippy and release compilation passed. Migration upgrade/rollback tests include the new migration. No native Codex or ChatGPT mailbox round trip is claimed.

## Local credential-scoped MCP increment

- Migration 0005 stores credential scope/digests and issuance/revocation audit events. Scope binds owner, source service, workspace, one outgoing recipient, inbox-read permission and expiry. Plaintext tokens are never stored in SQLite.
- Authenticated mailbox operations check credentials and grants inside their database transaction. Rotation preserves source-service retry identity. Service attribution is assigned to the new optional `sender_service` envelope field; existing/operator messages retain no service attribution.
- `bridge credentials issue/revoke` provide local operator administration. Issuance writes a new private secret file, not a secret on stdout. `bridge serve --stdio --config FILE` launches the local MCP mailbox with externally configured state, credential file and quota.
- The running server advertises only permitted mailbox tools, returns typed structured results, and rejects execution tools. It uses the actual rmcp codec/transport with bounded frames, initialization/call deadlines and a per-connection concurrent-handler bound.
- Credential revocation affects later transactions on an existing connection. Expiry, source/destination grants and object lineage are not cached as lasting authority. Dependency logs are suppressed in the CLI because the SDK's debug logging can contain raw frames.

Four credential integration tests, a real two-client SDK exchange, and a real CLI subprocess/OS-pipe MCP exchange cover the new boundary. Tests include live revocation, role restrictions, rotation/restart, private token files, malformed/oversized frames and trace-log redaction. All 59 workspace tests, formatting, strict Clippy and release compilation passed. The migration upgrade/rollback test includes migration 0005.

The stdio subprocess exchange is real MCP and SQLite, not a model execution fixture. It does not claim native Codex execution, a ChatGPT tool invocation, or the original end-to-end MVP. State/service/workspace provisioning remained an internal API prerequisite at this increment; the next increment below adds the CLI flow. See ADR 0004.

## Fresh setup and reproducible demonstration increment

- `bridge init --config FILE` creates a new workspace, up to 32 named service registrations and read/message grants in one SQLite transaction. Existing identities/roots conflict rather than being overwritten; no execute/artifact grants are created. Missing state directories are private, and existing public directories are rejected without changing permissions.
- Setup is externally configured and paths resolve relative to the configuration file. Invalid, duplicate or oversized service definitions fail validation. A conflict midway through registration rolls back services, workspace, grants and permission audit entries.
- `bridge doctor --config FILE` checks private files, credential scope/expiry/revocation, grants, quota and actual MCP subprocess initialization/tool discovery. It has a 15-second overall deadline. Successful readiness is explicitly scoped to `local_mailbox`; native execution and remote ChatGPT remain false.
- The standalone `mailbox_roundtrip` example provisions everything through CLI commands and uses real SDK clients over process pipes. It demonstrated message persistence after sender shutdown, source attribution, and revocation on an open reader connection. Both demo credentials are revoked on success. Names, text, lifetime and quota are external configuration.

All 62 tests, formatting, strict Clippy and the release build passed. The standalone demonstration also passed outside the test harness. See [recorded run](research/2026-12-03-local-mailbox-demo.md). No native model or ChatGPT was invoked.

## Native inspection follow-up

After the setup increment, the bounded native probe was retried against Codex 0.173.0. Restricted execution again failed before initialization. With explicit tool approval outside the read-only state-directory restriction, the same bridge client successfully initialized the actual app-server, inspected configuration and listed scoped sessions. No matching indexed sessions were returned for `/home/urho/dev/osmosis`, so native thread reads/resumption remain untested.

This validates real native read-only connectivity. It does not validate login, effective permissions or execution. The policy assessment still refuses execution; profile-list and configuration-requirement schema inspection did not reveal a resolved filesystem permission set. See [native probe evidence](research/2026-12-03-native-probe.md).

## Native Codex mailbox trial increment

- The standalone demo accepts explicit `--codex`/`--workspace` flags. The default still uses only SDK clients. The native mode preserves Codex's model, configuration, sandbox and approval settings while adding the Osmosis MCP server for that invocation.
- Native CLI JSON events are captured with output/time limits and reduced to evidence. A successful exchange requires completed native read/send calls, no other reported native actions, and a persisted reply carrying the context-only marker, source identity and parent/correlation lineage.
- A real Codex 0.173.0 turn successfully called `read_messages`. Its attempted reply included the received marker and correct lineage, but native policy rejected `send_message`: the write required approval while this noninteractive invocation used policy `never`. Codex stopped without fallback commands. SQLite retained only the original context message; both demo credentials were revoked.
- A sanitized recorded-event fixture and tests ensure this partial success is not presented as a completed exchange. The runner reports approval blocking explicitly and does not modify policy or retry a native turn automatically.

All 65 workspace tests, formatting, strict Clippy and release compilation passed. The SDK-only demo was also rerun. This is now real context delivery to a native Codex model, but native reply approval, execution delegation and ChatGPT integration remain incomplete. See [trial evidence](research/2026-12-03-native-mailbox-trial.md).

## Native review queue increment

- Migration 0006 adds a durable, bounded review queue bound to the task's dispatch fence, acknowledged native turn and live connection. Reconnection invalidates old requests; cancellation, expiry, revocation, completion and recovery prevent later responses.
- Native command/file decisions remain one-time only. The Codex codec now also supports exact multiple-choice user-input responses, rejecting secret, free-form and automatically resolving forms.
- Local `bridge approvals list/respond` commands expose review history and interactive operator decisions. No MCP approval tool, native policy override, or human-attestation capability is introduced. Responses are consumed once before transport delivery and cannot be automatically replayed.
- These primitives are tested independently. A live native worker/callback dispatcher remains missing, so this does not unblock the native mailbox trial or demonstrate a successful native write. See [ADR 0005](adr/0005-native-review-queue.md).

Validation: 70 tests passed across the workspace suite and final CLI test rerun; formatting, strict Clippy and release compilation passed. No new live native exchange was attempted in this increment.

## Native request and terminal-stream driver increment

- The internal app-server process API transfers an initialized connection to a bounded driver for an already mapped and acknowledged turn. Native requests enter the review queue, local decisions are consumed once and returned on that connection, and native resolution withdraws requests.
- File-change approvals require native proposed-diff evidence. Connection identity fences completion and lost-connection persistence, preventing a replaced stream from overwriting its successor.
- Cancellation sends `turn/interrupt` and waits for matching terminal evidence. A receipt alone does not release the session. Lost/malformed streams, event floods and unconfirmed interruption preserve an unknown outcome.
- Nine scripted-stream/SQLite tests exercise this path. No live model approval exchange was attempted. Native dispatch remains blocked by unverified isolation and missing exclusive runtime ownership; the CLI mailbox demo remains unchanged.

Validation: all 79 workspace tests passed, along with formatting, strict Clippy and release compilation. See [stream-driver evidence](research/2026-12-03-native-stream-driver.md). This implements request/event processing, not the real end-to-end acceptance run.

## Local operator runtime increment

- `bridge local init/start/submit/run/inspect/cancel/reconcile` connects native lifecycle and the stream driver to persistent tasks. The explicit local-native permission scope preserves native settings; remote adapter execution remains disabled.
- Exclusive OS locking protects one runtime per state database. Workspace identity and service/session grants are checked before dispatch. Exact retries return prior receipts, and startup fences interrupted work without replaying it.
- Creation and the first turn stay on one connection: the installed Codex build did not persist an empty thread before process exit. Early native events survive the turn-start response/SQLite acknowledgement boundary. Prior-turn metadata notifications after resume are not mistaken for task evidence.
- A real two-turn native test succeeded across separate bridge/app-server processes. The second prompt omitted the token and Codex recovered it from native session history; a third process retrieved the persisted result. An earlier uncertain trial remains reserved because reconciliation found no terminal evidence.
- All 83 workspace tests, strict Clippy, formatting and release compilation passed. Python 3 is included in the Nix development shell for the inert CLI process fixture; Nix shell realization remains unverified.

See [ADR 0006](adr/0006-local-operator-execution.md), [usage](../examples/local-native-tasks.md), and [native trial evidence](research/2026-12-04-local-native-runtime.md). This is real local delegation and continuity, not the full ChatGPT/MCP acceptance run.

## Explicit local artifact increment

- `bridge artifacts set-permission/capture/list/get` exposes separate local export grants and immutable retrieval. Successful-task capture atomically attaches the snapshot ID to the result, preserving the existing summary and incomplete-change flag.
- Identical task/path/content retries reuse one ID; changed content retains a new version. Both byte and snapshot-count quotas are enforced. Downloads verify chunk bounds and final digest and publish a private file without overwriting existing output.
- Store and full CLI tests cover denied grants, success-only attachment, immutable versions, multi-chunk binary downloads, traversal/symlink protection, no overwrite and revocation. A real CLI run attached and downloaded a README snapshot associated with an existing successful native task, then revoked the temporary grant. It did not label the file as generated by that task.

Validation: 84 workspace tests passed, with the local CLI test rerun after adding destination-symlink coverage. Formatting, strict Clippy and release compilation passed. See [usage](../examples/local-artifacts.md) and [evidence](research/2026-12-04-local-artifact-retrieval.md). Automatic native artifact discovery/changed-file attribution and remote handlers remain pending.

## Earlier execution roadmap (before the membrane direction)

The current priority is the project-update slice above. The following execution work remains relevant after that slice.

1. Finish contract validation at ingress, including lineage/resource grants and schema-level constraints.
2. Establish the stronger remote native-policy/isolation boundary and verify a real human approval exchange.
3. Extend the operator worker to authenticated task ingress/background operation and add native artifact/diff collection.
4. Add authenticated HTTP/OAuth handlers for the remaining tools and ChatGPT connectivity.
5. Complete CLI administration and the real end-to-end acceptance run described in ARF.

The ARF documents remain planning drafts; none of the original eight MVP acceptance criteria is claimed complete. There is now a local operator native task worker with real turn/resume evidence. Authenticated loopback HTTP/OAuth mailbox handlers are implemented (ADR 0007); live provider/tunnel/ChatGPT validation and MCP execution handlers remain unavailable. The credential-scoped stdio mailbox server and issuer remain separate from local execution authority.


## Authenticated mailbox HTTP (2026-12-04)

`bridge serve --http --config FILE` exposes the existing scoped mailbox over stateless Streamable HTTP. An external RFC 7662 provider must validate the configured issuer, subject, resource audience, lifetime and scopes. The application does not issue OAuth tokens. The CLI permits only loopback binding; remote connectivity requires the documented secure tunnel or HTTPS proxy setup.

The router tests exercise real rmcp and SQLite with a simulated verifier, including discovery/challenges, token failures, Host/Origin and body bounds, tool metadata, a mailbox read and live credential revocation. Claim validation tests independently reject incorrect identity, time and scope claims. The complete workspace suite has 87 passing tests; strict Clippy passes. A CLI smoke check rejects a public bind before reading secrets. These checks do not establish actual OAuth provider login or a ChatGPT connection. Fresh-account steps and outstanding integration checkpoints are in `examples/chatgpt-setup.md`.


## MCP inbox events (2026-12-04)

Opt-in authenticated HTTP events now implement discovery, subscription, signed callback verification, persistent delivery progress, renewal/rotation, unsubscribe and bounded retries. Native messages written by another process become notifications without an HTTP send call. The SDK initialization response advertises the draft events capability through a tested HTTP adaptation. See ADR 0008 and `examples/chatgpt-events.md`.

Correction to the earlier feasibility boundary: official MCP Events support subscribed Work chats on ChatGPT web. The user reports a visible Work option. Ordinary Chat support and arbitrary chat-history access are not established. A deterministic receiver validates local lifecycle behavior; no actual ChatGPT subscription or response is claimed. OAuth/provider and tunnel setup remain outstanding.

## Local subscription administration (2026-12-05)

`bridge events list/remove` provides owner-scoped local inspection and cleanup. Inspection has bounded keyset pagination, delivery/backlog metadata and explicit stored-state labels; it excludes callback URLs, signing keys, credential bindings and message bodies. Operators can remove subscriptions after service grant/credential revocation. Deletion is scoped, idempotent and audited; stale worker completion cannot resurrect the record. These commands do not create subscriptions, authorize execution or establish live ChatGPT connectivity.

An integration test runs the real CLI against SQLite to check redaction, pagination, cross-owner rejection, expired/stopped/enabled state, cleanup after revocation and stale-completion fencing. See `examples/chatgpt-events.md` for commands and the distinction between delivery receipt and completed work.


## Personal stdio tunnel preparation (2026-12-05)

The official tunnel-client v0.0.22 Linux release was installed locally after verifying its SHA256 against GitHub release metadata. A dedicated tunnel uses the existing stdio MCP mailbox, with a file-referenced runtime key and separate scoped ChatGPT/Codex mailbox credentials in private local configuration. Both mailbox doctors passed. The managed tunnel reports process_running, healthy and ready; no public bridge listener or external OAuth provider is needed for this personal path. All permitted tunnel callers share its fixed mailbox identity.

A harmless test message was submitted through the local Codex mailbox MCP interface for ChatGPT to retrieve. ChatGPT app creation then reported a temporarily unavailable service. At the subsequent health check, the tunnel's MCP child was running but had observed neither initialization nor tool discovery. The hosted round trip remains unverified; the failure's service-side cause is unknown. Configuration and credentials remain outside the repository. See `examples/chatgpt-stdio-tunnel.md` for reproducible setup and trust boundaries. No Rust behavior changed in this increment.

## Repeatable connection administration (2026-12-05)

`bridge connect chatgpt --config FILE [--check]` now wraps official tunnel lifecycle operations with mailbox preflight, explicit creation authority, private credential references, running-alias mismatch checks, bounded helper execution and redacted readiness reports. Matching running aliases are reused. Initial installation, mailbox provisioning, runtime-key issuance and hosted ChatGPT attachment remain prerequisites rather than falsely advertised automation. See ADR 0009 and `examples/chatgpt-connect.json`.

All 95 tests, formatting, strict Clippy and release compilation pass. The new command passed a real read-only inspection of the existing live tunnel. Native create-or-reuse argument handling is covered by a deterministic helper; no additional remote resources were provisioned. Hosted ChatGPT access remains unverified.


## Stdio startup timeout correction (2026-12-05)

Follow-up tunnel diagnostics revealed four dispatched discovery requests that failed with downstream EOF/502 while the bridge child restarted. The earlier current-child `not_observed` health snapshot did not establish that no request had ever reached the tunnel; its evidence resets with each child generation. Therefore the earlier attribution to failure before Osmosis was incorrect.

A local reproduction confirmed that the bridge's ten-second initialization deadline began at process launch, so a tunnel-launched child could expire before a person opened ChatGPT setup. Stdio now waits for the first byte before starting the bounded handshake. The regression test waits eleven seconds before a successful real SDK handshake, and separately verifies that a partial frame still expires. The patched release was installed by stopping and restarting the existing managed tunnel. A hosted retry is needed to establish whether any additional protocol incompatibility remains.

## Modern discovery compatibility (2026-12-05)

The hosted retry still failed after the idle fix. A separate raw-protocol check demonstrated that the old rmcp 1.7.0 server also exited without responding to valid `server/discover` input. The workspace now pins official rmcp 3.12.1 and supports both legacy initialization and MCP 2026-07-28 discovery. A legacy writer/modern reader exchange, revocation checks, authenticated HTTP discovery and raw release-binary discovery/tool listing passed. All 95 workspace tests passed; the subsequent HTTP coverage addition also passed. See ADR 0010. The tunnel is running the updated release; hosted verification remains pending.

## Replaceable storage boundary (2026-12-09)

All 52 asynchronous store operations and runtime exclusion now dispatch through the caller-facing `Store` handle to `StorageBackend`. The concrete SQLite implementation is private; its queries, migrations and existing data format are unchanged. Backends advertise typed operation capabilities, with enforcement before dispatch and unsupported defaults. Backend-owned runtime guards, credentials and fencing/review handles can be supplied by independent implementations without granting authority on their own.

The CLI accepts `--storage sqlite` and reports operations with `storage-capabilities`. Postgres, Discourse and unknown names fail explicitly before command execution; no alternative backend or silent fallback is implemented. `StorageConfig` supplies a typed built-in factory, and Rust callers can inject an implementation with `Store::from_backend`. See ADR 0011 for transactional/security contracts and limits of discussion-oriented storage.

All 99 workspace tests, formatting, strict Clippy and the workspace release build pass. New tests cover an independently implemented read-only backend, denied access, unsupported/default operations, close behavior, SQLite configuration and fail-closed CLI selection. Existing persistence, security, recovery and real MCP/SQLite tests now run through the same backend boundary.

## Backend-aware MCP capabilities (2026-12-11)

Mailbox discovery now intersects backend support with authenticated credential scope. A credential's send permission cannot cause a read-only backend to advertise writes, and direct unsupported calls still fail at the storage boundary. Mailbox doctor reports backend identity and operation support and checks the resulting MCP tool list. Event setup rejects any backend lacking credential validation, mailbox reads, subscription persistence/removal, event claiming or delivery completion before starting callback work.

An independent in-memory read-only fixture now serves real MCP exchanges with legacy and modern clients without SQLite. Tests cover non-consuming reads, cross-workspace rejection, unsupported direct writes and live revocation. Each missing event-lifecycle capability is separately checked. All 101 workspace tests, formatting, strict Clippy and the release build pass. This proves the backend boundary works through MCP; it does not implement Postgres or Discourse, or establish hosted ChatGPT connectivity.


## Connection binding discovery (2026-12-17)

`get_connection_info` is a read-only MCP tool with empty, strict arguments. It returns the authenticated binding's workspace, inbox recipient, configured outgoing peer, credential/backend read-write support, and configured event-subscription availability. It does not expose owner IDs, token material, paths or global registrations. Every call checks credential expiry/revocation and source grants; destination authorization remains a send-time check. Unsupported backend operations remain unavailable. Display names are deferred because the minimal backend contract supplies binding IDs without registry access.

The tool is shared by stdio and HTTP, included in OAuth tool metadata and mailbox doctor expectations. It explicitly reports automatic project updates and native execution as unavailable. Event support means configuration is present, not that a hosted subscription is active or verified. Existing fourteen planned descriptors plus connection discovery make fifteen catalog entries.

SDK coverage checks sender-only and reader-only credentials, rejected caller-supplied identities, source-grant and credential revocation on open connections, and backend-limited writes. HTTP coverage verifies event-enabled binding discovery. This implements the first step of `docs/membrane.md`; task-completion hooks and automatic publication are still planned.

Validation: `make check`, `make release`, ARF structure validation and `git diff --check` passed. The release mailbox doctor discovered all three live tools against the configured local mailbox. Hosted discovery of the newly added tool still requires a client tool-list refresh.


## Project task-result publication (2026-12-18)

Operator-configured project subscriptions now capture terminal task updates atomically, including native/review completion, reconciliation, cancellation, timeout and denied dispatch. A transaction-aware mailbox insertion helper publishes one update and its receipt atomically with renewed authorization, artifact checks and quota enforcement. Concurrent publishers and restart do not duplicate messages. Full mailboxes use bounded exponential retries; denied or disabled publication stops visibly. Routing is immutable and configuration retries cannot re-enable disabled subscriptions.

`bridge updates configure/status/run/disable` manages routes and publication. The separate `updates provision-recipient` command explicitly adds a new destination with read/message grants to an existing workspace, rejecting existing IDs. `run --watch` provides a local polling worker; local task operations also attempt a bounded publication pass. No live route or supervisor is provisioned automatically. Publication is bridge-authored and preserves task/session lineage without exporting prompts. It does not assert that ChatGPT processed a result, and it does not enable notifications on the stdio tunnel. See ADR 0012 and `examples/project-updates.md`.

Five store integration tests cover owner-scoped recipient provisioning without permission restoration, transaction-failure injection, restart/concurrency, terminal paths and uncertainty, quotas, disable/revocation, bounded summaries and artifact authorization. The real CLI subprocess test now verifies two automatically published native-fixture results and no duplicate after retry. These are local fixture tests, not a new real-model or hosted notification trial.

Validation for this increment: all 106 workspace tests, formatting, strict Clippy, workspace release compilation, ARF structural validation and `git diff --check` passed. The release CLI exposes all five update commands. No live project route, hosted notification subscription or background supervisor was activated.


## Live Osmosis project subscription (2026-12-23)

Configured a fresh local execution agent and an enabled `osmosis-task-results` route in the existing Osmosis mailbox workspace. A real Codex 0.173.0 README-summary task succeeded and its result was automatically published once, then retrieved through the connected hosted Osmosis tool. See [live evidence](research/2026-12-23-project-subscription-live-check.md). No hosted callback or background supervisor was enabled.

`bridge local init --existing-workspace` now attaches a new agent to an existing owner/workspace after verifying the stored filesystem identity. Registration conflicts never overwrite services or restore grants. All 107 workspace tests, formatting, strict Clippy and the release build passed.
