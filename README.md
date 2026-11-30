# Osmosis — Agent Harness Bridge

Move context, tasks, messages, and artifacts between services while preserving each service's native behavior. ChatGPT → local Codex → ChatGPT is the first integration, not the boundary of the core design.

The primary workflow is to discuss a project in ChatGPT, send a deliberate context handoff to a Codex thread, retrieve its work, and send follow-up instructions to the same thread. Controlling an existing terminal is not required.

**Status: implementation specs drafted. No bridge implementation exists yet.**

- [ARF roadmap](.arf/roadmap.arf): nine dependency-ordered implementation specs.
- [Service contracts](.arf/specs/service-contracts.arf): service-neutral adapters, context bundles, and typed envelopes.
- [End-to-end acceptance](.arf/specs/real-end-to-end.arf): real ChatGPT/Codex workflow and evidence requirements.

- [Feasibility report](docs/feasibility.md): supported interfaces, overlap, limitations, and implementation gates.
- [Architecture decisions](docs/adr/0001-service-neutral-bridge.md): proposed boundaries and contracts.
- [Threat model](docs/threat-model.md): authorization and isolation requirements.
- [Validation record](docs/research/2026-11-30-validation.md): observed local evidence and remaining experiments.

Planned stack: Rust, Tokio, MCP, SQLite, Serde, Clap, Tracing, and Nix. The eventual CLI is `bridge`. Installation, executable configuration examples, Makefile, CI, and the Cargo workspace belong to the implementation phase; commands described in the design are not currently available.

Connect the harnesses. Do not replace them.

Validate the plans with the current local ARF CLI (the installed `arf` may still be the older version):

```sh
~/dev/arf/target/debug/arf --project ~/dev/osmosis check
```

The specs are drafts. Native runtime/sandbox compatibility, approval variants, mailbox credential scoping, OAuth provider selection, and ChatGPT/tunnel access remain explicit integration questions. Structural validation does not establish runtime correctness.
