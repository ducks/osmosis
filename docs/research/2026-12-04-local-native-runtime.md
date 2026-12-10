# Local native task and follow-up trial

## Successful result

The local operator CLI executed a real Codex 0.173.0 task through app-server, persisted its result, then resumed the same native thread from a fresh bridge/app-server process. The follow-up returned the initial verification token even though its prompt did not include it. A third CLI process retrieved the same persisted result from SQLite.

- Bridge session: `ee92fc89-8ed2-475f-93e8-a20cff1f2477`
- Native thread: `01a241b9-674e-7093-995f-63638cd7674a`
- First task: `9efd41c1-2fec-4177-9c55-31357a99b6ce`
- Follow-up task: `5ae4045f-ee4c-4182-84f2-1070f7084dfa`
- Both tasks: `succeeded`; result equality and persisted retrieval verified.

Private trial config, requests and evidence were written under `/tmp/osmosis-local-native-1g5ldosf`. `fresh-evidence.json` records the reduced assertions; temporary files are not required for the reproducible workflow in `examples/local-native-tasks.md`. The prompts requested text-only verification, not software changes. The driver did not collect a complete native action audit, so this report does not infer filesystem isolation or a complete changed-file inventory from the prompt constraint.

Native invocations needed explicit execution approval outside the enclosing agent filesystem restriction because `~/.codex` was read-only there. The bridge sent no native sandbox, approval, reviewer, tool, model or instruction overrides and used the normal native session storage. This external command approval is distinct from a native approval callback.

## Findings from unsuccessful attempts

An initial create-and-exit flow returned a thread ID but no persisted rollout. `thread/read` reported “thread not loaded”; `thread/resume` subsequently reported no rollout. No task prompt had been sent. The final implementation keeps creation and the first turn on one connection and no longer offers that broken standalone creation flow.

Some queued trial tasks expired during the external approval wait. The bridge refused to dispatch them and recorded timeout; subsequent tests submitted immediately before execution. Task deadlines were not extended silently.

An earlier follow-up accepted a native turn but lost stream confirmation. Task `d25a0269-4e18-42cb-a882-e5486606767a` remains `outcome_unknown` with its original session reserved. Exact-turn history reconciliation found no terminal evidence and correctly refused to release or replay it. This historical uncertainty was not overwritten to make the demonstration pass.

The final driver ignores non-authoritative metadata updates for prior turns after resume, while still validating all task/review/terminal identities. A fresh independent two-turn trial then succeeded. A regression fixture emits a prior-turn token-usage notification after resume.

## Scope

This demonstrates real local-operator task delegation, native session continuity, durable results, and mappings across process restarts. It is not a ChatGPT invocation, a live MCP execution call, a completed native mailbox reply, or the original eight-criterion MVP. Native review delivery remains covered by protocol fixtures rather than a live human approval exchange. Local native permission scope is explicit; remote execution remains disabled until its stronger authorization/isolation boundary is implemented.

Official native lifecycle reference: https://learn.chatgpt.com/docs/app-server#start-or-resume-a-thread. Runtime behavior above was verified against the installed executable; the empty-thread persistence finding is empirical for this build.
