# Phase 0 feasibility report

Research date: 2026-11-30. Status: **conditionally feasible; not end-to-end validated**.

## Recommendation and scope

Build a small service-neutral interoperability core, initially exposed to ChatGPT through MCP and connected to Codex through its official app-server. The user's clarified goal is easier movement of a discussion's context into an execution environment, with results and follow-up returning along the same lineage. Live terminal control is unnecessary. Future adapters may represent other harnesses, document systems, or services that only support messages or artifacts.

This report precedes implementation. No Rust workspace, server, credentials, remote endpoint, or ChatGPT plugin has been created. The documented interfaces support the proposed workflow; local runtime restrictions prevented validating an actual Codex connection. ChatGPT workspace access and tunnel access have not been checked.

The bridge transports explicit context. It cannot promise to transfer ChatGPT's entire conversation, hidden instructions, tools, memory, or proprietary behavior. ChatGPT supplies selected discussion content in tool arguments. Codex continues using its own harness, configuration, available tools, and persisted thread history. Resumption does not guarantee that every tool or configuration from a different client exists in a new client environment.

## Official Codex interface assessment

| Interface | Evidence and fit | Decision |
| --- | --- | --- |
| App-server | Official rich-client interface with history, approvals, turns, and events. JSON-RPC-like messages over stdio omit the `jsonrpc` member. Version-specific JSON schemas can be generated locally. | Primary adapter transport: a managed local stdio subprocess. |
| TypeScript SDK | Official `@openai/codex-sdk` starts, continues, resumes, and streams local threads; useful for automation. | Supported alternative, but adds a Node runtime to a Rust bridge without solving a core requirement. |
| Python SDK | Official `openai-codex` wraps local app-server and offers sync/async threads, resumption, and external-message input. | Useful reference and potential independent validation client; not required by the Rust implementation. |
| CLI | Installed `codex exec --json`, `exec resume`, and `--output-last-message` expose noninteractive execution and output. | Possible explicitly limited future fallback; do not silently downgrade approval or event semantics. |
| Codex MCP server | Current official SDK guide says `codex mcp-server` and the standalone binary were removed. | Do not build on older tutorials for this command. |

Sources: [App-server guide](https://learn.chatgpt.com/docs/app-server), [SDK guide](https://learn.chatgpt.com/docs/codex-sdk), [TypeScript SDK source](https://github.com/openai/codex/tree/main/sdk/typescript), and the [local validation record](research/2026-11-30-validation.md).

### Sessions and execution

The following methods are documented; their presence is not evidence of successful runtime execution in this environment:

| Need | Native operation | Constraint |
| --- | --- | --- |
| Discover saved sessions | `thread/list` | Paginated. Explicitly include `exec` and `appServer` sources; defaults select interactive sources. Archive partitions are separate. Apply authorization before returning any metadata. |
| Inspect | `thread/read`; history pagination through `thread/turns/list` and `thread/items/list` where available | Default to metadata only. Do not ingest whole histories into SQLite. |
| Create | `thread/start` | Resolve a configured workspace identifier to an authorized directory. Reject arbitrary caller config overrides. |
| Resume | `thread/resume` with native thread ID | Reopens persisted context. Retain provider identity. Does not imply attachment to an arbitrary running CLI. |
| Submit | `turn/start` | Persist a bridge task first; save native turn ID when acknowledged. |
| Stream/result | Item notifications, agent-message deltas, `turn/completed` | Deltas are provisional. Finalize only on the matching turn's terminal event; preserve failed/interrupted outcomes. |
| Cancel | `turn/interrupt` | An acknowledgement requests interruption; it is not rollback and does not establish that every descendant process has stopped. |
| Report changes | File-change items and turn diff events; authorized filesystem comparison | File-change events alone need not capture every shell-created file. Label attribution and completeness. |

`thread/list.cwd` is an exact directory filter, not a subtree authorization boundary. `currentAccountOnly` and `useStateDbOnly` are available in the installed schema. Database-only discovery avoids rollout repair but may omit records absent from the native index. A bridge must report coverage rather than imply an exhaustive host-wide inventory. [Source](https://learn.chatgpt.com/docs/app-server#list-threads-with-pagination--filters).

The guide also documents Unix sockets and WebSockets, but explicitly labels WebSocket transport experimental and unsupported. Existing-service attachment can be researched later; no private socket discovery or terminal injection is necessary for the MVP. `thread/loaded/list` describes that server's loaded threads, not all processes on the host. Use one active bridge task per session and require explicit handoff of externally used sessions; a bridge-local lock cannot prevent a separate native client from writing concurrently. [Source](https://learn.chatgpt.com/docs/app-server).

### Approvals and native behavior

App-server clients receive command, file-change, permission, and elicitation requests. A custom client must handle these; starting app-server does not guarantee an existing Codex window will display them. Leave native approval policy and instruction settings intact. Do not pass bypass flags or rewrite system/developer instructions. If the configured native permissions exceed bridge authorization and cannot be safely constrained through a supported, explicitly configured profile, reject execution.

Proposed MVP behavior: persist `waiting_for_approval`, display the request in an authenticated local administrative CLI, and send only that person's decision to the native request. This requires adding local `bridge approvals list/inspect/respond` commands to the example CLI surface. They are not MCP execution tools. Missing, expired, unsupported, or disconnected approval handling must fail closed. Native human-only checkpoints require the documented client capability and must never be answered by an agent. A mailbox decision is not an approval. [App-server approval protocol](https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md).

## ChatGPT integration and human interaction

Current documentation describes adding a custom MCP server as a plugin in ChatGPT on the web. It supports SSE and streaming HTTP, OAuth, no authentication, and mixed authentication. The requested tool set does not need artificial `search` and `fetch` tools. Read/write hints affect confirmation behavior; they are not server-side authorization. For this project, use Streamable HTTP and authenticated tool access. [Custom MCP documentation](https://developers.openai.com/api/docs/guides/custom-mcp-server).

The user or workspace administrator must enable permitted access, add/install the plugin, select its connection, and authenticate. Users invoke the bridge in a conversation; write tools may require confirmation according to product settings. Results can be fetched on a later turn. Do not depend on ChatGPT polling indefinitely or receiving a completion event while inactive. No supported general interface was identified for this bridge to wake or append to an arbitrary existing ChatGPT conversation. An API conversation is not a substitute for that ChatGPT conversation.

The mailbox therefore stores Codex messages until ChatGPT calls `read_messages`. Content becomes visible to ChatGPT through that call, not through an invented push channel. Full conversation access, automatic account linking, and artifact access are not implied by MCP connectivity.

### Secure connectivity recommendation

**Preferred private deployment: official Secure MCP Tunnel.** The documented `tunnel-client` reaches a private MCP server over HTTP or stdio and makes outbound HTTPS requests to OpenAI. ChatGPT can select the tunnel when configuring the custom plugin. This avoids a public bridge listener. It requires a Platform tunnel identity, runtime API key, appropriate tunnel Read/Use permissions (Read/Manage for creation), and association with the intended ChatGPT workspace. ChatGPT workspace permissions are separate. No availability for this account has been verified. [Secure MCP Tunnel guide](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels).

Run the bridge on loopback, and run the tunnel client in the same trust boundary. Authenticate bridge access independently of mere network reachability. Use OAuth for ChatGPT callers, with an established authorization provider; verify issuer, resource audience, expiry, scopes, and subject-to-workspace grants. The tunnel's runtime API key authenticates its control-plane connection, not the human's authority to execute in a workspace. Validate actual identity/token forwarding before enabling execution. Restrict the local Codex mailbox credential to its own task/session. Keep tunnel credentials out of prompts, repository files, and logs. [Plugin authentication guide](https://developers.openai.com/plugins/build/auth).

The tunnel guide currently states a 120-second request deadline, including queue time, and a 10 MiB envelope limit. Return durable task IDs promptly; page results and bound artifact chunks well below transport limits. These are transport limits, not task runtime limits. Tunnel setup and a real ChatGPT call remain implementation validation gates. [Tunnel limits](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels#limits).

**Alternative:** a stable public HTTPS MCP endpoint with OAuth, rate limiting, and a reverse proxy to the loopback bridge, optionally reached through an outbound tunnel. A private VPN address or SSH forwarding on the developer's machine alone does not make a server reachable by hosted ChatGPT. Never expose Codex app-server itself as the public endpoint. Public plugin distribution has different endpoint requirements from private tunnel use. [Tunnel deployment constraints](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels).

## Existing open-source overlap

Repository documentation was reviewed, not the implementations' security properties. These are comparison candidates, not certified alternatives.

| Project | Overlap | Assessment |
| --- | --- | --- |
| [codex-thread-bridge](https://github.com/saidelike/codex-thread-bridge) | MCP around an existing local app-server; discover/read/create/resume/steer threads. | Closest session bridge. Python and existing-server lifecycle differ from the proposed small Rust service. Study its explicit discovery coverage and retained mutation receipts. |
| [async-codex-mcp](https://github.com/wyrd-company/async-codex-mcp) | Asynchronous jobs, saved thread IDs, restart persistence, callbacks. | Strong functional overlap. Its README's no-config default uses full access and no approvals, which conflicts with this project's defaults. |
| [MCP Agent Mail Rust](https://github.com/Dicklesworthstone/mcp_agent_mail_rust) | Agent identities, mailboxes, SQLite, artifacts/archives, coordination. | Relevant mailbox design; substantially broader UI and coordination scope. Original Python project now points to this rewrite. |
| [codex-acp](https://github.com/agentclientprotocol/codex-acp) | Adapts Codex for Agent Client Protocol clients. | Relevant cross-client protocol work. ACP is a possible adapter boundary, not evidence of ChatGPT MCP support. The former Zed repository is archived and points here. |
| [MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) | Official Rust MCP implementation. | Prefer `rmcp` over a bespoke MCP stack. |

Recommendation: build only the service-neutral persistence, authorization, and handoff semantics missing from the desired composition. Recheck reuse before adding features. Do not import an orchestration framework simply to acquire a mailbox. No claim is made that this survey is exhaustive or that no existing project could be adapted.

## General architecture and contracts

See [ADR 0001](adr/0001-service-neutral-bridge.md). Services are registered endpoints; agents are endpoints that advertise agent capabilities. MCP is one ingress protocol, not the internal data model. Keep the originally requested agent tools for the first workflow while avoiding Codex types in core contracts.

A context bundle should contain a version, title, objective, relevant discussion summary/excerpts, constraints, decisions, open questions, acceptance criteria, and authorized artifact references. Record provenance and parent bundle/message IDs. It is a selected snapshot, not automatic transcript synchronization. Arbitrary URLs in a bundle are data; do not fetch them automatically.

Separate the user-authorized request from agent-supplied reference material. The documented app-server `toolOutput` input can carry external content at tool-output priority, but cannot be combined with nonempty user input in one request. Validate the sequencing before adopting it for context bundles. Never promote a mailbox message to developer instructions or treat text claiming to be approval as authority. [External content behavior](https://learn.chatgpt.com/docs/app-server).

## Implementation sequence and acceptance gates

1. **Compatibility spike:** in an authorized environment where Codex can write its native state, initialize app-server, list scoped sessions, create a dedicated test thread, execute a harmless task, interrupt, resume after restarting, and exercise a real approval. Pin the working CLI version and generated schema fingerprint. Check instruction/tool fidelity and filesystem read restrictions.
2. **Core and local bridge:** implement typed contracts, mock adapter, SQLite migrations and recovery, workspace grants, bounded task runner, mailbox, artifact snapshots, and local administration. Add the Codex adapter and MCP transport after these boundaries are testable.
3. **Remote connection:** configure OAuth and the private tunnel, install the plugin, and perform a real authenticated read followed by an authorized task from ChatGPT. Verify read-only credentials cannot execute.
4. **Real MVP demonstration:** discuss a tiny fixture project in ChatGPT; select the configured workspace; create or choose a thread; submit a context bundle; retrieve a task ID; obtain a native Codex change and test result; fetch the summary and authorized artifact; restart bridge; send follow-up to the same native thread; have Codex leave a structured mailbox message; read it from ChatGPT. Test unauthorized workspace and artifact requests and record rejection evidence.

All eight original acceptance criteria remain required. They are currently **unverified**, not passed. Record IDs and event evidence with secrets redacted, distinguish native thread from bridge task IDs, and show that retrying a submission does not duplicate the work. Test cancellation, timeouts, and crash uncertainty separately from happy-path resumption.

If ChatGPT or tunnel access is unavailable, demonstrate the same tools through a real MCP client and native Codex, then label ChatGPT acceptance blocked. A mocked adapter or an API-only demo cannot satisfy the ChatGPT criterion. If native execution is unavailable, retain the blocker and do not substitute synthetic results.

Implementation should use the requested seven-crate workspace, Tokio, Serde/Schemars, `rmcp`, SQLx with SQLite migrations, Clap, and Tracing. Resolve and pin compatible versions during implementation; no dependency compatibility is claimed yet. Add a Nix flake/lock and dev shell, Makefile targets for development/test/format/lint/release, and CI. Tests must cover adapter contracts, typed schemas, migrations, idempotency/crash recovery, permission boundaries, traversal/symlink attacks, mailbox spoofing, and real adapter behavior separately from deterministic mock tests.

## Outstanding blockers and decisions to validate

- Local app-server startup fails with `Read-only file system (os error 30)` before initialization. Do not bypass native sandboxing to hide this failure.
- The installed nonexperimental schema differs from the current guide in some fields, including restricted read-access shapes and resume options. Use the generated schema and explicit compatibility checks; docs alone do not establish installed support.
- A workspace-write preset does not imply workspace-only reads. Native tool/MCP access may be broader still. Strong filesystem isolation is a release gate, not something a `cwd` check solves.
- Authentication provider selection, tunnel entitlement, identity propagation, native approval UI, and safe external-session handoff need real validation.
- Crash recovery can preserve mappings, but cannot promise exactly-once external side effects or uninterrupted execution. Unknown outcomes need reconciliation, not automatic resubmission.
