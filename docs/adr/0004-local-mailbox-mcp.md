# ADR 0004: Credential-scoped local mailbox MCP

Status: accepted for local stdio. Remote HTTP/OAuth and native execution remain pending.

## Scope

Expose only the implemented mailbox operations through `rmcp`. A local MCP client launches `bridge serve --stdio --config FILE`. The full fourteen-tool schema catalog remains a design artifact; each running mailbox connection advertises at most `send_message` and `read_messages`, according to its credential. Calling an unadvertised operation does not bypass authorization.

This is the closest currently supported interoperable workflow: two real MCP clients exchange durable messages through the bridge, with service attribution and revocation on an open connection. It is not a real Codex model task, ChatGPT integration, or evidence that ChatGPT can connect to local stdio. The planned remote transport still needs an established OAuth provider and supported HTTPS/tunnel connectivity. Local credential tokens must not be treated as OAuth tokens or publicly exposed by a proxy.

## Authority and identity

The operator issues a credential bound to owner, source service, workspace, one optional outgoing recipient, permission to read the source service's inbox, and an absolute expiry. Issuance requires existing read/message grants for source and destination. No credential can issue credentials, alter grants, approve native actions, or submit execution tasks.

Two UUID v4 values provide 244 random bits of secret material through the established UUID crate. SQLite stores only the SHA-256 digest and scope metadata. Plaintext secrets are deliberately not Debug/Serialize values. The CLI writes the secret to a new mode-0600 file; its JSON receipt contains only credential ID and expiry. Token files must be regular, private files with no symlink or extra hard link. Unsupported platforms fail closed.

For every mailbox operation, credential lookup, expiry/revocation checks, source grants, destination authorization and resource checks occur in the same database transaction as the operation. A committed revocation affects subsequent transactions on already-open connections. An in-flight operation that took its database snapshot before revocation may complete; revocation does not retract data already read or messages already committed. Listing tools repeats credential checks as well.

The envelope keeps the owning `sender` principal and adds `sender_service`, set only by credential authentication. Old/operator-authored messages deserialize with no sender service. The payload cannot supply either identity. Service retry keys are namespaced internally by owner and source service with a digest of the supplied key. The request hash also binds service identity. Credential rotation for the same source preserves retry identity; another source and operator sends have independent namespaces. Operator receipt hashing remains compatible with migration 0004. Trusted operator code must not deliberately use the reserved `service:` key prefix.

These scopes protect bridge operations, not the underlying files against the OS owner. A hostile process with the same account and access to state/credential files remains outside the threat model; native sandbox isolation is still necessary.

## Transport and operational limits

Use the SDK's stdio JSON-RPC codec and sink/stream transport, with a 128 KiB inbound frame bound. Malformed or oversized frames close the connection. Initialize within ten seconds; at most eight tool handlers execute concurrently per connection, with ten-second call deadlines. Mailbox quotas and response pagination apply independently. This is a local subprocess transport, not a network rate-limiting or public-server design. Slow-client output flow control remains the SDK transport's responsibility.

A timed-out send can have committed. Clients must reuse its idempotency key when retrying. Task-augmented MCP calls are rejected; no native task receipt is fabricated. Successful tools return structured content matching their Rust schema; operational failures are typed bridge errors, while unknown tools and invalid schemas are MCP errors.

The SDK can emit raw frames in debug diagnostics. The CLI's subscriber filters out dependency targets even under `RUST_LOG=trace`, allowing bridge-owned events only. Embedders of `bridge-mcp` must apply equivalent log filtering. JSON-RPC stays on stdout; fixed safe CLI errors go to stderr. No prompts or credentials are intentionally logged.

## Provisioning and verification

Existing private state, registered services, workspace and read/message grants are prerequisites for issuance/serving. `bridge init --config FILE` now supplies atomic operator provisioning: it creates only new workspace/service identities and read/message grants, with no execution/artifact authority. Configuration supplies paths, identities and service names. An existing identity/root conflict rolls back the complete registration/grant set; rerunning setup cannot restore a revoked grant. Database migrations and private-directory creation occur before provisioning and may remain after a failed setup.

`bridge doctor --config FILE` validates that configuration and performs a bounded real subprocess handshake/tool listing. Its readiness result is explicitly scoped to the local mailbox, not native execution or ChatGPT connectivity. The standalone `mailbox_roundtrip` example demonstrates CLI provisioning and two real SDK clients; its settings are external JSON configuration.

Tests use real SDK clients over duplex streams and a real `bridge` subprocess over OS pipes. They cover typed tool discovery/calls, persisted message exchange, attribution, retries, scope rejection, expired/revoked credentials, live revocation, private token files, malformed/oversized frames and log redaction. Native Codex and ChatGPT acceptance remain unverified.
