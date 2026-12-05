# ADR 0009: Delegate tunnel lifecycle to the official client

Status: accepted

## Decision

Provide `bridge connect chatgpt --config FILE [--check]` as a local administrative command. Use the official tunnel client's managed `runtimes` interface instead of implementing private ChatGPT endpoints, another tunnel protocol, or process supervision. Keep this integration in the CLI; core messages, persistence and adapters remain service-neutral. The installed v0.0.22 command contract was inspected directly.

Configuration names the executable, mailbox, private runtime-key file, profile directory and alias. An existing tunnel ID avoids administrative credentials. Omitting the ID requires an explicit administrative-key file and organization/workspace associations, delegating create-or-reuse to the official client. The administrative credential is never substituted for the runtime credential. Both are passed as file references, not literal values. Issuing service-account keys and validating their tunnel roles remain separate, unimplemented onboarding work.

Before lifecycle changes, probe the mailbox using its real MCP subprocess. Check the native alias and refuse to change a running runtime whose tunnel, command or profile differs. A matching runtime is reused without reconfiguration. Normalize only the exact known missing-alias diagnostic; other failures do not authorize creation. Recheck runtime status after connection. `--check` performs no provisioning or startup.

## Failure and security boundaries

Subprocesses use argument arrays, bounded concurrent stdout/stderr reads, per-call timeouts and kill-on-drop. Raw helper output is never forwarded. Command-string paths passed to the official client are limited to unambiguous ASCII path characters; spaces and shell metacharacters fail rather than relying on an unverified quoting contract. Credentials use the existing private-file checks. Local configuration and helper executables are trusted operator inputs, not agent messages.

The helper owns alias/profile persistence and may retain administrative secret references. Operators protect its state alongside Osmosis configuration. A timeout can leave remote resources or a managed daemon created; inspect the native alias before retrying. The wrapper does not claim transactional remote provisioning, remote rollback, credential rotation, or automatic startup at machine boot.

Readiness reports deliberately keep `runtime_ready` separate from `chatgpt_verified`. ChatGPT app attachment and a hosted mailbox round trip remain required to establish actual connectivity. The stdio binding shares one mailbox identity among all authorized tunnel callers and does not enable MCP Events or native task execution.

## Validation

A CLI integration test uses real SQLite/mailbox provisioning and a deterministic tunnel helper to exercise missing aliases, explicit creation scopes, existing-ID attachment, reuse, mismatch rejection, private-file enforcement, no-change inspection and output redaction. The real installed client and existing personal tunnel passed both inspection and normal reuse. No new remote tunnel or key was created by this increment.
