# ADR 0010: Support modern MCP discovery through the official SDK

Status: accepted

## Evidence

The tunnel continued to return downstream EOF/502 after the idle-startup fix. Its failed requests carried the discovery request ID, but the logs did not record their full method or payload. Independently, the deployed rmcp 1.7.0 server exited without a response to a valid MCP 2026-07-28 `server/discover` request. Its startup path required a legacy `initialize` request. This reproduced a protocol incompatibility locally; it did not prove the exact contents of ChatGPT's failed request.

## Decision

Pin the published official Rust SDK to rmcp 3.12.1, which implements the modern discovery and per-request metadata lifecycle while retaining legacy initialization. Use its implementation rather than synthesizing handshake messages or duplicating the protocol. Preserve the first-byte handshake deadline, input size limits, authentication and mailbox permission checks.

Adapt the handler to `ServerConfig` and complete `CallToolResponse` values. Mailbox tools reject unsupported multi-round-trip continuation fields. No MCP task extension is advertised, and mailbox calls never return task handles or execute native tasks. The HTTP transport keeps legacy sessions disabled. Opt-in events capability decoration applies to both legacy initialization and modern discovery responses.

## Validation

The mailbox integration test now exchanges messages between a legacy-initialized writer and a modern-discovery reader, including live revocation. The HTTP router test covers both discovery styles with authentication and events advertisement; modern requests include required transport headers. The complete workspace suite passed, along with the additional HTTP assertion, strict Clippy, formatting and release compilation. A raw stdio probe against the release binary successfully completed `server/discover` and `tools/list` with MCP 2026-07-28 metadata.

The managed tunnel was restarted with the new release. Hosted app creation and a real ChatGPT mailbox exchange still require separate verification; runtime readiness is not evidence of those outcomes.

References:

- https://github.com/modelcontextprotocol/rust-sdk
- https://modelcontextprotocol.io/specification/2026-07-28
- https://github.com/openai/tunnel-client/blob/master/docs/configuration.md
