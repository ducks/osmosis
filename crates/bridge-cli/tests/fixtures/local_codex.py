#!/usr/bin/env python3
"""Inert protocol fixture. Never executes commands or invokes a model."""
import json
import os
import sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("codex-cli 0.173.0")
    sys.exit(0)
assert sys.argv[1:] == ["app-server", "--listen", "stdio://"]
def emit(frame):
    print(json.dumps(frame), flush=True)
def thread(status="idle"):
    return {"id": "fixture-thread", "cwd": os.getcwd(), "modelProvider": "fixture", "status": {"type": status}}
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    params = request["params"]
    with Path(__file__).with_suffix(".calls").open("a") as log:
        log.write(json.dumps(request) + "\n")
    if method == "initialized":
        continue
    if method == "initialize":
        result = {"userAgent": "fixture", "platformOs": "linux", "platformFamily": "unix"}
    elif method in ("thread/start", "thread/resume"):
        expected = {"cwd": os.getcwd()} if method == "thread/start" else {"threadId": "fixture-thread", "excludeTurns": True}
        assert params == expected
        result = {"thread": thread(), "cwd": os.getcwd(), "sandbox": {"type": "workspaceWrite"}, "approvalPolicy": "never", "approvalsReviewer": "user"}
    elif method == "thread/read":
        assert params == {"threadId": "fixture-thread", "includeTurns": False}
        result = {"thread": thread("notLoaded")}
    elif method == "turn/start":
        assert set(params) == {"threadId", "input"}
        assert params["threadId"] == "fixture-thread"
        assert params["input"][0]["type"] == "text"
        bundle = json.loads(params["input"][0]["text"])
        turn_id = bundle["id"]
        emit({"method": "item/completed", "params": {"threadId": "fixture-thread", "turnId": turn_id, "item": {"id": "answer", "type": "agentMessage", "phase": "final_answer", "text": "Early fixture answer"}}})
        result = {"turn": {"id": turn_id, "status": "inProgress"}}
        emit({"id": request["id"], "result": result})
        emit({"method": "turn/completed", "params": {"threadId": "fixture-thread", "turn": {"id": turn_id, "status": "completed", "items": []}}})
        continue
    else:
        raise AssertionError(method)
    emit({"id": request["id"], "result": result})
    if method == "thread/resume":
        emit({"method": "thread/tokenUsage/updated", "params": {"threadId": "fixture-thread", "turnId": "prior-turn", "tokenUsage": {}}})
