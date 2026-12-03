# Osmosis — Agent Harness Bridge

Move context, tasks, messages, and artifacts between services while preserving each service's native behavior. ChatGPT → local Codex → ChatGPT is the first integration, not the boundary of the core design.

Discuss a project in ChatGPT, send a deliberate context handoff to a Codex thread, retrieve its work, and send follow-up instructions to the same thread. Controlling an existing terminal is not required.

## Current status

The first implementation increment provides a seven-crate Rust workspace, service-neutral protocol types, adapter contracts, deterministic fixtures, SQLite service/session mappings, durable task lifecycle primitives, explicit workspace grants, immutable artifact snapshots, a persistent mailbox, and a design-time MCP schema catalog. It does **not** yet execute tasks or serve MCP. The Codex adapter reports its execution capabilities as unsupported until native authorization and approvals are integrated.

`bridge schema` exports the fourteen planned tools with `operational: false`. `bridge doctor` checks the Codex executable version. Add `--native --workspace PATH` to opt into an app-server handshake, policy assessment and a scoped thread-list probe. The read-only client is pinned to Codex 0.173.0; other versions fail closed. Overall readiness remains false (exit code 1). Neither probe submits prompts or establishes execution readiness.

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
| `bridge-mcp` | Planned typed MCP tool descriptors; no listener or handlers yet |
| `bridge-cli` | Schema export, native diagnostics and local mailbox inspection |
| `bridge-adapter-codex` | Version-pinned read-only app-server client, approval codecs and diagnostic policy assessment |
| `bridge-testkit` | Deterministic session discovery and non-agent service fixtures |

The bridge will own routing, authorization and receipts. Native harnesses retain execution, tools, instructions and history. Capabilities describe support, not permission. Caller-supplied messages cannot supply an authenticated sender or authorize execution.

SQLite stores registrations, native session mappings, task submissions/results, cancellation intent and task audit events. Atomic idempotent submission, bounded dispatch claims, per-session reservations and restart reconciliation are implemented as internal worker primitives. No worker calls a native adapter yet. The store requires a private, operator-authorized parent directory; it is not exposed through MCP. Explicit read/execute/artifact grants are enforced at storage boundaries and renewed at dispatch/retrieval. On Linux, artifact capture uses directory-relative safe opens and stores bounded snapshots in SQLite. Mailbox storage and local inspection are implemented; service-bound credentials, native sandbox verification, human approvals and OAuth are upcoming work. Do not deploy this development CLI as a bridge server.

## Local mailbox inspection

With an existing private state database and configured workspace/service grants:

```sh
bridge messages list --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --workspace WORKSPACE_UUID --recipient SERVICE_UUID \
  --limit 50
```

Use the returned `next_cursor` as `--cursor` to read the next page. Reads do not consume messages. `--principal` selects an owner scope for the trusted local operator; it is not authentication and must never be forwarded from an agent as proof of identity. The command opens the database through the store and may apply pending migrations. Mailbox provisioning and sending are currently internal APIs, not CLI or MCP operations.

Messages require explicit workspace scope and read/message grants. They cannot start tasks or grant permissions. The internal runtime can configure the mailbox quota (default 1,000 messages per owner/workspace/recipient); full mailboxes reject new messages without eviction, while identical retries retain their original receipts. Retention/deletion and service credentials remain unimplemented. See [mailbox decisions](docs/adr/0003-persistent-mailbox.md).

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
