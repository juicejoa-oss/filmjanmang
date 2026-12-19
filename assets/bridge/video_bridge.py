#!/usr/bin/env python3
"""ClickChat video bridge prototype (stdlib only).

Sits between the ClickChat Agent Video Editor (FilmCraft fork) and the
user's own AI agent. The editor queues jobs; an agent claims them over
loopback/Tailscale and returns either a list of FilmCraft engine
operations (edit-ops) or a generated clip file name (clip-gen).

Editor side (loopback only):
  GET  /editor/ping            bridge check (does not register an agent)
  GET  /editor/agent           connected agent + queue counts
  POST /editor/agent/disconnect  {mode: disconnect|switch|allow, name}
                               disconnect/switch block the current agent
                               (switch waits for a different one); allow
                               waits for the named agent only
  POST /editor/jobs            create job
  GET  /editor/jobs/<id>       job status/result
  POST /editor/chat            {message, context} -> {id, state}
  GET  /editor/chat/<id>       chat reply status

Agent side (loopback or Tailscale, token when set). Send an
X-ClickChat-Agent: <name> header so the editor can show which agent is
connected; the first agent to arrive is the connected one, others are
refused until the user disconnects or switches in the editor:
  GET  /muse/ping
  GET  /muse/jobs              pending jobs
  POST /muse/jobs/<id>/claim
  POST /muse/jobs/<id>/progress  {progress: 0..1, note} (queue progress bar)
  GET  /muse/jobs/<id>
  POST /muse/jobs/<id>/result  {result_type, operations, clip_file, note}
  GET  /muse/chat              pending chat requests
  POST /muse/chat/<id>/reply   {reply}

Jobs persist as jobs/<id>/job.json, rewritten atomically on every
state change, so the queue survives bridge restarts (overnight batch).

Env:
  CLICKCHAT_VIDEO_BRIDGE_PORT   default 8189 (photo bridge uses 8188)
  CLICKCHAT_VIDEO_BRIDGE_HOST   default 127.0.0.1; set 0.0.0.0 to let
                                the agent reach it over Tailscale
  CLICKCHAT_VIDEO_BRIDGE_TOKEN  optional shared token for agent side
  CLICKCHAT_VIDEO_BRIDGE_ROOT   data dir (default: this file's folder)
  CLICKCHAT_VIDEO_BRIDGE_ECHO   "1" = answer jobs/chat immediately
                                (plumbing test, no agent needed)
"""
import hmac
import ipaddress
import json
import os
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse

ROOT = Path(os.environ.get(
    "CLICKCHAT_VIDEO_BRIDGE_ROOT", Path(__file__).resolve().parent))
JOBS = ROOT / "jobs"
CHAT = ROOT / "chat"
AGENT_FILE = ROOT / "agent.json"
PORT = int(os.environ.get("CLICKCHAT_VIDEO_BRIDGE_PORT", "8189"))
HOST = os.environ.get("CLICKCHAT_VIDEO_BRIDGE_HOST", "127.0.0.1")
TOKEN = os.environ.get("CLICKCHAT_VIDEO_BRIDGE_TOKEN", "")
ECHO = os.environ.get("CLICKCHAT_VIDEO_BRIDGE_ECHO", "") == "1"
JOB_KINDS = {"edit-ops", "clip-gen", "batch"}
RESULT_TYPES = {"operations", "clip", "report"}

lock = threading.Lock()

# Same access rule as the photo bridge: editor endpoints are loopback
# only; agent endpoints accept loopback or Tailscale addresses, plus a
# token when one is configured. Binding 0.0.0.0 must not expose jobs
# (prompts, project paths) to the LAN.
TAILNETS = [ipaddress.ip_network("100.64.0.0/10"),
            ipaddress.ip_network("fd7a:115c:a1e0::/48")]


def _addr(ip):
    try:
        addr = ipaddress.ip_address(ip)
    except ValueError:
        return None
    if isinstance(addr, ipaddress.IPv6Address) and addr.ipv4_mapped:
        addr = addr.ipv4_mapped
    return addr


def allowed(ip, path, token_header=""):
    addr = _addr(ip)
    if addr is None:
        return False
    if path.startswith("/muse/"):
        if not (addr.is_loopback or any(addr in net for net in TAILNETS)):
            return False
        if TOKEN and not addr.is_loopback and not hmac.compare_digest(
                token_header or "", TOKEN):
            return False
        return True
    return addr.is_loopback


def atomic_write_json(path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2),
                   encoding="utf-8")
    tmp.replace(path)


def load_json(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def job_path(job_id):
    return JOBS / job_id / "job.json"


def list_jobs(state=None):
    out = []
    if JOBS.exists():
        for d in sorted(JOBS.iterdir()):
            job = load_json(d / "job.json")
            if job and (state is None or job.get("state") == state):
                out.append(job)
    return out


def load_agent_state():
    state = load_json(AGENT_FILE) or {}
    return {"agent": state.get("agent"),
            "blocked_id": state.get("blocked_id"),
            "allowed_name": state.get("allowed_name"),
            "waiting": bool(state.get("waiting"))}


def save_agent_state(state):
    atomic_write_json(AGENT_FILE, state)


def agent_identity(ip, name):
    name = str(name or "").strip()[:80]
    if name:
        return {"id": name.lower(), "name": name, "named": True, "via": ip}
    return {"id": f"ip:{ip}", "name": f"Unnamed agent ({ip})",
            "named": False, "via": ip}


def queue_counts():
    counts = {"total": 0, "pending": 0, "running": 0, "done": 0,
              "error": 0, "current": None}
    for job in list_jobs():
        counts["total"] += 1
        state = job.get("state")
        if state in counts:
            counts[state] += 1
        if state == "running" and counts["current"] is None:
            counts["current"] = {
                "id": job.get("id"), "prompt": job.get("prompt"),
                "progress": job.get("progress"),
                "progress_note": job.get("progress_note")}
    return counts


def touch_agent(ip, name):
    """Register/refresh the connected agent. Returns (agent, error, code).

    The first agent to arrive owns the queue; a different agent is
    refused while one is connected, a disconnected agent stays blocked,
    and after a switch to a named agent only that name may connect.
    """
    who = agent_identity(ip, name)
    with lock:
        state = load_agent_state()
        if state["blocked_id"] == who["id"]:
            return None, "disconnected by the user in the editor", 403
        allowed = state["allowed_name"]
        if allowed and who["id"] != allowed.lower():
            return None, f"waiting for agent '{allowed}'", 409
        current = state["agent"]
        if current and current.get("id") != who["id"]:
            return None, (f"agent '{current.get('name')}' is connected; "
                          "disconnect or switch in the editor first"), 409
        now = time.time()
        agent = current or {**who, "first_seen": now}
        agent.update({**who, "last_seen": now})
        state["agent"] = agent
        state["waiting"] = False
        save_agent_state(state)
        return agent, None, 200


def release_running_jobs():
    """Running jobs go back to pending when their agent is disconnected,
    so the next agent can pick them up instead of them sticking."""
    for job in list_jobs("running"):
        job["state"] = "pending"
        job["claimed_by"] = None
        job["updated"] = time.time()
        atomic_write_json(job_path(job["id"]), job)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_json(self, obj, code=200):
        body = json.dumps(obj, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def read_json(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length <= 0:
            return {}
        try:
            return json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            return None

    def authorize(self, path):
        token = self.headers.get("X-ClickChat-Token", "")
        if allowed(self.client_address[0], path, token):
            return True
        self.send_json({"error": "forbidden"}, 403)
        return False

    def agent_gate(self, body=None):
        """The connected agent, or None after sending the refusal."""
        name = self.headers.get("X-ClickChat-Agent", "")
        if not name and isinstance(body, dict):
            name = body.get("agent_name") or body.get("agent") or ""
        agent, error, code = touch_agent(self.client_address[0], name)
        if error:
            self.send_json({"error": error}, code)
            return None
        return agent

    def editor_agent(self):
        state = load_agent_state()
        return self.send_json({**state, "queue": queue_counts(),
                               "service": "clickchat-video-bridge"})

    def editor_agent_disconnect(self):
        body = self.read_json() or {}
        mode = body.get("mode", "disconnect")
        name = str(body.get("name") or "").strip()[:80]
        if mode not in ("disconnect", "switch", "allow"):
            return self.send_json(
                {"error": "mode must be disconnect, switch or allow"}, 400)
        if mode == "allow" and not name:
            return self.send_json({"error": "name is required"}, 400)
        with lock:
            state = load_agent_state()
            current = state["agent"]
            if mode == "allow":
                state["allowed_name"] = name
                state["blocked_id"] = None
                if current and current.get("id") != name.lower():
                    state["agent"] = None
                    release_running_jobs()
            else:
                state["allowed_name"] = None
                state["blocked_id"] = current.get("id") if current else None
                state["agent"] = None
                release_running_jobs()
            state["waiting"] = mode in ("switch", "allow")
            save_agent_state(state)
        return self.editor_agent()

    # -- editor side -------------------------------------------------
    def create_job(self):
        body = self.read_json()
        if body is None:
            return self.send_json({"error": "invalid json"}, 400)
        kind = body.get("kind", "edit-ops")
        if kind not in JOB_KINDS:
            return self.send_json(
                {"error": f"kind must be one of {sorted(JOB_KINDS)}"}, 400)
        if not str(body.get("prompt", "")).strip():
            return self.send_json({"error": "prompt is required"}, 400)
        job = {
            "id": uuid.uuid4().hex[:16],
            "kind": kind,
            "state": "pending",
            "prompt": body["prompt"],
            "project": body.get("project"),
            "sequence": body.get("sequence"),
            "range": body.get("range"),
            "selection": body.get("selection"),
            "context": body.get("context") or {},
            "result": None,
            "error": None,
            "progress": None,
            "progress_note": None,
            "created": time.time(),
            "updated": time.time(),
        }
        with lock:
            atomic_write_json(job_path(job["id"]), job)
            if ECHO:
                job["state"] = "done"
                job["result"] = {
                    "result_type": "report",
                    "operations": [],
                    "note": "echo backend: plumbing test, no edit made",
                }
                job["updated"] = time.time()
                atomic_write_json(job_path(job["id"]), job)
        self.send_json({"id": job["id"], "state": job["state"]}, 201)

    # -- routing -----------------------------------------------------
    def do_GET(self):
        path = urlparse(self.path).path.rstrip("/") or "/"
        if not self.authorize(path):
            return
        if path == "/editor/ping":
            return self.send_json({"ok": True,
                                   "service": "clickchat-video-bridge",
                                   "chat": True, "jobs": True})
        if path == "/editor/agent":
            return self.editor_agent()
        if path == "/muse/ping":
            agent = self.agent_gate()
            if agent is None:
                return
            return self.send_json({"ok": True,
                                   "service": "clickchat-video-bridge",
                                   "chat": True, "jobs": True,
                                   "agent": agent})
        if path == "/muse/jobs":
            if self.agent_gate() is None:
                return
            return self.send_json({"jobs": list_jobs("pending")})
        if path == "/muse/chat":
            if self.agent_gate() is None:
                return
            msgs = []
            if CHAT.exists():
                for d in sorted(CHAT.iterdir()):
                    req = load_json(d / "request.json")
                    if req and req.get("state") == "pending":
                        msgs.append(req)
            return self.send_json({"messages": msgs})
        for prefix in ("/editor/jobs/", "/muse/jobs/"):
            if path.startswith(prefix):
                if prefix.startswith("/muse/") and self.agent_gate() is None:
                    return
                job = load_json(job_path(path[len(prefix):]))
                if job:
                    return self.send_json(job)
                return self.send_json({"error": "no such job"}, 404)
        if path.startswith("/editor/chat/"):
            req = load_json(CHAT / path[len("/editor/chat/"):]
                            / "request.json")
            if req:
                return self.send_json(req)
            return self.send_json({"error": "no such chat"}, 404)
        self.send_json({"error": "not found"}, 404)

    def do_POST(self):
        path = urlparse(self.path).path.rstrip("/") or "/"
        if not self.authorize(path):
            return
        if path == "/editor/agent/disconnect":
            return self.editor_agent_disconnect()
        if path == "/editor/jobs":
            return self.create_job()
        if path == "/editor/chat":
            body = self.read_json() or {}
            req = {"id": uuid.uuid4().hex[:16], "state": "pending",
                   "message": body.get("message", ""),
                   "context": body.get("context") or {},
                   "reply": None, "created": time.time()}
            with lock:
                atomic_write_json(CHAT / req["id"] / "request.json", req)
                if ECHO:
                    req["state"] = "done"
                    req["reply"] = "echo backend: plumbing test"
                    atomic_write_json(CHAT / req["id"] / "request.json", req)
            return self.send_json({"id": req["id"], "state": req["state"]},
                                  201)
        if path.startswith("/muse/jobs/") and path.endswith("/claim"):
            agent = self.agent_gate(self.read_json() or {})
            if agent is None:
                return
            job_id = path[len("/muse/jobs/"):-len("/claim")]
            with lock:
                job = load_json(job_path(job_id))
                if not job:
                    return self.send_json({"error": "no such job"}, 404)
                if job["state"] != "pending":
                    return self.send_json(
                        {"error": f"job is {job['state']}"}, 409)
                job["state"] = "running"
                job["claimed_by"] = agent["name"]
                job["updated"] = time.time()
                atomic_write_json(job_path(job_id), job)
            return self.send_json(job)
        if path.startswith("/muse/jobs/") and path.endswith("/progress"):
            job_id = path[len("/muse/jobs/"):-len("/progress")]
            body = self.read_json()
            if body is None:
                return self.send_json({"error": "invalid json"}, 400)
            if self.agent_gate(body) is None:
                return
            try:
                progress = float(body.get("progress"))
            except (TypeError, ValueError):
                return self.send_json(
                    {"error": "progress must be a number 0..1"}, 400)
            with lock:
                job = load_json(job_path(job_id))
                if not job:
                    return self.send_json({"error": "no such job"}, 404)
                if job["state"] not in ("pending", "running"):
                    return self.send_json(
                        {"error": f"job is {job['state']}"}, 409)
                job["progress"] = max(0.0, min(1.0, progress))
                if body.get("note") is not None:
                    job["progress_note"] = str(body["note"])
                job["updated"] = time.time()
                atomic_write_json(job_path(job_id), job)
            return self.send_json({"id": job_id, "state": job["state"],
                                   "progress": job["progress"]})
        if path.startswith("/muse/jobs/") and path.endswith("/result"):
            job_id = path[len("/muse/jobs/"):-len("/result")]
            body = self.read_json()
            if body is None:
                return self.send_json({"error": "invalid json"}, 400)
            rtype = body.get("result_type", "operations")
            if rtype not in RESULT_TYPES:
                return self.send_json(
                    {"error": f"result_type must be one of "
                              f"{sorted(RESULT_TYPES)}"}, 400)
            agent = self.agent_gate(body)
            if agent is None:
                return
            ops = body.get("operations") or []
            for op in ops:
                if not isinstance(op, dict) or not op.get("command"):
                    return self.send_json(
                        {"error": "each operation needs a command"}, 400)
            with lock:
                job = load_json(job_path(job_id))
                if not job:
                    return self.send_json({"error": "no such job"}, 404)
                job["state"] = "error" if body.get("error") else "done"
                if job["state"] == "done":
                    job["progress"] = 1.0
                job["error"] = body.get("error")
                job["done_by"] = agent["name"]
                job["result"] = {
                    "result_type": rtype,
                    "operations": ops,
                    "clip_file": body.get("clip_file"),
                    "note": body.get("note"),
                }
                job["updated"] = time.time()
                atomic_write_json(job_path(job_id), job)
            return self.send_json({"id": job_id, "state": job["state"]})
        if path.startswith("/muse/chat/") and path.endswith("/reply"):
            chat_id = path[len("/muse/chat/"):-len("/reply")]
            body = self.read_json() or {}
            if self.agent_gate(body) is None:
                return
            with lock:
                req = load_json(CHAT / chat_id / "request.json")
                if not req:
                    return self.send_json({"error": "no such chat"}, 404)
                req["state"] = "done"
                req["reply"] = body.get("reply", "")
                atomic_write_json(CHAT / chat_id / "request.json", req)
            return self.send_json({"id": chat_id, "state": "done"})
        self.send_json({"error": "not found"}, 404)


def main():
    JOBS.mkdir(parents=True, exist_ok=True)
    CHAT.mkdir(parents=True, exist_ok=True)
    server = ThreadingHTTPServer((HOST, PORT), Handler)
    print(f"[clickchat-video-bridge] http://{HOST}:{PORT} "
          f"root={ROOT} echo={ECHO}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
