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

## Next implementation work

1. Finish contract validation at ingress, including lineage/resource grants and schema-level constraints. The current types and fixtures alone do not enforce workspace authorization.
2. Add durable task receipts, idempotency, audit records and crash recovery to the store/core. Only registration/session tables exist now.
3. Implement workspace grants, safe artifact snapshots, native policy verification and human approval handling before enabling Codex execution.
4. Add the native app-server protocol client and real disposable-workspace checks; then mailbox credentials, authenticated MCP handlers and ChatGPT connectivity.
5. Complete CLI administration and the real end-to-end acceptance run described in ARF.

The ARF documents remain planning drafts; none of the original eight MVP acceptance criteria is claimed complete. There is no listener, task runner, mailbox persistence, artifact file reader, OAuth implementation or native turn execution in this increment.
