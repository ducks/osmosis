# Connect a fresh ChatGPT account

Status: the authenticated HTTP mailbox is implemented; no live ChatGPT connection has been demonstrated. Sharing a login with Codex does not provision a tunnel or authorize access to local mailboxes.

For a personal, on-demand mailbox connection, start with [the stdio tunnel setup](chatgpt-stdio-tunnel.md). That path uses tunnel access controls and a fixed local mailbox credential, without an external OAuth provider. The HTTP/OAuth setup below remains the path for the current MCP Events implementation.

## Local bridge

Provision the ChatGPT service and its mailbox grants using `mailbox-setup.json` and `bridge init --config FILE`. Issue its scoped credential using `mailbox-credential-scope.json` and `bridge credentials issue --state DATABASE --scope SCOPE_FILE --out NEW_SECRET_FILE`. Use the same private state database as the Codex mailbox. These examples need your real owner/workspace/service IDs; do not invent a second workspace binding for the existing database.

Copy `mailbox-http.json` into that private configuration directory. Paths are relative to the config file. Replace all example domains, subjects and client IDs. Store the OAuth introspection client secret locally in a mode-0600 regular file; never paste credentials into chat, command arguments or the repository.

The OAuth provider must supply public discovery and authorization/token endpoints compatible with ChatGPT authorization code + PKCE, and support its client registration mechanism. Configure the MCP resource audience and `osmosis.mailbox` scope there. Configure a separate confidential resource-server client for RFC 7662 introspection. Its replies must include `active`, `iss`, `sub`, `aud`, `exp`, `token_type: Bearer`, and `scope`. Osmosis only accepts the configured exact subject. This is a provider contract, not a claim that every OAuth provider supports introspection. No provider has yet been provisioned or validated for this project.

Start:

```sh
bridge serve --http --config /private/path/mailbox-http.json
```

The local endpoint is `http://127.0.0.1:8787/mcp`; unauthenticated access returns 401. Protected-resource discovery is available at `/.well-known/oauth-protected-resource` and the resource-specific path. Set `resource` to the stable HTTPS resource identifier used by the client/provider, not the loopback transport address. Host allowlists must match the actual forwarded Host; verify this with the tunnel rather than adding a wildcard. Only add an Origin if the legitimate client actually sends it. The server accepts no public listener address and does not implement TLS termination.

## Secure MCP Tunnel and ChatGPT

Follow the current official instructions:

- https://developers.openai.com/api/docs/guides/secure-mcp-tunnels
- https://github.com/openai/tunnel-client/blob/master/docs/onboarding.md
- https://developers.openai.com/api/docs/guides/custom-mcp-server
- https://developers.openai.com/plugins/build/auth

1. In https://platform.openai.com/settings/organization/tunnels create a tunnel under your personal Platform organization and associate the intended ChatGPT workspace. Creating it requires Tunnels Read + Manage; running/selecting it requires Read + Use.
2. Install the official tunnel-client and inspect `tunnel-client help quickstart`. Configure its HTTP destination as the local `/mcp` endpoint. Keep the runtime key in its supported environment/secret mechanism. Do not put it in this example config; it is separate from the application OAuth secret.
3. Run `tunnel-client doctor --profile NAME --explain`, start the configured tunnel and verify active polling. Follow the current CLI help for profile creation/run syntax. Confirm OAuth discovery and Authorization forwarding. The provider itself must be reachable for browser login and server introspection; the MCP tunnel does not automatically tunnel the provider.
4. In https://chatgpt.com/plugins choose Add custom MCP server, Connection: Tunnel, select that tunnel and configure OAuth. Complete the account consent flow. Availability depends on workspace permissions; an absent option is a setup blocker, not a reason to use private APIs.
5. Ask ChatGPT to list the available Osmosis tools and read its mailbox. Have local Codex leave an identifiable harmless message, then retrieve it in ChatGPT. Send a reply through `send_message` only if that mailbox credential has the intended send grant. Record returned message IDs without copying private contents or tokens into logs.

Only that last real call demonstrates the connection. The current HTTP tests use a simulated verifier; they do not establish successful provider login, tunnel discovery, or ChatGPT access. `bridge doctor --config` currently targets local stdio mailbox configuration, not this HTTP config.

The live tool surface is credential-scoped `send_message` / `read_messages`. Remote native task delegation and artifact tools are unavailable. Optional MCP Events can notify a subscribed hosted Work chat; see `chatgpt-events.md`. This is not arbitrary wake-up access to ordinary Chat conversations. Continue to use the local operator commands for native execution and review.
