# Osmosis — Agent Harness Bridge

Move context, tasks, messages, and artifacts between services while preserving each service's native behavior. ChatGPT → local Codex → ChatGPT is the first integration, not the boundary of the core design.

The long-term goal is a selectively permeable membrane: connect a project once, keep relevant context current across services, and carry results back without manually managing an inbox. Execution and human approval remain explicit. Today, deliberate context handoffs and persistent mailboxes provide the foundation; opt-in local task-result publication is implemented, while general project synchronization remains planned. See [the membrane direction](docs/membrane.md).

## Current status

The Rust workspace provides durable tasks, workspace grants, artifact snapshots, persistent mailboxes, a local stdio MCP mailbox server, and an operator CLI that runs real Codex tasks and resumes the same native session across processes. A real two-turn continuity test passed. A live bidirectional ChatGPT mailbox exchange through the stdio tunnel is verified. An authenticated HTTP/OAuth mailbox endpoint is implemented, but live OAuth-provider/event-callback validation and MCP task execution remain pending; local execution explicitly retains Codex's native permission scope rather than claiming remote filesystem isolation.

`bridge schema` exports the fifteen tool descriptors with `operational: false`. `bridge doctor` checks the Codex executable version. Add `--native --workspace PATH` to opt into an app-server handshake, policy assessment and a scoped thread-list probe. The read-only client is pinned to Codex 0.173.0; other versions fail closed. Without `--config`, overall readiness remains false (exit code 1). `doctor --config FILE` instead checks local mailbox readiness, including a real MCP subprocess handshake; it can return success with `scope: "local_mailbox"`. Neither mode submits model prompts or establishes native execution readiness.

## Development

Use Rust 1.94 or later with Cargo, rustfmt, Clippy, Make, Python 3 (for the inert subprocess test fixture), and a C compiler (for SQLite). Dependencies are pinned in `Cargo.lock`.

```sh
cargo build --workspace --locked
make check
make release
cargo run --locked -p bridge-cli -- schema
cargo run --locked -p bridge-cli -- doctor --codex codex
```

Install the current development CLI with `cargo install --path crates/bridge-cli --locked`. The binary is named `bridge`.

A pinned Nix development shell supplies Rust and the development tools:

```sh
nix --extra-experimental-features 'nix-command flakes' develop
```

`make dev` displays the available CLI commands. `make fmt` formats; `make fmt-check` verifies formatting; `make lint` treats Clippy warnings as errors; `make test` runs workspace tests. CI runs those checks and release compilation. The Nix shell requires its dependencies to be available from the store, binary cache, or source; its lock is not a claim that all dependencies are installed locally.

## Architecture

| Crate | Responsibility |
| --- | --- |
| `bridge-protocol` | Typed IDs, context bundles, messages, task states, artifact metadata, request schemas and input bounds |
| `bridge-core` | Harness-independent adapter boundary and authenticated actor context |
| `bridge-store` | SQLite migrations, grants, task recovery, artifact snapshots and persistent mailboxes |
| `bridge-mcp` | Full design-time catalog and credential-scoped local mailbox MCP handlers |
| `bridge-cli` | Local native task execution/recovery, reviews, diagnostics, mailbox administration and stdio serving |
| `bridge-adapter-codex` | Version-pinned app-server client, local native lifecycle, review/event driver and remote policy assessment |
| `bridge-testkit` | Deterministic session discovery and non-agent service fixtures |

The bridge will own routing, authorization and receipts. Native harnesses retain execution, tools, instructions and history. Capabilities describe support, not permission. Caller-supplied messages cannot supply an authenticated sender or authorize execution.

SQLite stores registrations, native session mappings, task submissions/results, cancellation intent and task audit events. Atomic idempotent submission, bounded dispatch claims, per-session reservations and restart reconciliation are implemented as internal worker primitives. The local operator worker now calls the native app-server under exclusive ownership of its state database. The store requires a private, operator-authorized parent directory; it is not exposed through MCP. Explicit read/execute/artifact grants are enforced at storage boundaries and renewed at dispatch/retrieval. On Linux, artifact capture uses directory-relative safe opens and stores bounded snapshots in SQLite. Local service-bound mailbox credentials are implemented. Native review transport and local task execution are implemented; live human-approval verification, stronger remote isolation and live ChatGPT/OAuth-provider validation remain pending. The MCP server still exposes only mailbox operations.

## Storage backends

Persistence callers use a backend-neutral `Store` handle backed by the `StorageBackend` trait. SQLite is the only built-in implementation today; existing database files and configuration remain compatible. Each backend advertises supported operations, and unsupported calls return structured errors.

MCP exposes only mailbox tools supported by both the selected backend and the credential. Read-only backends therefore advertise reads only. Event setup rejects backends missing any required subscription/delivery operation. Mailbox doctor includes the backend name and supported operations in its report.

```sh
bridge --storage sqlite storage-capabilities
bridge --storage sqlite messages list --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --workspace WORKSPACE_UUID --recipient SERVICE_UUID
```

`--storage postgres` and `--storage discourse` currently fail explicitly without falling back to SQLite. Rust integrations can inject a backend with `Store::from_backend`; the [storage decision and contracts](docs/adr/0011-storage-backends.md) describe the required authorization and persistence guarantees. Discussion storage need not implement native task execution state. Backend selection is separate from output formatting.

## ChatGPT connection setup

`bridge connect chatgpt --config FILE` automates tunnel creation/reuse, runtime startup and readiness checks using the official tunnel client. Add `--check` to inspect without provisioning. See [connection configuration](examples/chatgpt-connect.json) and the [setup prerequisites](examples/chatgpt-stdio-tunnel.md); credential issuance and ChatGPT attachment are still separate steps.

For personal on-demand sharing, the [stdio tunnel setup](examples/chatgpt-stdio-tunnel.md) connects a dedicated mailbox through the official tunnel client without a separate OAuth provider. All authorized tunnel callers share that mailbox identity. `bridge serve --http --config FILE` instead serves authenticated loopback HTTP; see [HTTP/OAuth setup](examples/chatgpt-setup.md) and [configuration](examples/mailbox-http.json). Sharing the Codex login does not provision either connection. A live ChatGPT read and reply were verified through the stdio tunnel; see [round-trip evidence](docs/research/2026-12-16-chatgpt-mailbox-roundtrip.md).

Optional [MCP inbox events](examples/chatgpt-events.md) can notify a subscribed **Work chat on ChatGPT web**. Subscription persistence and signed delivery are implemented and locally tested; a real ChatGPT callback/response is still unverified. Ordinary Chat mode remains on-demand.

## Local Codex tasks

On Linux with Codex 0.173.0, copy and edit [the local agent config](examples/local-agent.json) and [first task](examples/local-first-task.json):

```sh
bridge local init --config /path/to/local-agent.json
bridge local start --config /path/to/local-agent.json --request /path/to/local-first-task.json
```

This keeps native session creation and the first turn on one connection, prints a durable receipt before prompting, and then waits for completion. Use a new bridge session UUID in the first task. For a follow-up, copy [the resume request](examples/local-followup.json), retain the session ID, and set its parent task ID from the receipt:

```sh
bridge local submit --config /path/to/local-agent.json --request /path/to/local-followup.json
bridge local run --config /path/to/local-agent.json --task TASK_UUID
bridge local inspect --config /path/to/local-agent.json --task TASK_UUID
```

Submission returns without native execution. Deadlines include queue time. Existing tasks are never automatically replayed. `local cancel` persists interruption intent; `local reconcile` looks for exact native terminal evidence after a lost connection. See [the complete local workflow](examples/local-native-tasks.md) and [real continuity evidence](docs/research/2026-12-04-local-native-runtime.md).

The explicit `local_operator_native_permissions` scope trusts the host operator and retains Codex's native permissions. It does not promise to restrict all native reads/external tools to the project. No local execution command is exposed through MCP or mailbox credentials. Explicit artifact capture/download is available through `bridge artifacts`; automatic native artifact/diff discovery remains pending and task results report changes incomplete.

## Project result subscriptions

Configure a route once to publish future local task results into a destination mailbox automatically. `bridge updates configure/status/run/disable` manages routing and backlog; `run --watch` handles retries without starting Codex. Local task commands perform a bounded publication pass after task operations. A real native task, automatic publication and hosted result retrieval were verified in the [live project trial](docs/research/2026-12-23-project-subscription-live-check.md). See [configuration and recovery](examples/project-updates.md). Routing and publication recheck existing grants. No live routes or background services are installed automatically, and the stdio tunnel still requires on-demand reads in ChatGPT.

## Local artifact retrieval

Explicitly grant artifact access, then capture selected workspace-relative files from a successful task:

```sh
bridge artifacts set-permission --state STATE --principal OWNER --workspace WORKSPACE --service SERVICE --enabled true
bridge artifacts capture --state STATE --principal OWNER --task TASK --path relative/output.txt
bridge artifacts list --state STATE --principal OWNER --task TASK
bridge artifacts get --state STATE --principal OWNER --id ARTIFACT --out /path/to/new-file
```

Capture atomically adds the immutable snapshot ID to the task result. It does not claim the task generated the file. Downloads verify the digest and never overwrite existing output. Access is checked again on each operation. See [the artifact workflow](examples/local-artifacts.md) for bounds, pagination and revocation.

## Local mailbox inspection

With an existing private state database and configured workspace/service grants:

```sh
bridge messages list --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --workspace WORKSPACE_UUID --recipient SERVICE_UUID \
  --limit 50
```

Use the returned `next_cursor` as `--cursor` to read the next page. Reads do not consume messages. `--principal` selects an owner scope for the trusted local operator; it is not authentication and must never be forwarded from an agent as proof of identity. The command opens the database through the store and may apply pending migrations. `bridge init --config FILE` provisions new workspace/service registrations and read/message grants. Credential-authenticated sending is available through the local MCP server below.

Messages require explicit workspace scope and read/message grants. They cannot start tasks or grant permissions. The internal runtime can configure the mailbox quota (default 1,000 messages per owner/workspace/recipient); full mailboxes reject new messages without eviction, while identical retries retain their original receipts. Retention/deletion remain unimplemented. See [mailbox decisions](docs/adr/0003-persistent-mailbox.md).

## Local MCP mailbox

This is a local stdio integration for MCP clients; the [official tunnel](examples/chatgpt-stdio-tunnel.md) can relay remote requests to it. Start by copying [the setup template](examples/mailbox-setup.json) to your chosen configuration directory. Set the workspace root, state path, IDs and service names, then run:

```sh
bridge init --config /path/to/mailbox-setup.json
```

Paths resolve relative to that file. The workspace must exist. Missing state directories are created with private permissions; existing public state directories are rejected without chmod. Setup grants only read/message permissions. All registrations and grants commit together. Existing workspace/service identities cause a conflict, so rerunning setup cannot overwrite services or restore revoked grants.

Copy [the credential scope template](examples/mailbox-credential-scope.json), replace its IDs with registered IDs and set `expires_ms` to a future UTC Unix millisecond timestamp. Its initial zero expiry deliberately cannot issue a token. Then run:

```sh
bridge credentials issue --state /private/state/bridge.sqlite \
  --scope /private/state/scope.json --out /private/state/mailbox.secret
bridge serve --stdio --config /private/state/mailbox-server.json
```

Use [the server configuration example](examples/mailbox-server.json); relative paths resolve against that configuration file. Issuance prints only the credential ID and expiry. The secret is written to a new private file and never supplied as a command-line argument. Configure your local MCP client to launch the `bridge serve` command with those arguments.

Call `get_connection_info` with `{}` to discover this connection's `workspace_id`, inbox `recipient`, and configured outgoing `send_to` before reading or sending messages. It also reports credential/backend read-write support and whether event subscriptions are configured. It accepts no resource IDs, rechecks credential expiry/revocation and source grants on every call, and exposes neither credentials nor owner identity. Destination grants are still checked when sending. This mailbox connection does not itself enable continuous project synchronization or native execution; local result publication is configured separately. The response uses IDs; service display names are not yet included.

The credential allows sending only to `send_to` and reading only its source service's mailbox when `can_read` is true. `send_to: null` disables sending. Each tool call repeats credential and grant checks. To revoke a credential, including on an existing connection:

```sh
bridge credentials revoke --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --id CREDENTIAL_UUID
```

All writers must use the same operator-configured mailbox quota. Neither mailbox tool authorizes execution or wakes ChatGPT. Check the configured service with:

```sh
bridge doctor --config /private/state/mailbox-server.json
```

This checks private files, credential expiry/revocation, source/destination grants, quota, and a real subprocess MCP handshake/tool list. A successful report is explicitly scoped to the local mailbox.

For a complete demonstration from an empty directory:

```sh
cargo build -p bridge-cli --bin bridge --locked
cargo run -p bridge-cli --example mailbox_roundtrip --locked -- \
  --bridge target/debug/bridge --config examples/local-mailbox-demo.json \
  --out /tmp/osmosis-mailbox-demo
```

Choose an output directory that does not already exist. The example provisions two services through the CLI, checks both with doctor, sends a message, retrieves it after restarting the bridge, and verifies live revocation. On success it revokes both demo credentials and retains the private state/configuration files for inspection. This is a real local MCP demonstration, not a Codex/ChatGPT model run. See [recorded evidence](docs/research/2026-12-03-local-mailbox-demo.md).

See [the local MCP decision](docs/adr/0004-local-mailbox-mcp.md) for authentication boundaries, limits and remaining work.

To explicitly try the native Codex recipient using its normal configuration and approval policy:

```sh
cargo run -p bridge-cli --example mailbox_roundtrip --locked -- \
  --bridge target/debug/bridge --config examples/native-codex-mailbox-demo.json \
  --out /tmp/osmosis-native-mailbox-demo --codex codex \
  --workspace /absolute/path/to/your/project
```

This invokes a real model through your installed Codex CLI; use a new private output directory. The prompt asks Codex to read the stored context and reply through MCP. The runner verifies native tool events and persisted reply lineage, including a marker provided only through the mailbox. Native timeout is configurable and output capture is bounded. Once the native trial starts, it attempts to revoke both demo credentials when it returns; failures before that stage can leave issued credentials until expiry or manual revocation.

In the recorded run, Codex successfully read the context, but native policy blocked its reply because the MCP write required approval under `never`. The command correctly returned failure instead of relaxing that policy. See [the native trial evidence](docs/research/2026-12-03-native-mailbox-trial.md). This opt-in trial does not enable the bridge task worker or establish ChatGPT connectivity.


## Plans and research

- [Implementation status](docs/implementation-status.md): shipped boundaries, verification and next work.
- [ARF roadmap](.arf/roadmap.arf): dependency-ordered implementation specs.
- [Service contracts](.arf/specs/service-contracts.arf): service-neutral adapters and context handoffs.
- [End-to-end acceptance](.arf/specs/real-end-to-end.arf): the real ChatGPT/Codex workflow and evidence requirements.
- [Interface research](docs/feasibility.md): supported interfaces, overlap, limitations and validation gates.
- [Architecture decisions](docs/adr/0001-service-neutral-bridge.md).
- [Artifact storage and grants](docs/adr/0002-artifact-snapshots.md): implemented scope, limits and platform constraints.
- [Threat model](docs/threat-model.md).
- [Phase 0 validation](docs/research/2026-11-30-validation.md).

Validate the plans using the current repository-local ARF CLI; the globally installed `arf` may be the older version:

```sh
~/dev/arf/target/debug/arf --project ~/dev/osmosis check
```

The specs remain drafts with explicit runtime, sandbox, approval, mailbox, OAuth and ChatGPT/tunnel integration questions. Structural validation does not establish runtime correctness.

Connect the harnesses. Do not replace them.

### Local native-request review primitives

`bridge approvals list --state PATH --principal OWNER --task TASK` inspects persisted native review requests. `bridge approvals respond` accepts the same arguments plus `--id REQUEST` and requires an interactive local terminal, an offered choice, and explicit request-ID confirmation. Decisions are never exposed through MCP.

The local operator worker now starts native turns through this driver. Native requests appear only if Codex actually emits them; the older CLI mailbox demo still uses its separate native CLI path. This does not change Codex's approval policy or unblock the `never` rejection. See [ADR 0005](docs/adr/0005-native-review-queue.md) for connection fencing, one-time delivery and limitations.

The local operator driver handles request/response delivery, cancellation and terminal persistence under a runtime lock. Remote dispatch still requires verified isolation; see the [local runtime decision](docs/adr/0006-local-operator-execution.md).
