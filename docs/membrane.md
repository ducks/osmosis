# Osmosis as a project membrane

Direction agreed during the 2026-12-16 review. Binding discovery and local task-result publication are implemented; general synchronization and live hosted notifications remain planned.

Connect a project once and keep selected context current across the services used to discuss, execute and inspect work. Each service retains its native interface, instructions, history and permissions. The mailbox is durable transport underneath this experience.

## Next demonstrable slice

A user configures one project subscription, starts a local Codex task, and receives its terminal result through the configured destination without manually composing a message. Publication survives a bridge restart. A supported hosted subscription can notify ChatGPT to fetch the result; when that path is unavailable, the update remains available on demand and the UI/diagnostics say so.

This slice uses local operator execution. Remote task submission and stronger remote isolation remain a separate milestone. The existing stdio tunnel does not deliver events, and the HTTP event path still needs live callback validation. Implementing durable publication alone must not be described as automatic ChatGPT processing.

## Implementation sequence

1. **Discover the connection binding (implemented 2026-12-17, display names deferred).** The new `get_connection_info` tool implements the scoped IDs and capability portion. It returns the permitted workspace, inbox, configured peer and actual update capabilities. Useful display names remain a follow-up. Derive scope from authentication; do not expose a global registry. Remove the need to copy UUIDs into chat. Account for read-only storage backends explicitly.
2. **Configure a project subscription (implemented locally 2026-12-18).** Store an operator-authorized source service/workspace, destination, enabled event types and bounded publication settings. Names, endpoints and routing live in external configuration. Keep project routing distinct from expiring transport callback subscriptions. Registration grants no new permissions; disabling routing stops future publication.
3. **Persist task-completion hooks (implemented locally 2026-12-18).** Commit an outbox record atomically with each authorized terminal task transition, including reconciliation and pre-dispatch expiry. A bounded worker publishes a typed result/status through existing mailbox grants, using a stable idempotency key. SQLite mailbox insertion and its publication receipt now commit atomically, so no committed send exists without its receipt; the stored request retains stable retry identity. Publication failure cannot undo task completion. Recheck grants and subscription state before publishing; expose backlog, retries and stopped delivery.
4. **Verify hosted notification.** Reuse the existing `message.created` delivery machinery where supported. Validate the actual HTTP/authentication/callback route independently of the working stdio route. Record callback receipt separately from ChatGPT fetching or processing the result. Never automatically create a return task or reply loop.
5. **Demonstrate recovery.** Complete a fixture task, retrieve the published result, restart at publication boundaries, and verify one logical update and preserved task/session lineage. Exercise revocation and subscription disable. Record live hosted evidence separately from simulated callbacks.

The first hook publishes a bounded summary and only authorized immutable artifact references. It does not export raw native transcripts, infer complete file changes, or label bridge-generated updates as Codex-authored mailbox calls. Unknown outcomes remain explicit; they are not terminal success notifications.

## Beyond the first hook

Add revisioned project state and an authorized changes-since cursor so reconnecting consumers can catch up without rereading an inbox. Hook adapters can later supply artifact changes or explicit decisions. Define source identity, ordering, conflict handling and retention before adding bidirectional updates; avoid silently overwriting concurrent decisions. Use stable event identity and origin tracking to prevent echo loops.

Automatic context delivery never supplies execution authority or human approval. The membrane carries selected information across existing boundaries; it does not erase those boundaries.

## Evidence and existing components

- Hosted bidirectional messaging: `docs/research/2026-12-16-chatgpt-mailbox-roundtrip.md`.
- Native task completion/recovery: `crates/bridge-store/src/tasks.rs` and `crates/bridge-adapter-codex/src/worker.rs`.
- Local orchestration: `crates/bridge-cli/src/local.rs`.
- Durable message delivery and subscriptions: `crates/bridge-store/src/events.rs`, `crates/bridge-mcp/src/events.rs`, ADR 0008.
- Backend capability contracts: ADR 0011. New hook persistence operations require explicit capability declarations and unsupported defaults.

Implementation and operator limits: `docs/adr/0012-project-result-publication.md` and `examples/project-updates.md`. Store failure tests and the two-turn native CLI fixture validate local publication; the live hosted notification trial remains next.
