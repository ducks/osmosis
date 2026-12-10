# Codex read-only client validation — 2026-12-02

## Evidence and scope

The client uses the official app-server stdio interface, not private ChatGPT endpoints. Reference: [Codex app-server documentation](https://learn.chatgpt.com/docs/app-server), especially initialization and approvals. Local CLI-generated schemas are the version-specific authority for the fields used here.

Generated with:

```sh
codex app-server generate-json-schema --experimental --out /tmp/osmosis-codex-0173-experimental
```

[Schema SHA-256 manifest](codex-0.173.0-schema-hashes.json) records the selected generated files. These hashes identify local inspection inputs, not an upstream signature. No account data or native history is checked in.

The installed CLI changed from 0.169.1 to 0.173.0 during development. Initialization, thread-read params and approval contracts inspected here were unchanged. Thread-list added optional `includedThreadIds`; existing scoped filters remain compatible. Thread response changes concern fields the client discards. Config changes did not alter the approval policy, reviewer or sandbox fields inspected here. This supports schema compatibility only; a real handshake still needs to pass.

## Decisions

- Pin one reviewed CLI version; do not infer compatibility from a version range.
- Initialize with experimental API support for the reviewed fields and explicit gateway OAuth handling. Do not advertise `requiredHumanApproval` without an implemented local human transport.
- Use `thread/list` with exact canonical cwd, `currentAccountOnly: true`, `useStateDbOnly: true`, `archived: false`, all model providers, and explicit CLI/VS Code/exec/app-server sources. This is scoped indexed discovery, not a promise of every archived, attached or unindexed session.
- Use `thread/read` with `includeTurns: false`. Return only native identity, cwd and provider; discard preview/history fields. This low-level operator client is not an MCP authorization boundary. Future handlers must check persisted grants and mapped IDs before calling it.
- Read configuration only to produce fixed diagnostic reasons. Do not output raw configuration, native errors or process stderr. Process startup can still use Codex's normal state/configuration; “read-only” describes bridge RPC operations, not an OS sandbox guarantee for the child process.
- A legacy `workspace-write` or `read-only` sandbox mode does not prove workspace-only read isolation. The experimental active permission profile contains provenance (`id`, `extends`), not a resolved set of allowed filesystem roots. Execution remains unavailable until filesystem restrictions, external-tool permissions and human approval delivery are validated.
- Retain full native approval params for eventual local inspection, including proposed permission changes. Never translate an agent message into human consent. Session-wide accept and policy-amendment responses are deliberately absent. The codec still needs durable task/turn/connection binding, expiry and a local decision interface before runtime use.
- An unexpected approval/elicitation during inspection is denied or cancelled; unknown server requests receive an unsupported-method response. The connection is then unusable. No inspection path starts or resumes a turn.

## Validation outcome

Synthetic duplex-peer tests cover initialization and exact filters, privacy reduction, cross-workspace response rejection, wrong response IDs, malformed/oversized frames, notification flooding, timeout and dropped-future fencing, unexpected approval cancellation, approval identity/decision restrictions, and conservative policy assessment.

Real command:

```sh
cargo run --offline --locked -p bridge-cli -- doctor --native --workspace /home/urho/dev/osmosis
```

The executable probe returned `codex-cli 0.173.0`. Native inspection returned `AdapterUnavailable: App-server disconnected or could not start`; overall `ready` remained false with exit code 1. No model prompt was submitted, credentials extracted or Codex state directory substituted. This is not successful session discovery or an end-to-end acceptance run.

Follow-up: [the 2026-12-03 probe](2026-12-03-native-probe.md) succeeded when explicitly approved outside the restrictive filesystem environment. Execution remains unavailable.
