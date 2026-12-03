# Native app-server inspection — 2026-12-03

## Result

The bridge completed a real app-server initialization, configuration inspection and scoped thread-list request against `codex-cli 0.173.0`.

```sh
target/debug/bridge doctor --native --workspace /home/urho/dev/osmosis
```

Under the agent's restricted filesystem environment, the executable version probe succeeded but app-server exited before initialization, as in the earlier attempt. The same bounded command was then run with explicit tool approval outside that restriction. Native inspection passed there. This demonstrates that the earlier failure is environment-dependent and that the read-only client's wire contract works with this CLI.

The successful response reported Linux/Unix, zero threads in the first scoped page, no further cursor, `authentication_verified: false` and `execution_tested: false`. `execution_permitted` and overall bridge `ready` remained false. The process was closed after inspection. No prompt was submitted, thread created/resumed, approval policy overridden, or alternate Codex home substituted.

Zero threads means zero results for this exact workspace, current-account filter, non-archived indexed metadata and configured source kinds. It is not evidence that the account has no sessions elsewhere. No thread metadata inspection was exercised because there was no returned thread ID.

## Remaining policy boundary

The reduced config assessment could not establish a supported approval policy, explicit human reviewer or effective filesystem restrictions. It also requires validation of external-tool permissions and a human approval transport. Raw configuration and process stderr were not exposed by the probe.

Additional local generated-schema inspection confirmed that `PermissionProfileListResponse` returns profile ID, optional description and whether selection is allowed. It does not return resolved filesystem grants. `ConfigRequirementsReadResponse` describes administrative constraints and may be null; allowed policy/profile names are not proof of a particular running thread's effective isolation. Neither interface justifies enabling execution by inference.

This is successful native read-only connectivity, not the original MVP acceptance run. Creating/resuming turns, permission verification, durable human approvals, worker recovery, and ChatGPT remote integration remain outstanding. The bridge must continue to report those operations unavailable until implemented and demonstrated.
