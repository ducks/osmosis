# Personal mailbox through a private tunnel

This connects the existing stdio mailbox to ChatGPT through OpenAI's official tunnel client. No public local listener or separate OAuth provider is needed. Live ChatGPT discovery and a two-way exchange were verified in the [recorded trial](../docs/research/2026-12-16-chatgpt-mailbox-roundtrip.md). A local doctor alone does not establish hosted connectivity.

## Trust boundary

Dedicate the tunnel to the intended personal workspace. Every caller allowed to use it shares the configured mailbox identity; stdio does not authenticate individual remote users. Do not use this configuration for mutually untrusted users. The scoped credential permits only reading its own inbox and sending to its configured peer. Messages cannot authorize execution. Tunnel traffic passes through OpenAI's hosted service.

Keep only one client instance active for this tunnel. Stop the previous instance before replacement. Revoking the mailbox credential blocks subsequent tool calls, including existing connections.

## Prepare locally

### Repeatable connection command

Once the mailbox and runtime key exist, copy `chatgpt-connect.json` into your private configuration directory and fill in the installed executable paths and tunnel ID. Paths resolve relative to that configuration file. Run:

```sh
bridge connect chatgpt --config /absolute/private/chatgpt-connect.json
bridge connect chatgpt --config /absolute/private/chatgpt-connect.json --check
```

The first command probes the mailbox, reuses a matching running alias or starts it through the official runtime manager, then verifies status. It refuses to modify a running alias whose tunnel, command or profile differs. `--check` never creates or starts a tunnel. Both return a structured report that distinguishes runtime readiness from verified ChatGPT access. Existing running connections are not reconfigured; changing credentials or profile settings requires explicit runtime administration.

For automatic tunnel creation, omit `tunnel_id` and supply `admin_key_file` plus `organization_ids` and/or `workspace_ids` arrays. These are explicit authorization and association inputs. The official client's create-or-reuse operation manages the tunnel and persists its alias. Creation needs an admin key; existing tunnel IDs need only the runtime key. Keys must be private regular files, not literal configuration values. The helper stores secret references in its own configuration. Keep administrative credentials separate from runtime credentials.

This command requires an installed official client (validated with v0.0.22), an existing mailbox configuration, and a runtime key. It does not yet automate binary installation, mailbox provisioning, service-account/key issuance or ChatGPT app creation. Service-account key APIs exist, but their tunnel-role assignment has not been validated here. Do not claim an unattended fresh-account bootstrap. After an interrupted or timed-out provisioning attempt, inspect the native alias before retrying; the wrapper does not roll back or blindly repeat remote creation.

### Initial prerequisites and lower-level commands

Follow the README's local mailbox provisioning steps. Register ChatGPT and Codex services in the same database, with reciprocal send scopes and separate credentials. Use a private configuration directory outside the repository. Set a finite credential expiry and renew deliberately. Run:

```sh
bridge doctor --config /absolute/private/chatgpt-mailbox.json
bridge doctor --config /absolute/private/codex-mailbox.json
```

Install the official tunnel client using the download offered by Tunnels management. The commands below were checked against v0.0.22. Create a tunnel associated with the intended ChatGPT workspace and a runtime key with Tunnels Read + Use; administrative keys are not needed for running an existing tunnel. Save the runtime key in a private file, never in chat or the repository.

```sh
tunnel-client init --sample sample_mcp_stdio_local \
  --profile osmosis --profile-dir /absolute/private/tunnel-profiles \
  --tunnel-id YOUR_TUNNEL_ID \
  --mcp-command '/absolute/path/bridge serve --stdio --config /absolute/private/chatgpt-mailbox.json' \
  --control-plane-api-key-ref file:/absolute/private/tunnel-runtime.secret \
  --health-listen-addr 127.0.0.1:0
```

Use absolute paths without spaces in this command example. Do not insert prompts or other untrusted data into the command string. Validate and start the managed runtime:

```sh
tunnel-client doctor --profile osmosis \
  --profile-dir /absolute/private/tunnel-profiles --explain
tunnel-client runtimes connect --alias osmosis \
  --tunnel-id YOUR_TUNNEL_ID --profile osmosis \
  --profile-dir /absolute/private/tunnel-profiles \
  --runtime-api-key file:/absolute/private/tunnel-runtime.secret \
  --mcp-command '/absolute/path/bridge serve --stdio --config /absolute/private/chatgpt-mailbox.json'
tunnel-client runtimes status osmosis --json
```

Check `process_running`, `healthy`, and `ready` in the status result. This establishes runtime readiness, not a successful ChatGPT tool call. The runtime manager can rewrite the profile; recheck its destination and secret reference after connection. Keep raw HTTP logging disabled.

## Verify in ChatGPT

Add a custom MCP server using Connection: Tunnel and select the provisioned tunnel. Choose no application authentication for this dedicated stdio binding; tunnel access controls still apply. If these choices are absent, record the account/workspace restriction rather than exposing an unauthenticated public server.

Verify discovery of `get_connection_info`, `send_message` and `read_messages`. Call `get_connection_info` with no arguments to resolve `workspace_id`, the inbox `recipient`, and the outgoing `send_to`; use those fields for the following exchange. Send a harmless, uniquely identifiable message from the local Codex mailbox; retrieve it in ChatGPT, reply to Codex, and retrieve that reply locally. Record message IDs and outcomes without private contents or credentials. Repeating a read should preserve the same message identity.

This route currently provides on-demand context sharing. The stdio server does not advertise MCP Events or run its callback worker. Automatic subscribed Work-chat notifications require the separate HTTP/events configuration. Native task execution remains a local operator operation.

## Official references

- https://developers.openai.com/api/docs/guides/secure-mcp-tunnels
- https://github.com/openai/tunnel-client/blob/master/docs/onboarding.md
- https://github.com/openai/tunnel-client/blob/master/docs/connectors.md
- https://platform.openai.com/settings/organization/tunnels
- https://platform.openai.com/settings/organization/api-keys
