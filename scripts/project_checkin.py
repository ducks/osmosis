#!/usr/bin/env python3
"""Run one durable, locally scheduled project check-in through Osmosis."""
import argparse
from datetime import datetime, timedelta
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid
from zoneinfo import ZoneInfo


class CheckinError(Exception):
    pass


def read_json(path):
    return json.loads(Path(path).read_text())


def write_json(path, value):
    temporary = path.with_name(path.name + ".tmp")
    with temporary.open("w") as stream:
        json.dump(value, stream, indent=2)
        stream.write("\n")
        stream.flush()
        os.fsync(stream.fileno())
    temporary.replace(path)


def due_slot(now, hour, minute):
    """Latest weekday slot, including a single catch-up after time offline."""
    day = now.date()
    if (now.hour, now.minute) < (hour, minute):
        day -= timedelta(days=1)
    while day.weekday() >= 5:
        day -= timedelta(days=1)
    return day.isoformat()


def receipt_from_log(path):
    if not path.exists():
        return None
    receipt = None
    for line in path.read_text().splitlines():
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if not isinstance(value, dict):
            continue
        candidate = value.get("receipt", value)
        if isinstance(candidate, dict) and "task_id" in candidate and "session_id" in candidate:
            receipt = candidate
    return receipt


def capture(command, log_dir, label):
    """Keep native text/private diagnostics out of the service journal."""
    with (log_dir / (label + ".jsonl")).open("w") as output, (log_dir / (label + ".stderr")).open("w") as errors:
        result = subprocess.run(command, stdout=output, stderr=errors, timeout=60, check=False)
    if result.returncode:
        raise CheckinError(label + " failed; inspect private run diagnostics")
    return read_json(log_dir / (label + ".jsonl"))


def run(config_path, slot=None):
    os.umask(0o077)
    config_path = Path(config_path).resolve()
    config = read_json(config_path)
    base = config_path.parent
    def resolve(key):
        path = Path(config[key])
        return path if path.is_absolute() else base / path
    root = resolve("run_directory")
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.is_symlink() or root.stat().st_mode & 0o077:
        raise CheckinError("Run directory must be private")
    lock = (root / "runner.lock").open("a")
    try:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise CheckinError("Another check-in is active") from None
        now = datetime.now(ZoneInfo(config["timezone"]))
        hour, minute = map(int, config["scheduled_time"].split(":"))
        if not 0 <= hour <= 23 or not 0 <= minute <= 59:
            raise CheckinError("Invalid scheduled time")
        slot = slot or due_slot(now, hour, minute)
        parsed = datetime.strptime(slot, "%Y-%m-%d").date()
        if parsed.weekday() >= 5 or parsed.isoformat() != slot:
            raise CheckinError("Slot must be a weekday in YYYY-MM-DD format")
        current = root / "active.json"
        if current.exists():
            active_slot = read_json(current)["slot"]
            completed = root / active_slot / "delivered.json"
            if completed.exists():
                write_json(root / "last-delivered.json", read_json(completed))
                current.unlink()
        if current.exists() and read_json(current)["slot"] != slot:
            raise CheckinError("An earlier check-in needs inspection before starting another")
        work = root / slot
        work.mkdir(mode=0o700, exist_ok=True)
        if (work / "delivered.json").exists():
            print(json.dumps({"status": "already_delivered", **read_json(work / "delivered.json")}))
            return
        request_path = work / "request.json"
        if not request_path.exists():
            request = read_json(resolve("request_template"))
            if request.get("operation") != "delegate":
                raise CheckinError("Check-in template must be a delegate request")
            payload = request["request"]
            payload["session_id"] = str(uuid.uuid4())
            payload["idempotency_key"] = "checkin:" + str(uuid.uuid4())
            payload["context"]["id"] = str(uuid.uuid4())
            payload["context"]["reference_material"].append("Scheduled check-in date: " + slot)
            if (root / "last-delivered.json").exists():
                previous = read_json(root / "last-delivered.json")
                payload["context"]["reference_material"].append("Previous successfully delivered check-in date: " + previous["slot"])
            write_json(request_path, request)
        write_json(current, {"slot": slot})
        bridge = str(resolve("bridge_binary"))
        agent = str(resolve("agent_config"))
        updates = str(resolve("updates_config"))
        log = work / "execution.jsonl"
        receipt = receipt_from_log(log)
        if receipt is None:
            # A saved request is reused after interruption. The bridge's durable
            # idempotency logic returns existing work rather than replaying a turn.
            timeout = read_json(request_path)["request"]["timeout_seconds"] + 60
            with log.open("a") as output, (work / "execution.stderr").open("a") as errors:
                process = subprocess.Popen([bridge, "local", "start", "--config", agent, "--request", str(request_path)], stdout=output, stderr=errors, start_new_session=True)
                try:
                    process.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    import signal
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait()
                    raise CheckinError("Check-in timed out; inspect native outcome before retrying") from None
            receipt = receipt_from_log(log)
            if receipt is None:
                raise CheckinError("No durable task receipt; inspect private run diagnostics")
        task = receipt["task_id"]
        result = capture([bridge, "local", "inspect", "--config", agent, "--task", task], work, "inspection")
        if result["receipt"]["state"] != "succeeded":
            raise CheckinError("Check-in did not succeed; inspect task " + task + " before continuing")
        capture([bridge, "updates", "run", "--config", updates], work, "publication")
        cursor = 0
        for _ in range(100):
            page = capture([bridge, "updates", "status", "--config", updates, "--limit", "100", "--cursor", str(cursor)], work, "delivery")
            for update in page["items"]:
                if update["task_id"] == task:
                    if update["status"] != "published":
                        raise CheckinError("Result is not published; inspect project subscription status")
                    delivered = {"slot": slot, "task_id": task, "message_id": update["message_id"]}
                    write_json(work / "delivered.json", delivered)
                    write_json(root / "last-delivered.json", delivered)
                    current.unlink()
                    print(json.dumps({"status": "published", **delivered}))
                    return
            cursor = page.get("next_cursor")
            if cursor is None:
                break
        raise CheckinError("No matching publication receipt; inspect subscription routing")
    finally:
        lock.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", required=True)
    parser.add_argument("--slot", help="Retry a specific weekday slot using its saved request")
    args = parser.parse_args()
    try:
        run(args.config, args.slot)
    except (CheckinError, OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        # Raw native output and local configuration values stay in private files.
        message = str(error) if isinstance(error, CheckinError) else "Check-in runner failed; inspect local configuration and private run files"
        print(json.dumps({"status": "failed", "error": message}), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
