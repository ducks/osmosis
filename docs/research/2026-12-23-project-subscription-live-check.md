# Live project subscription check

The user authorized configuring Osmosis itself as the first subscribed project and running a small read-only native trial.

## Setup and result

The existing private mailbox database already registered the Osmosis repository as a workspace, with ChatGPT and Codex mailboxes but no execution agent. `bridge local init --existing-workspace` added a fresh local agent after checking the existing owner and filesystem root identity. Existing mailbox identities and credentials were retained. A private database backup preceded setup; configuration and credentials remain outside the repository.

The `osmosis-task-results` route sends future terminal results from that agent to the existing ChatGPT inbox. A real Codex 0.173.0 task was asked to read only README.md and return a three-bullet summary. Its native result was persisted as `succeeded`; the local command's publication pass stored one bridge-generated result on its first attempt, with no manual send_message call.

| Evidence | Value |
| --- | --- |
| Task | `4a4f24de-5569-4f58-875f-bb01bdbc31e9` |
| Bridge session | `dfed8455-af53-474a-844d-da1522913c14` |
| Published message | `fa1e9566-662f-484d-b8d4-c5aea0d87143` |
| Correlation | `8a5999c4-2422-467f-aa10-6a209dae9901` |
| Result marker | `Osmosis project subscription live check.` |
| Route status | Enabled; one published, zero pending, zero stopped |

A separate CLI process inspected the persisted result. The tunnel readiness check passed. A real connected Osmosis `read_messages` call retrieved the same published message, matching task/session IDs and result text, with exhausted pagination. The message has `sender_service: null`: its text is a native task result published by the bridge/owner, not a Codex-authored MCP send. Reads did not consume it.

This demonstrates native task → automatic local publication → hosted tool retrieval. The summary describes Osmosis's bridging purpose, durable local features and opt-in result publication. There were no artifacts, and native changes were reported incomplete; this is not a complete native action audit or a filesystem-isolation proof.

## Validation and limits

The existing-workspace setup extension passed all 107 workspace tests, formatting, strict Clippy and release compilation. New tests reject wrong-owner/root attachment and ensure registration retries cannot restore revoked execution grants. The native CLI fixture now exercises attaching an agent to a mailbox workspace before automatic result publication.

No remote execution MCP handler, callback subscription, background supervisor or automatic ChatGPT wake-up was enabled. Local task commands publish a bounded batch after completion; `updates run --watch` remains the explicit recovery/retry worker if needed. This run verifies hosted retrieval, not push notification or automatic processing by another chat.
