# Local operator tasks

This workflow runs the real Codex harness using its existing model, tools, instructions, sandbox and approval configuration. It is a local administration interface, not a remote MCP execution endpoint. Supported runtime: Linux, Codex 0.173.0. Local scope does not promise that Codex cannot read outside the project: its native permission configuration remains authoritative. The bridge still pins its own workspace routing and artifact access. Unrestricted/unknown native sandbox variants are rejected.

Copy `local-agent.json`, `local-first-task.json` and `local-followup.json` to an operator-controlled directory. Set the workspace path and choose new UUIDs for the owner, workspace, service and new bridge session. The session UUID in the first request is a new bridge identity, not an existing native Codex thread ID. All config paths except a bare Codex executable name resolve relative to the config file.

```sh
bridge local init --config /path/to/local-agent.json
bridge local start --config /path/to/local-agent.json --request /path/to/local-first-task.json
```

`init` grants read/execute access to that one configured agent/workspace. Repeating initialization cannot overwrite registrations or restore revoked grants. State directories are private. `start` creates the native thread, commits the bridge mapping and task receipt, prints their IDs, then executes the first task on the same connection. This is necessary because this Codex build does not persist an empty thread's rollout when its app-server exits. There is no standalone create-and-exit command claiming an empty native session is resumable.

`start` is an attached operator worker, not a background daemon. Its initial receipt is flushed before `turn/start`; completion is another JSON line. Do not kill it merely because a receipt appeared. An exact retry returns the persisted task state without resubmitting the native turn. Reusing its session ID with a different first-task key is rejected. If the connection dies between session creation and the first durable native turn, inspect/reconcile rather than assuming it can be replayed.

After completion, replace `parent_task_id` in the follow-up file with the actual task ID. Its session ID must match the original bridge session. The native thread mapping is retained in SQLite.

```sh
bridge local submit --config /path/to/local-agent.json --request /path/to/local-followup.json
bridge local run --config /path/to/local-agent.json --task TASK_UUID
bridge local inspect --config /path/to/local-agent.json --task TASK_UUID
```

`submit` returns a persistent receipt without contacting Codex. `run` executes only that explicitly selected queued task. The timeout begins at submission, including time waiting in the queue. Run it promptly; expiry never silently extends the deadline. `inspect` works from a separate process and returns persisted status/result. No complete native conversation history is copied into bridge storage.

Native review requests appear in the existing local review commands:

```sh
bridge approvals list --state /path/to/state/bridge.sqlite --principal OWNER_UUID --task TASK_UUID
bridge approvals respond --state /path/to/state/bridge.sqlite --principal OWNER_UUID --task TASK_UUID --id REQUEST_UUID
bridge local cancel --config /path/to/local-agent.json --task TASK_UUID
```

Native `never` remains `never`; the bridge cannot manufacture a callback for a native policy rejection. Review decisions require an interactive local terminal. Local native automatic reviewers retain their native behavior; the bridge does not assert human review for them. Cancellation is durable intent until native interruption is confirmed.

The worker holds an exclusive lock on its state database during recovery and execution. A second runtime for that database fails immediately. Inspectors, submission and cancellation remain usable. This does not lock other state databases or unrelated native clients: use bridge-created sessions exclusively through this workflow while they are active. External session import/handoff remains unsupported.

After a lost connection/restart, the task remains reserved for reconciliation:

```sh
bridge local reconcile --config /path/to/local-agent.json --task TASK_UUID
```

This checks a bounded native history window for the exact recorded turn. It never matches by prompt/timestamp, fabricates completion, or resubmits a task. Missing native identity, missing terminal evidence, or unsupported history keeps the uncertainty unresolved. Results currently report `changes_complete: false`; automatic native artifact/diff discovery is still pending. Explicit snapshots can be attached and downloaded through the [artifact workflow](local-artifacts.md). ChatGPT HTTP/OAuth and remote task tools remain unavailable.


To add a new local execution agent to a workspace already provisioned for mailboxes, retain its owner, workspace ID, root and state path, choose a fresh agent service ID, then run `bridge local init --config FILE --existing-workspace`. This verifies the stored root identity and adds read/execute grants only for the new agent. It neither overwrites existing services nor restores revoked grants. Omit the flag for a fresh workspace.
