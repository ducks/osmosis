# Phase 0 local validation record

Date: 2026-11-30. Environment: Linux workspace at `/home/urho/dev/osmosis`; agent filesystem restrictions apply.

## Observed

- The project directory did not previously exist. Created it for research documents.
- Installed executable: `/home/urho/.volta/tools/image/node/24.14.1/bin/codex`.
- `codex --version`: `codex-cli 0.169.1`.
- Read help for `app-server`, `app-server daemon`, `app-server generate-json-schema`, `exec`, and `exec resume`.
- `codex app-server generate-json-schema --out /tmp/osmosis-phase0-schema` exited successfully. Generated output is temporary research material, not a committed protocol implementation.
- Inspected generated `ThreadListParams`, `ThreadReadParams`, `ThreadResumeParams`, `ThreadStartParams`, `TurnStartParams`, and initialization schema. Confirmed method parameter definitions for discovery, identity, execution, and `toolOutput`.
- Installed `ThreadListParams` includes exact `cwd` filters, pagination, source kinds, `currentAccountOnly`, and `useStateDbOnly`.
- Installed nonexperimental sandbox schema does not contain the restricted read-access fields shown in the current web guide. Resume fields also differ. This may reflect experimental/version differences; support was not inferred.

## Runtime probe and failure

Started `codex app-server` in the project directory with stdio pipes and sent an `initialize` request identifying `osmosis_phase0` version `0.0.0`. The planned next request was a metadata-only `thread/list`, scoped to the new project directory, current account, explicit source kinds, and native database-only discovery. It was never reached.

The process closed stdout before initialization completed. A second startup diagnostic captured:

```text
exit_code: 1
WARNING: proceeding, even though we could not create PATH aliases: Read-only file system (os error 30)
Error: Read-only file system (os error 30)
```

No successful handshake, listing, session creation, resume, model turn, approval, or cancellation was observed. No existing session bodies or authentication files were read. Native configuration and approval settings were not changed. No model task was submitted. The precise failing write location was not established; the observed error is consistent with the restricted environment and is not evidence that the interface is absent.

## Reproducible next checks

In an environment authorized to write Codex's normal state, repeat the official initialize/initialized handshake and scoped list request. Create a dedicated test thread under an explicitly allowed fixture workspace; do not use an unrelated existing conversation. Validate execution, approval handling, events, final response, cancellation, and cross-process resumption before advertising those capabilities as operational.

For generated-schema compatibility, record CLI version and schema digest with test fixtures. Do not assume web guide examples exactly match an installed binary. Re-run after Codex upgrades.

## Documentation research

Read official OpenAI app-server, SDK, custom MCP, Secure MCP Tunnel, and plugin authentication guides; examined repository documentation for overlapping bridges, MCP Agent Mail, ACP integration, and the official MCP Rust SDK. Links are in the feasibility report. These are moving sources checked on the research date, not immutable version guarantees.

No ChatGPT workspace settings, tunnel entitlement, OAuth connection, remote endpoint, or real ChatGPT tool invocation was tested. The nearest completed validation is installed CLI/schema inspection plus a failed native startup probe. It is not an MVP demonstration.
