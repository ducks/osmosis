# Personal mailbox through a private tunnel

This connects the existing stdio mailbox to ChatGPT through OpenAI's official tunnel client. No public local listener or separate OAuth provider is needed. Live ChatGPT discovery and a two-way exchange must still be verified; a successful local doctor is not that evidence.

## Trust boundary

Dedicate the tunnel to the intended personal workspace. Every caller allowed to use it shares the configured mailbox identity; stdio does not authenticate individual remote users. Do not use this configuration for mutually untrusted users. The scoped credential permits only reading its own inbox and sending to its configured peer. Messages cannot authorize execution. Tunnel traffic passes through OpenAI's hosted service.

Keep only one client instance active for this tunnel. Stop the previous instance before replacement. Revoking the mailbox credential blocks subsequent tool calls, including existing connections.

## Prepare locally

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

Verify discovery of `send_message` and `read_messages`. Send a harmless, uniquely identifiable message from the local Codex mailbox; retrieve it in ChatGPT, reply to Codex, and retrieve that reply locally. Record message IDs and outcomes without private contents or credentials. Repeating a read should preserve the same message identity.

This route currently provides on-demand context sharing. The stdio server does not advertise MCP Events or run its callback worker. Automatic subscribed Work-chat notifications require the separate HTTP/events configuration. Native task execution remains a local operator operation.

## Official references

- https://developers.openai.com/api/docs/guides/secure-mcp-tunnels
- https://github.com/openai/tunnel-client/blob/master/docs/onboarding.md
- https://github.com/openai/tunnel-client/blob/master/docs/connectors.md
- https://platform.openai.com/settings/organization/tunnels
- https://platform.openai.com/settings/organization/api-keys
