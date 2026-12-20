# Automatic local task-result publication

Configure a project subscription once. Future terminal tasks for its source service and workspace create durable updates; local task commands attempt to publish them without a manual `send_message` call. Messages are available for ChatGPT to read through the existing mailbox connection. This does not notify or wake ChatGPT through the stdio tunnel.

## Configure

Copy `project-updates.json` to a private configuration directory. Set the existing state path, owner, workspace, source service and destination mailbox. The task mappings and destination must reside in the same database and owner/workspace scope. The state path resolves relative to the configuration file.

Provision the source using `bridge local init`. To add a new destination to that existing workspace, run `bridge updates provision-recipient --config /private/project-updates.json --name "Project results"`. This separate, explicit operator command creates a new mailbox service and read/message grants only; it rejects existing IDs and never restores revoked grants. Skip it when the destination already exists with the required grants. Source workspace read and destination read/message grants must already exist. Artifact references additionally need the source and destination artifact grants at publication and retrieval. Configuration never creates grants. Do not point a route at a project whose results you do not intend to share.

```sh
bridge updates configure --config /private/project-updates.json
bridge updates status --config /private/project-updates.json
```

The route observes future terminal transitions, including tasks already queued/running when it is configured. It does not backfill completed tasks. One active route per owner/workspace/source/destination is allowed, with at most 32 active routes per owner/workspace/source. Route identity and settings are immutable. An exact configuration retry is safe; a changed configuration under the same ID is rejected.

## Run tasks and recover publication

Run `bridge local start`, `run`, `reconcile` or `cancel` normally. Each attempts a bounded publication batch for its configured owner/workspace/source after returning from the task operation, including error paths that persisted terminal state. Publication diagnostics go to stderr; stdout retains the existing task receipts/results. Publication failures never change an already committed task outcome.

For custom mailbox quotas, add this to the local-agent config as well:

```json
"publication": { "max_mailbox_messages": 1000, "batch_size": 100 }
```

All writers for the database must use the same mailbox quota. Defaults match the mailbox server's 1,000-message default. A batch processes at most 100 updates by default (configurable from 1 to 1,000). Remaining pending records require another publication pass.

After a crash or when tasks complete outside those CLI commands, run the publisher:

```sh
bridge updates run --config /private/project-updates.json
bridge updates run --config /private/project-updates.json --watch
```

`run` processes a bounded batch for all routes matching the configured owner/workspace/source; the config's subscription must already exist. `--watch` keeps polling until stopped, and can run under an operator-selected supervisor. It never launches Codex, recovers native tasks, or creates routing. A database failure exits with a sanitized error and retains pending records; a supervisor can restart it. No daemon is installed automatically.

## Delivery semantics

- A terminal task transition and its outbox records commit atomically. Unknown/reconciling outcomes do not produce terminal updates until evidence resolves them.
- Publication and its mailbox receipt commit in one SQLite transaction. Concurrent publishers serialize; a crash cannot commit a message without its receipt. Stable per-update keys also protect retries.
- The message is a bridge-generated `result`, attributed to the local owner with no native `sender_service` claim. It contains task/session IDs, terminal state, bounded summary and completion-time artifact references. It does not export prompts, history, or a complete changed-file inventory. Later artifact capture does not rewrite an already queued update.
- Source and destination grants are checked again inside publication. Permission denial or invalid metadata stops that update. Missing artifact permission stops the whole update rather than silently omitting references. Restoring grants does not replay stopped updates.
- Full mailboxes retry with exponential delay, capped at one hour, for the configured attempt budget (default five). Pending/stopped reasons and counters are visible in `status`. Storage errors roll back the attempt and retain the pending record.
- `published` means stored in the destination mailbox, not processed by ChatGPT or reviewed by a person. Reads remain non-consuming. Existing HTTP `message.created` events can observe these messages, but live hosted callbacks remain unverified.

## Inspect and disable

```sh
bridge updates status --config /private/project-updates.json --limit 50
bridge updates status --config /private/project-updates.json --cursor LAST_CURSOR
bridge updates disable --config /private/project-updates.json
```

Status returns total pending/published/stopped counts and bounded, cursor-paginated delivery metadata without result bodies. It remains available to the local owner after grant revocation. Disable stops pending records atomically and excludes future completions. Already published messages are not recalled. Reapplying the config reports `enabled: false`; use a new ID to opt into future updates again. There is no stopped-update replay or automatic retention/deletion in this increment.

## Validation

`cargo test -p bridge-store --test project_updates --locked` exercises atomic rollback, restart, concurrent publishers, bounded summary text, terminal paths, grant revocation, artifact checks, quota retries and disable. The CLI `local_runtime` test configures a route and verifies automatic publication across two native fixture turns and separate processes. The native peer is an inert fixture, not a real model or a hosted notification trial.
