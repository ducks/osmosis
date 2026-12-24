# Scheduled local project check-ins

`scripts/project_checkin.py` runs a configured native task and verifies that its
result reached an existing project subscription. Requires Python 3.9+, Linux,
a built bridge, an initialized local agent, and an enabled subscription.

Copy `project-checkin.json` to a private configuration directory. Set its binary,
agent configuration, subscription configuration, request template and private
run directory paths. Relative paths resolve against the configuration directory.
Use `project-checkin-request.json` as the read-only report template. Its prompt
restricts the task to local inspection; this is not a separate OS sandbox from
the native agent's configured execution scope.

Install a systemd user oneshot service invoking:

```text
/usr/bin/python3 /absolute/repo/scripts/project_checkin.py --config /private/project-checkin.json
```

Set `WorkingDirectory` to the project root, `UMask=0077`, `TimeoutStartSec=10min`
and a `PATH` that includes the configured Codex executable's Node runtime.
Pair the service with a user timer:

```ini
[Unit]
Description=Weekday project check-in

[Timer]
OnCalendar=Mon..Fri *-*-* 09:00:00 America/Los_Angeles
Persistent=true
AccuracySec=1min

[Install]
WantedBy=timers.target
```

Keep the timer's timezone and time aligned with the JSON configuration. Enable
with `systemctl --user enable --now osmosis-checkin.timer` after reloading the
user manager. Run `systemctl --user start osmosis-checkin.service` for an initial
report. Inspect `systemctl --user list-timers osmosis-checkin.timer` for the next
run; disable with `systemctl --user disable --now osmosis-checkin.timer`.

The computer and user manager must be running. Persistent scheduling catches up
the latest missed weekday slot after downtime, not every missed day. Results
wait in the mailbox; this does not wake ChatGPT or send a push notification.
Codex authentication, the pinned supported version and mailbox capacity still
need to remain valid.

Each slot saves a stable request, native receipt and delivery receipt in a
private directory. A lock prevents concurrent execution, and rerunning a
delivered slot produces no new task or message. Interrupted delivery can retry
using the existing task. A failed or uncertain task blocks subsequent slots:
inspect its private diagnostics and use the bridge's task inspection/recovery
commands before retrying `--slot YYYY-MM-DD`. Do not delete saved requests to
force retries. To deliberately abandon an inspected failed slot, archive its
`active.json` outside the run directory; retain the slot directory as evidence.

Run runner checks with:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts -p 'test_*.py'
```
