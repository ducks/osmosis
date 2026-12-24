import contextlib
from datetime import datetime
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import project_checkin as runner


class CheckinTests(unittest.TestCase):
    def test_weekend_and_before_nine_catchup(self):
        for date in ("2026-12-26T12:00", "2026-12-28T08:59"):
            self.assertEqual(runner.due_slot(datetime.fromisoformat(date), 9, 0), "2026-12-25")
        self.assertEqual(runner.due_slot(datetime.fromisoformat("2026-12-28T09:00"), 9, 0), "2026-12-28")

    def test_receipt_tolerates_interrupted_output(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "log"
            log.write_text('null\n{partial\n' + json.dumps({"receipt": {"task_id": "task", "session_id": "session"}}))
            self.assertEqual(runner.receipt_from_log(log)["task_id"], "task")

    def test_delivery_retry_and_crash_recovery_do_not_execute_again(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runs = root / "runs"
            work = runs / "2026-12-23"
            work.mkdir(parents=True, mode=0o700)
            runs.chmod(0o700)
            runner.write_json(work / "request.json", {})
            (work / "execution.jsonl").write_text(json.dumps({"task_id": "task", "session_id": "session"}))
            config = root / "config.json"
            runner.write_json(config, {"run_directory": str(runs), "timezone": "America/Los_Angeles", "scheduled_time": "09:00", "bridge_binary": "/fake", "agent_config": "agent", "updates_config": "updates"})
            responses = [{"receipt": {"state": "succeeded"}}, {}, {"items": [{"task_id": "task", "status": "published", "message_id": "message"}]}]
            with patch.object(runner, "capture", side_effect=responses) as capture, patch.object(runner.subprocess, "Popen") as execute, contextlib.redirect_stdout(io.StringIO()):
                runner.run(config, "2026-12-23")
                runner.write_json(runs / "active.json", {"slot": "2026-12-23"})
                runner.run(config, "2026-12-23")
                execute.assert_not_called()
                self.assertEqual(capture.call_count, 3)
                self.assertFalse((runs / "active.json").exists())

    def test_uncertain_previous_day_blocks_new_work(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runner.write_json(root / "active.json", {"slot": "2026-12-22"})
            config = root / "config.json"
            runner.write_json(config, {"run_directory": str(root), "timezone": "America/Los_Angeles", "scheduled_time": "09:00"})
            with self.assertRaisesRegex(runner.CheckinError, "earlier check-in"):
                runner.run(config, "2026-12-23")


if __name__ == "__main__":
    unittest.main()
