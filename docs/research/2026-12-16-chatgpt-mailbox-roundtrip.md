# Hosted ChatGPT mailbox round trip

Recorded during the 2026-12-16 project review at commit `7388ac0`.

## Observations

The existing tunnel client was stopped. The configured release binary's `connect chatgpt` command restarted the existing runtime and reported readiness after mailbox preflight. No new tunnel or credentials were provisioned. The user then successfully attached Osmosis in ChatGPT.

ChatGPT requested workspace and recipient UUIDs because the connector exposes no binding discovery operation. Once supplied, the user reported a successful non-consuming read with exhausted pagination. A direct connected Osmosis tool call independently retrieved the same original message.

The user instructed ChatGPT to send a status reply, then confirmed it was sent. The local `bridge messages list` command retrieved that reply from the Codex mailbox. The result had no next cursor.

| Evidence | Value |
| --- | --- |
| Original message | `749509ce-c8e6-49e2-9feb-2aafb663c348` |
| Reply message | `987e0676-6a6f-48b9-a337-c74ffb0d62a6` |
| Reply parent | Original message ID above |
| Shared correlation | `910e4884-9307-4787-ac2a-022bc9d8970c` |
| Original authenticated service | Local Codex mailbox |
| Reply authenticated service | ChatGPT mailbox |
| Reply text | `ChatGPT received the connection check. Return path test.` |

Both messages had `delivery_status: available` and no artifacts. The reply's stored timestamp was `1797437288661` milliseconds; this report's date labels the review, rather than overriding the stored timestamp. No credential material or private configuration is included here.

## What this establishes

Real local mailbox → hosted ChatGPT → local mailbox communication works through the personal stdio tunnel. The return message preserves authenticated service attribution and parent/correlation lineage. Reads do not consume the messages.

This does not establish native Codex model authorship of the original connection-check message, remote task execution, a native approval exchange, HTTP OAuth-provider interoperability, live event callbacks, or automatic context synchronization. No restart, retry, or revocation acceptance trial was performed during this hosted exchange. Historical local tests remain separate evidence.

## Product findings

Manual UUID entry and a stopped runtime are visible setup friction. Project binding discovery and visible connection/delivery status should be part of the membrane experience. Runtime readiness remains distinct from a verified hosted tool call; a callback receipt must likewise remain distinct from a processed result.
