# Capture and retrieve local task artifacts

Artifact access is a separate grant. Local agent initialization grants read/execute, not artifact export. A host operator can explicitly enable artifact access for one registered service/workspace:

```sh
bridge artifacts set-permission --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --workspace WORKSPACE_UUID --service SERVICE_UUID --enabled true
bridge artifacts capture --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --task SUCCESSFUL_TASK_UUID --path relative/output.txt
```

Capture accepts only a workspace-relative regular file through the existing root-pinned safe-open implementation. It rejects traversal, symlinks, extra hard links, replaced roots, special files, concurrent file changes and oversized files. Limits are 10 MiB per file, 100 MiB and 1,000 snapshots per task. The task must have succeeded. The snapshot and its ID in the task result commit together; the summary and `changes_complete` flag are preserved.

Capture is an explicit export decision, not proof that Codex created the file. It snapshots the file at capture time. It does not scan agent messages for paths, automatically export every changed file, or attribute pre-existing content to a task. Repeating capture of identical bytes at the same task/path returns the existing ID. Changed bytes create another snapshot; earlier snapshots remain immutable.

```sh
bridge artifacts list --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --task TASK_UUID --limit 50
bridge artifacts get --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --id ARTIFACT_UUID --out /destination/new-file.txt
```

List returns metadata and a `next_cursor`; pass it as `--after` on the next call. Download rechecks authorization per chunk, verifies snapshot integrity and the assembled SHA-256 digest, and publishes a new private file without overwriting an existing file or symlink. Temporary output is removed on failure. The output parent must already exist. Neither operation launches Codex or reads a mutable source file.

After capture, `bridge local inspect --config CONFIG --task TASK_UUID` includes artifact IDs in the persistent result. Revoking artifact access prevents later capture/list/download, including retries; it does not erase already-authorized copies:

```sh
bridge artifacts set-permission --state /private/state/bridge.sqlite \
  --principal OWNER_UUID --workspace WORKSPACE_UUID --service SERVICE_UUID --enabled false
```

These are trusted local operator commands, not an authentication API. MCP still exposes only mailbox tools. Automatic native changed-file attribution and remote artifact retrieval remain separate work.
