#!/usr/bin/env python3
"""End-to-end plumbing test for video_bridge.py (stdlib only).

Starts the bridge on a scratch port/dir, then walks the full flow:
editor creates an edit-ops job -> agent lists, claims, returns
operations -> editor reads the result. Also checks chat round-trip,
validation errors, and that jobs persist on disk.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request
import urllib.error
from pathlib import Path

PORT = 18189
BASE = f"http://127.0.0.1:{PORT}"


def call(method, path, body=None):
    req = urllib.request.Request(
        BASE + path, method=method,
        data=json.dumps(body).encode() if body is not None else None,
        headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


def main():
    root = tempfile.mkdtemp(prefix="clickchat-video-bridge-test-")
    env = dict(os.environ,
               CLICKCHAT_VIDEO_BRIDGE_PORT=str(PORT),
               CLICKCHAT_VIDEO_BRIDGE_ROOT=root)
    proc = subprocess.Popen(
        [sys.executable, str(Path(__file__).with_name("video_bridge.py"))],
        env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True)
    try:
        for _ in range(50):
            try:
                status, ping = call("GET", "/muse/ping")
                break
            except Exception:
                time.sleep(0.1)
        assert ping["ok"] and ping["service"] == "clickchat-video-bridge"

        # validation
        status, _ = call("POST", "/editor/jobs",
                         {"kind": "bogus", "prompt": "x"})
        assert status == 400, status
        status, _ = call("POST", "/editor/jobs", {"kind": "edit-ops"})
        assert status == 400, status

        # editor creates a job pointing at a timeline range
        status, created = call("POST", "/editor/jobs", {
            "kind": "edit-ops",
            "prompt": "이 구간 침묵 잘라줘",
            "project": {"name": "demo", "path": "demo.fcproj"},
            "sequence": "main",
            "range": {"in_sec": 12.0, "out_sec": 40.0, "fps": 30},
            "selection": {"clip_ids": ["c1"], "track": "V1"},
        })
        assert status == 201 and created["state"] == "pending", created
        job_id = created["id"]
        assert (Path(root) / "jobs" / job_id / "job.json").exists()

        # agent sees, claims, completes with engine operations
        status, listing = call("GET", "/muse/jobs")
        assert [j["id"] for j in listing["jobs"]] == [job_id]
        status, claimed = call("POST", f"/muse/jobs/{job_id}/claim", {})
        assert claimed["state"] == "running"
        status, _ = call("POST", f"/muse/jobs/{job_id}/claim", {})
        assert status == 409, status
        status, done = call("POST", f"/muse/jobs/{job_id}/result", {
            "result_type": "operations",
            "operations": [
                {"command": "sequence.addEdit",
                 "params": {"seconds": 18.5}},
                {"command": "captions.add", "params": {"text": "자막"}},
            ],
            "note": "침묵 구간 컷 + 자막",
        })
        assert done["state"] == "done", done

        # editor reads result; queue is empty again
        status, job = call("GET", f"/editor/jobs/{job_id}")
        assert job["state"] == "done"
        assert job["result"]["operations"][0]["command"] == "sequence.addEdit"
        status, listing = call("GET", "/muse/jobs")
        assert listing["jobs"] == []

        # chat round-trip
        status, chat = call("POST", "/editor/chat",
                            {"message": "이 영상 어때?",
                             "context": {"sequence": "main"}})
        assert status == 201
        status, pending = call("GET", "/muse/chat")
        assert [m["id"] for m in pending["messages"]] == [chat["id"]]
        call("POST", f"/muse/chat/{chat['id']}/reply", {"reply": "좋아요"})
        status, req = call("GET", f"/editor/chat/{chat['id']}")
        assert req["state"] == "done" and req["reply"] == "좋아요"

        print("video bridge test: OK "
              f"(job {job_id}, chat {chat['id']}, root {root})")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    main()
