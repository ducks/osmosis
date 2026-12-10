# Native Codex mailbox trial — 2026-12-03

## Outcome

A real Codex 0.173.0 model turn read project context from Osmosis through native MCP. It attempted to reply through `send_message`, but Codex rejected that write because it required approval and this noninteractive run used approval policy `never`. The trial therefore failed its full round-trip check and exited nonzero.

The native error was:

```text
MCP tool call requires approval, but approval policy is never
```

This proves context delivery to an actual Codex harness, beyond the earlier SDK-only clients. It does not prove a successful native reply or the original ChatGPT/Codex MVP.

## Method

The `mailbox_roundtrip` example now has explicit `--codex` and `--workspace` options. The default remains an SDK-only demonstration. The native path provisions a context-sender mailbox and a Codex mailbox using normal CLI commands, then sends synthetic JSON-parser project context through MCP. It adds a random marker to that stored context. The native prompt supplies routing IDs and workflow instructions, but not the context or marker.

Codex is invoked through the official `codex exec --json` interface with stdin for the prompt. Per-invocation `-c` settings add only the Osmosis stdio server, its command/arguments, required startup and its two enabled tools. No model override, configuration reset, trust override, sandbox override or approval-policy override is supplied. The integration uses the documented [Codex MCP configuration](https://developers.openai.com/codex/mcp#connect-codex-to-an-mcp-server). The existing native harness retains its own instructions, configuration, tools and native state.

The native prompt requests only mailbox operations, no shell commands or file edits. This instruction is not presented as an OS sandbox guarantee. The bridge's execution adapter/worker remains disabled; the native CLI is explicitly launched by the operator's demonstration command, not by an MCP `delegate_task` call.

The runner bounds duration (default 180 seconds, allowed range 1–300), stdout (2 MiB) and stderr (1 MiB). Timeout/output-limit failure terminates its isolated Unix process group. It stores current-run native events and stderr in private files and a reduced evidence summary without prompts. Once the native trial starts, both credential revocations are attempted on success or failure. No uncertain native invocation is retried automatically.

## Actual run

```sh
target/debug/examples/mailbox_roundtrip \
  --bridge target/debug/bridge \
  --config examples/native-codex-mailbox-demo.json \
  --out /tmp/osmosis-native-mailbox-approved.rjF1J1/run \
  --codex codex \
  --workspace /home/urho/dev/osmosis
```

The first restricted attempt failed before starting a native thread because the environment made Codex's state directory read-only. The actual model trial above was explicitly approved outside that restriction. It used native thread `01a23d4f-35e3-7c50-8a65-bd0d1605d390`.

Observed native event sequence:

1. Thread and turn started.
2. `osmosis.read_messages` completed successfully.
3. `osmosis.send_message` failed with the approval error above.
4. Codex reported the block and completed the turn without fallback commands.

Inspection of the captured send attempt verified that its arguments contained the marker supplied only in mailbox context, matched the original parent message ID, and preserved the correlation ID. This is evidence of context use, not evidence of a completed send. SQLite contained exactly the original SDK-authored message and no Codex reply. Both issued credentials had revocation timestamps.

The reduced recorded fixture retains native event kinds/statuses/error wording while removing real identity, arguments, tool results, model text and usage. Tests distinguish failed allowed tools from unrelated native actions and ensure model text claiming success cannot substitute for completed tool events. The validator requires actual completed reads and sends plus the persisted reply, marker, attribution and lineage before reporting a successful exchange.

Raw native events and stderr remain only in the private temporary run directory, not the repository. That path is evidence from this run, not a stable distributed artifact.

## Next boundary

The approval block is expected native behavior and remains intact. Completing the reply requires an explicit supported approval path; the bridge must not quietly force tool approval, alter policy, or relabel writes as read-only to pass the demo. Native execution permissions, durable human approvals, queued task dispatch/resumption and remote ChatGPT integration remain outstanding.

All 65 workspace tests, formatting, strict Clippy and release compilation passed after adding native evidence validation. The default SDK-only demonstration was rerun separately to verify that native execution remains opt-in.
