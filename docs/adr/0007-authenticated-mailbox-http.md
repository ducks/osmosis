# ADR 0007: Authenticated mailbox HTTP ingress

Status: accepted for implementation; live ChatGPT/provider/tunnel validation pending.

## Decision

Reuse the existing mailbox handlers through rmcp's stateless Streamable HTTP service and Axum. `bridge serve --http --config FILE` binds only to loopback, with an explicit Host allowlist and optional exact HTTPS Origin allowlist. The default is 127.0.0.1:8787. Stdio remains available unchanged.

Use an external OAuth authorization server, not a bridge implementation of login, consent, token issuance, or JWT cryptography. The oauth2 crate performs RFC 7662 introspection over fixed operator-configured HTTPS with client authentication. Require active, issuer, subject, resource audience, expiry, bearer type and configured scopes; enforce optional not-before/issued-at timestamps. No token cache: each request is checked again. Responses from introspection are limited to 64 KiB, five seconds and no redirects. Providers without this introspection contract are unsupported in this increment.

A deployment binds one exact issuer/subject to one existing mailbox credential. The client cannot choose an owner, mailbox identity or service registration through OAuth claims or request arguments. Existing storage grants and credential revocation are checked per operation. Separate deployments/configs are required for other identities. Provider token revocation takes effect when introspection reports it; mailbox revocation is local and immediate on the next operation.

Publish protected-resource metadata and OAuth challenges; mark the mailbox tools with OAuth security scheme metadata. The provider must support ChatGPT's authorization-code/PKCE registration flow. Discovery metadata is public; mailbox requests require bearer authentication even on loopback. No cookie authority, query tokens, wildcard origins or forwarded-header trust. Remote connectivity uses the supported OpenAI Secure MCP Tunnel or a separately secured HTTPS proxy. Tunnel credentials do not replace application authorization.

Bound HTTP requests to 128 KiB, responses to 8 MiB, eight concurrent requests and twenty seconds overall. Stateless requests carry no reusable MCP session identifier. Native execution and approvals are not exposed. Agent messages remain inert data.

## Consequences and evidence

This adds two dependencies with substantial transitive HTTP/TLS support rather than maintaining custom OAuth or transport code. Client secrets are read from private regular files, excluded from Debug and errors; logs contain no tokens or request bodies. Deployment operators control endpoints and secrets and are trusted. Same-user malware remains outside this boundary.

Tests exercise the real router, rmcp dispatch and SQLite mailbox using a deterministic verifier, including missing/invalid token, wrong scopes, provider unavailability, Host/Origin rejection, query-token rejection, size limits, tool metadata, mailbox reads and credential revocation. Separate claim tests cover issuer, audience, subject, active, expiry, time and scope validation. These are not a live OAuth provider or ChatGPT end-to-end test. Account provisioning, provider integration, tunnel routing/headers/discovery and a real ChatGPT call remain required before claiming compatibility is demonstrated.
