# Osmosis — Agent Harness Bridge

Move context, tasks, messages, and artifacts between services while preserving each service's native behavior. ChatGPT → local Codex → ChatGPT is the first integration, not the boundary of the core design.

Discuss a project in ChatGPT, send a deliberate context handoff to a Codex thread, retrieve its work, and send follow-up instructions to the same thread. Controlling an existing terminal is not required.

## Current status

The Rust workspace now provides service-neutral contracts, durable task lifecycle primitives, workspace grants, artifact snapshots, persistent mailboxes, and a local stdio MCP mailbox server. It does **not** yet execute native tasks or provide ChatGPT's remote HTTP/OAuth integration. Codex execution capabilities remain unsupported until native authorization and approvals are integrated.

`bridge schema` exports the fourteen planned tools with `operational: false`. `bridge doctor` checks the Codex executable version. Add `--native --workspace PATH` to opt into an app-server handshake, policy assessment and a scoped thread-list probe. The read-only client is pinned to Codex 0.173.0; other versions fail closed. Without `--config`, overall readiness remains false (exit code 1). `doctor --config FILE` instead checks local mailbox readiness, including a real MCP subprocess handshake; it can return success with `scope: "local_mailbox"`. Neither mode submits model prompts or establishes native execution readiness.

## Development

Use Rust 1.94 or later with Cargo, rustfmt, Clippy, Make, and a C compiler (for SQLite). Dependencies are pinned in `Cargo.lock`.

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
| `bridge-cli` | Schema export, diagnostics, mailbox inspection, credential administration and stdio serving |
| `bridge-adapter-codex` | Version-pinned read-only app-server client, approval codecs and diagnostic policy assessment |
| `bridge-testkit` | Deterministic session discovery and non-agent service fixtures |

The bridge will own routing, authorization and receipts. Native harnesses retain execution, tools, instructions and history. Capabilities describe support, not permission. Caller-supplied messages cannot supply an authenticated sender or authorize execution.

SQLite stores registrations, native session mappings, task submissions/results, cancellation intent and task audit events. Atomic idempotent submission, bounded dispatch claims, per-session reservations and restart reconciliation are implemented as internal worker primitives. No worker calls a native adapter yet. The store requires a private, operator-authorized parent directory; it is not exposed through MCP. Explicit read/execute/artifact grants are enforced at storage boundaries and renewed at dispatch/retrieval. On Linux, artifact capture uses directory-relative safe opens and stores bounded snapshots in SQLite. Local service-bound mailbox credentials are implemented. Native sandbox verification, human approvals, remote HTTP/OAuth and execution workers remain upcoming work. This development server supports only the local mailbox workflow.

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

This is a local stdio integration for MCP clients, not ChatGPT's remote connector. Start by copying [the setup template](examples/mailbox-setup.json) to your chosen configuration directory. Set the workspace root, state path, IDs and service names, then run:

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
- [ARF roadmap](.arf/roadmap.arf): nine dependency-ordered implementation specs.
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

The queue is connected to an internal native turn-stream driver, but the application does not yet start native turns through it. It will contain no real native requests in the current mailbox demo. This does not change Codex's approval policy or unblock the `never` rejection. See [ADR 0005](docs/adr/0005-native-review-queue.md) for connection fencing, one-time delivery and limitations.

The internal driver handles request/response delivery, cancellation and terminal persistence. Native dispatch remains gated on verified isolation and runtime ownership; see the [stream-driver evidence and limits](docs/research/2026-12-03-native-stream-driver.md).
