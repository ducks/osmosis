# Local mailbox demonstration — 2026-12-03

## Run

The standalone Rust example uses the official MCP SDK and launches actual `bridge` subprocesses. All provisioning uses public CLI commands, with no direct database inserts or mock adapters. Names, message text, credential lifetime and quota come from `examples/local-mailbox-demo.json`.

```sh
cargo build -p bridge-cli --bin bridge --offline --locked
cargo run -p bridge-cli --example mailbox_roundtrip --offline --locked -- \
  --bridge target/debug/bridge \
  --config examples/local-mailbox-demo.json \
  --out /tmp/osmosis-mailbox-demo.EkPcjl/run
```

The output directory did not exist before the run. The example created it privately and generated workspace/setup, credential-scope and server configuration files. It invoked `bridge init`, issued credentials through `bridge credentials issue`, and checked both configurations with `bridge doctor --config`.

## Observed result

```json
{
  "chatgpt_invoked": false,
  "live_revocation_verified": true,
  "message_id": "c1459575-acd8-4fa9-98c9-5155ff4f5d47",
  "native_execution": false,
  "persisted_across_processes": true,
  "scope": "local_mailbox"
}
```

The writer sent a question over MCP and exited. Its credential was revoked. A newly started reader process retrieved the same message from SQLite with matching source-service attribution. The reader credential was then revoked while its MCP connection remained open; its next read returned a tool error. Both processes exited successfully. Both demo credentials were revoked on successful completion; secret files and the database remain in the private output directory for inspection. The example refuses to overwrite an existing output directory. A failed/interrupted run can leave partial setup and credentials until their configured expiry; inspect/revoke them using the generated scope and state before reusing that state.

## Limits

This demonstrates local MCP interoperability, persistence across processes, scoped credentials and live revocation. It does not invoke Codex's model or a ChatGPT conversation, submit an implementation task, validate native filesystem isolation, or complete the original end-to-end MVP criteria. The recorded temporary path is execution evidence, not a committed or durable artifact location; rerun with a new output path to reproduce it.

## Additional verification

All 62 workspace tests passed, including new atomic setup rollback/revocation tests and a fresh CLI setup/doctor integration test. Formatting, strict Clippy and the release build passed. The doctor test verifies a successful MCP handshake and exact tool list; readiness is explicitly scoped to `local_mailbox`, with native execution and remote ChatGPT reported false.
