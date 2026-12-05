# ADR 0008: Opt-in mailbox events for hosted ChatGPT Work

Status: implemented locally; live ChatGPT subscription remains unverified.

## Evidence and correction

The official MCP Events guide documents external events delivered to a subscribed ChatGPT Work chat, followed by execution of the user's saved instructions. Work on the web is supported; this is not limited to a local desktop installation. Ordinary Chat mode is not listed. Our earlier conclusion that hosted ChatGPT had no supported event-driven ingress was too broad.

Source, checked 2026-12-04: https://developers.openai.com/plugins/build/mcp-events

This does not expose arbitrary ChatGPT history, subscribe Osmosis to all chat messages, or permit posting into any chat by ID. A user first connects the plugin and creates a subscription in a supported Work chat. The account/workspace controls still apply. A successful webhook receipt is not evidence that ChatGPT has completed work.

## Decision

Extend the authenticated HTTP mailbox with draft `events/list`, `events/subscribe` and `events/unsubscribe`. One event, `message.created`, is filtered by workspace and recipient, both bound to the existing credential. A notification carries only message/inbox IDs. Content remains behind the existing permission-checked read tool. Replies use the normal message API; notifications cannot grant execution or approval authority.

rmcp 1.7 supports custom request dispatch, but its typed server capabilities do not include the draft `events` field. A narrow HTTP initialization-response adaptation advertises `events: {}` when explicitly enabled. Other protocol handling remains in rmcp. This adaptation is tested through the real HTTP router. Stdio never advertises events. MCP 2.0 HTTP is not implemented in this increment.

Subscriptions and delivery progress persist in SQLite. Identity is deterministically derived from the configured OAuth issuer/subject, local mailbox credential, callback URL, event name and typed canonical arguments. Refresh retains progress and fences old delivery acknowledgments. Replacement signing secrets overlap for 60 seconds. Default lifetime is one hour, maximum 24 hours; a requested shorter lifetime is respected. A null lifetime receives the finite default. Expired subscriptions are removed during provisioning. There is no replay cursor API; new or expired-and-recreated subscriptions start at the current inbox sequence. Existing mailbox messages remain readable.

One worker in `bridge serve --http` checks SQLite once per second and delivers one due event per iteration. This is local queue polling, not model polling. A 30-second database claim lease prevents simultaneous claims by multiple workers. Delivery attempts use stable event IDs, fresh signatures and bounded exponential retry delays. Five attempts maximum; permanent client errors including 410/413 stop the subscription. Redirects are not followed. Stopped subscriptions require unsubscribe and a new subscribe; refresh alone does not restart them. In-flight callbacks can outlive an unsubscribe made through another process, but stale acknowledgments cannot recreate a subscription or advance a refreshed one.

## Security

Events are disabled unless the operator configures an exact callback hostname allowlist. Callbacks require HTTPS on port 443, no userinfo or fragment. DNS is resolved and validated on each request; all addresses must be public. The client pins the validated addresses while preserving TLS hostname verification and disables proxy inheritance, redirects and connection reuse. Both verification and delivery use this transport, bounded to ten seconds and a 4 KiB response. Callback URLs, signing secrets and message bodies are never logged.

Before saving a subscription, verify a fresh signed challenge with a constant-time response comparison. Standard Webhooks signatures use established HMAC-SHA256 and Base64 crates. Secrets require the whsec_ prefix and 24–64 decoded bytes. Signing is checked against an independently generated vector. The private SQLite database stores callback secrets; it is not encrypted at rest. State backups must receive the same protection as credentials.

Recheck the local credential and workspace grants before every claim and every subscription operation. Changing the configured OAuth identity or mailbox credential isolates old subscriptions. OAuth access-token introspection authorizes requests; it is not a background token-revocation feed. To stop delivery immediately, unsubscribe or revoke the local mailbox credential/grants. An already transmitted callback cannot be recalled. The pending subscription expires if it is not refreshed.

Keep audit records for subscription changes, attempts, receipt, retries and terminal failure without payloads or secrets. Only 32 active subscription records per binding are allowed. Agent replies can cause additional events; the user-defined workflow must restrict reply types and correlation IDs to prevent feedback loops. Events do not automatically dispatch native Codex tasks.

## Validation limits

Tests cover real SQLite persistence, renewal, rotation, restart, inbox filtering, expiry, revocation, unsubscribe races, duplicate identities, stale claims, retry budgets, callback policy and signing. The real HTTP router is tested for capability advertisement and event discovery. A deterministic callback receiver substitutes for ChatGPT; production transport separately rejects loopback destinations. Live TLS callback verification, actual plugin discovery and a response from ChatGPT are still required to claim end-to-end interoperability.
