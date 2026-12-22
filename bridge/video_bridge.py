#!/usr/bin/env python3
"""ClickChat video bridge prototype (stdlib only).

Sits between the ClickChat Agent Video Editor (FilmCraft fork) and the
user's own AI agent. The editor queues jobs; an agent claims them over
loopback/Tailscale and returns either a list of FilmCraft engine
operations (edit-ops) or a generated clip file name (clip-gen).

Editor side (loopback only):
  GET  /editor/ping            bridge check (does not register an agent)
  GET  /editor/agent           connected agent + queue counts + pairing
  POST /editor/pairing         {allow_remote, new_code, revoke_agent_id}
  POST /editor/agent/disconnect  {mode: disconnect|switch|allow|release, name}
                               disconnect/switch block the current agent
                               (switch waits for a different one); allow
                               waits for the named agent only
  POST /editor/jobs            create job
  POST /editor/restart         restart the bridge process, releasing
                               the connected agent (stuck-connection fix)
  POST /editor/jobs/<id>/cancel     cancel a pending/running job
  POST /editor/jobs/clear-finished  {ids} delete those finished jobs
                               for good (pending/running are kept), so
                               cleared jobs do not return after restart
  GET  /editor/jobs            recent jobs (panel sync)
  GET  /editor/jobs/<id>       job status/result
  POST /editor/chat            {message, context} -> {id, state}
  GET  /editor/chat/<id>       chat reply status

Pairing (mirrors VectorJanMang): the panel shows a 6-digit code; an
agent pairs once and keeps the issued token secret:
  POST /clickchat/pair         {code, agent_name} -> {agentId, token}
  POST /clickchat/jobs         create a job (paired agent, chat-made)
Then send `Authorization: Bearer <token>` on agent requests. Agents on
this PC (loopback) may still connect by name alone, as before; agents
on another device are accepted only when the user turned on "allow
agents on other devices" in the panel AND present a paired token, so
no SSH into the PC is needed (a private network such as Tailscale is
still the route). The code changes after every pairing.

Agent side. Send an X-ClickChat-Agent: <name> header (or agent_name in
the body) so the editor can show which agent is connected; the first
agent to arrive is the connected one, others are refused until the
user disconnects or switches in the editor:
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
  CLICKCHAT_VIDEO_BRIDGE_HOST   default 0.0.0.0 so a paired agent on
                                another device can reach it; remote
                                access stays off until the user allows
                                it in the panel (see pairing above).
                                Set 127.0.0.1 for loopback only.
  CLICKCHAT_VIDEO_BRIDGE_TOKEN  optional shared token for agent side
  CLICKCHAT_VIDEO_BRIDGE_ROOT   data dir (default: this file's folder)
  CLICKCHAT_VIDEO_BRIDGE_ECHO   "1" = answer jobs/chat immediately
                                (plumbing test, no agent needed)
"""
import hashlib
import hmac
import secrets
import ipaddress
import json
import os
import shutil
import subprocess
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

ROOT = Path(os.environ.get(
    "CLICKCHAT_VIDEO_BRIDGE_ROOT", Path(__file__).resolve().parent))
JOBS = ROOT / "jobs"
CHAT = ROOT / "chat"
AGENT_FILE = ROOT / "agent.json"
PAIRING_FILE = ROOT / "pairing.json"
PORT = int(os.environ.get("CLICKCHAT_VIDEO_BRIDGE_PORT", "8189"))
HOST = os.environ.get("CLICKCHAT_VIDEO_BRIDGE_HOST", "0.0.0.0")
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


def _is_private(addr):
    return addr.is_loopback or addr.is_private or any(
        addr in net for net in TAILNETS)


def allowed(ip, path, token_header="", bearer=""):
    """Who may reach which side.

    Editor endpoints are loopback only, always. Agent endpoints:
    loopback agents connect by name as before; an agent on another
    device needs the user's panel opt-in (allow_remote) plus a paired
    Bearer token (or the legacy shared token). Pairing itself follows
    the same opt-in from another device; from this PC it is always
    available so a local agent can pair too.
    """
    addr = _addr(ip)
    if addr is None:
        return False
    if path.startswith("/editor/"):
        return addr.is_loopback
    if addr.is_loopback:
        return True
    if not _is_private(addr):
        return False
    if not load_pairing_state()["allow_remote"]:
        return False
    if path == "/clickchat/pair":
        return True
    if paired_agent(bearer):
        return True
    if TOKEN and hmac.compare_digest(token_header or "", TOKEN):
        return True
    return False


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


def clear_finished_jobs(ids):
    """Delete the named finished (done/error) jobs for good.

    The panel's Clear finished used to hide jobs only in its own
    list, so the bridge's stored jobs came back on the next sync
    after a restart or update. Pending and running jobs are never
    deleted here, whatever ids the caller sends. Returns the ids
    actually cleared. Caller holds the lock.
    """
    cleared = []
    for job_id in ids or []:
        if not isinstance(job_id, str) or not job_id.isalnum():
            continue
        job = load_json(job_path(job_id))
        if not job or job.get("state") not in ("done", "error", "cancelled"):
            continue
        shutil.rmtree(JOBS / job_id, ignore_errors=True)
        if not (JOBS / job_id).exists():
            cleared.append(job_id)
    return cleared


def load_agent_state():
    state = load_json(AGENT_FILE) or {}
    return {"agent": state.get("agent"),
            "blocked_id": state.get("blocked_id"),
            "allowed_name": state.get("allowed_name"),
            "waiting": bool(state.get("waiting"))}


def save_agent_state(state):
    atomic_write_json(AGENT_FILE, state)


def new_pairing_code():
    return f"{secrets.randbelow(1_000_000):06d}"


def load_pairing_state():
    state = load_json(PAIRING_FILE) or {}
    agents = state.get("agents")
    if not state.get("code"):
        # First run: mint the code once and persist it, or every
        # read would show a different code than pairing checks.
        state = {**state, "code": new_pairing_code()}
        save_pairing_state({**state, "allow_remote": bool(
            state.get("allow_remote")),
            "agents": state.get("agents") if isinstance(
                state.get("agents"), list) else [],
            "failures": int(state.get("failures") or 0),
            "locked_until": float(state.get("locked_until") or 0)})
    return {"code": state["code"],
            "allow_remote": bool(state.get("allow_remote")),
            "agents": agents if isinstance(agents, list) else [],
            "failures": int(state.get("failures") or 0),
            "locked_until": float(state.get("locked_until") or 0)}


def save_pairing_state(state):
    atomic_write_json(PAIRING_FILE, state)


def pairing_public(state):
    """What the panel may see: the code and who is paired. Never a
    token or its hash."""
    return {"code": state["code"],
            "allow_remote": state["allow_remote"],
            "paired_agents": [
                {"id": a.get("id"), "name": a.get("name"),
                 "last_seen": a.get("last_seen")}
                for a in state["agents"]]}


def paired_agent(bearer):
    """The paired agent record for a Bearer token, or None. Only the
    token's SHA-256 is stored, so the file alone cannot impersonate
    an agent."""
    if not bearer:
        return None
    digest = hashlib.sha256(bearer.encode()).hexdigest()
    for agent in load_pairing_state()["agents"]:
        if hmac.compare_digest(agent.get("token_hash") or "", digest):
            return agent
    return None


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


def touch_agent(ip, name, paired=None):
    """Register/refresh the connected agent. Returns (agent, error, code).

    The first agent to arrive owns the queue; a different agent is
    refused while one is connected, a disconnected agent stays blocked,
    and after a switch to a named agent only that name may connect.
    """
    if paired:
        who = {"id": paired["id"], "name": paired["name"],
               "named": True, "via": ip, "paired": True}
    else:
        who = agent_identity(ip, name)
    with lock:
        state = load_agent_state()
        if state["blocked_id"] == who["id"]:
            return None, "disconnected by the user in the editor", 403
        allowed = state["allowed_name"]
        if allowed and who["id"] != allowed.lower():
            return None, f"waiting for agent '{allowed}'", 409
        current = state["agent"]
        now = time.time()
        if current and current.get("id") != who["id"]:
            # An unnamed first touch (a probe that sent no name) must
            # not lock the queue against the named agent that follows
            # it, and a connection idle for ten minutes is stale, not
            # a lock: either way the newcomer takes over and any job
            # the old connection held goes back to pending.
            unnamed_current = not current.get("named", True)
            stale = now - float(current.get("last_seen") or 0) > 600
            if (unnamed_current and who["named"]) or stale:
                state["agent"] = None
                release_running_jobs()
                current = None
            else:
                return None, (f"agent '{current.get('name')}' is connected; "
                              "disconnect or switch in the editor first"), 409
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

    def bearer(self):
        auth = self.headers.get("Authorization", "")
        return auth[7:].strip() if auth.lower().startswith("bearer ") else ""

    def authorize(self, path):
        token = self.headers.get("X-ClickChat-Token", "")
        if allowed(self.client_address[0], path, token, self.bearer()):
            return True
        self.send_json({"error": "forbidden"}, 403)
        return False

    def agent_name(self, body=None):
        name = self.headers.get("X-ClickChat-Agent", "")
        if not name and isinstance(body, dict):
            name = body.get("agent_name") or body.get("agent") or ""
        if not name:
            # GETs have no body and a non-ASCII name cannot ride a
            # header, so ?agent_name=<url-encoded> works there.
            query = parse_qs(urlparse(self.path).query)
            name = (query.get("agent_name") or [""])[0]
        return name

    def agent_gate(self, body=None):
        """The connected agent, or None after sending the refusal.

        A paired Bearer token names the agent (the registered name
        wins over anything the request claims); without one, the
        request's own agent_name is used as before."""
        paired = paired_agent(self.bearer())
        if self.bearer() and paired is None:
            self.send_json({"error": "invalid pairing token"}, 403)
            return None
        name = self.agent_name(body)
        agent, error, code = touch_agent(
            self.client_address[0], name, paired=paired)
        if error:
            self.send_json({"error": error}, code)
            return None
        return agent

    def editor_agent(self):
        state = load_agent_state()
        return self.send_json({**state, "queue": queue_counts(),
                               "pairing": pairing_public(
                                   load_pairing_state()),
                               "service": "clickchat-video-bridge"})

    def editor_pairing(self):
        """Panel controls: allow other devices, rotate the code,
        revoke a paired agent. Loopback only (editor side)."""
        body = self.read_json()
        if body is None:
            return self.send_json({"error": "invalid json"}, 400)
        with lock:
            state = load_pairing_state()
            if "allow_remote" in body:
                state["allow_remote"] = bool(body["allow_remote"])
            if body.get("new_code"):
                state["code"] = new_pairing_code()
                state["failures"] = 0
                state["locked_until"] = 0
            revoke = body.get("revoke_agent_id")
            if revoke:
                state["agents"] = [a for a in state["agents"]
                                   if a.get("id") != revoke]
                current = load_agent_state()
                if current["agent"] and \
                        current["agent"].get("id") == revoke:
                    current["agent"] = None
                    save_agent_state(current)
                    release_running_jobs()
            save_pairing_state(state)
        return self.editor_agent()

    def pair(self):
        """POST /clickchat/pair {code, agent_name} -> token, once.

        The code rotates after every successful pairing, so a code
        seen over a shoulder cannot pair a second agent. Repeated
        wrong codes lock pairing for five minutes."""
        body = self.read_json()
        if body is None:
            return self.send_json({"error": "invalid json"}, 400)
        code = str(body.get("code") or "").strip()
        name = str(body.get("agent_name") or body.get("name")
                   or "").strip()[:80]
        if not name:
            return self.send_json(
                {"error": "agent_name is required"}, 400)
        with lock:
            state = load_pairing_state()
            now = time.time()
            if now < state["locked_until"]:
                return self.send_json(
                    {"error": "pairing is locked; wait and try the "
                              "current code from the panel"}, 429)
            if not hmac.compare_digest(code, state["code"]):
                state["failures"] += 1
                if state["failures"] >= 10:
                    state["failures"] = 0
                    state["locked_until"] = now + 300
                    state["code"] = new_pairing_code()
                save_pairing_state(state)
                return self.send_json(
                    {"error": "wrong pairing code"}, 403)
            token = secrets.token_urlsafe(32)
            agent = {"id": "agent_" + uuid.uuid4().hex[:16],
                     "name": name,
                     "token_hash": hashlib.sha256(
                         token.encode()).hexdigest(),
                     "created": now, "last_seen": now}
            state["agents"].append(agent)
            state["code"] = new_pairing_code()
            state["failures"] = 0
            state["locked_until"] = 0
            save_pairing_state(state)
        return self.send_json({"ok": True, "agentId": agent["id"],
                               "agent_id": agent["id"], "name": name,
                               "token": token})

    def editor_agent_disconnect(self):
        body = self.read_json() or {}
        mode = body.get("mode", "disconnect")
        name = str(body.get("name") or "").strip()[:80]
        if mode not in ("disconnect", "switch", "allow", "release"):
            return self.send_json(
                {"error": "mode must be disconnect, switch, allow or release"}, 400)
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
            elif mode == "release":
                # The editor is closing: drop the connection without
                # blocking the agent, so it (or another) can reconnect
                # on the next launch. Running jobs go back to pending.
                state["allowed_name"] = None
                state["blocked_id"] = None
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

    def editor_restart(self):
        """Restart this bridge process and drop the agent connection.

        The panel's Restart bridge used to only report that the bridge
        was already running, which left a stuck agent connection (an
        unnamed probe holding the queue) impossible to clear from the
        editor. A replacement process is spawned with the same
        environment; it retries the bind until this process exits.
        """
        with lock:
            state = load_agent_state()
            state["agent"] = None
            state["blocked_id"] = None
            state["allowed_name"] = None
            state["waiting"] = False
            save_agent_state(state)
            release_running_jobs()
        env = dict(os.environ)
        env["CLICKCHAT_VIDEO_BRIDGE_RESTART_WAIT"] = "1"
        if getattr(sys, "frozen", False):
            cmd = [sys.executable]
        else:
            cmd = [sys.executable, str(Path(__file__).resolve())]
        kwargs = {"env": env, "stdin": subprocess.DEVNULL,
                  "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        if os.name == "nt":
            kwargs["creationflags"] = subprocess.CREATE_NO_WINDOW
        else:
            kwargs["start_new_session"] = True
        try:
            subprocess.Popen(cmd, **kwargs)
        except OSError as e:
            return self.send_json({"error": f"restart failed: {e}"}, 500)
        self.send_json({"ok": True, "restarting": True})
        threading.Timer(0.3, lambda: os._exit(0)).start()

    # -- editor side -------------------------------------------------
    def create_job(self, body=None):
        if body is None:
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
            "commands": body.get("commands") or [],
            "project": body.get("project"),
            "sequence": body.get("sequence"),
            "range": body.get("range"),
            "selection": body.get("selection"),
            "context": body.get("context") or {},
            "panel_language": body.get("panel_language"),
            "command_details": body.get("command_details") or [],
            "camera_preset": body.get("camera_preset"),
            "muse_video_edit": body.get("muse_video_edit"),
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
        if path == "/editor/jobs":
            # The panel syncs its whole list from here, so jobs an
            # agent created from chat (not through the panel) show
            # up too. Recent only: old sessions must not pile up.
            jobs = sorted(list_jobs(), key=lambda j: j.get("updated") or 0,
                          reverse=True)[:30]
            return self.send_json({"jobs": jobs})
        if path == "/muse/ping":
            # A ping is a probe, not a connection: without a name it
            # must not register an "Unnamed agent" that then holds
            # the queue against the named agent that follows. With a
            # name it registers/refreshes that agent as before.
            if self.agent_name() or self.bearer():
                agent = self.agent_gate()
                if agent is None:
                    return
            else:
                agent = load_agent_state()["agent"]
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
        if path == "/editor/pairing":
            return self.editor_pairing()
        if path == "/clickchat/pair":
            return self.pair()
        if path == "/clickchat/jobs":
            # An agent creating a job from chat (folder work etc.).
            # Remote agents reach this only with a paired token.
            body = self.read_json()
            if body is None:
                return self.send_json({"error": "invalid json"}, 400)
            if self.agent_gate(body) is None:
                return
            return self.create_job(body)
        if path == "/editor/restart":
            return self.editor_restart()
        if path == "/editor/jobs":
            return self.create_job()
        if path.startswith("/editor/jobs/") and path.endswith("/cancel"):
            job_id = path[len("/editor/jobs/"):-len("/cancel")]
            with lock:
                job = load_json(job_path(job_id))
                if not job:
                    return self.send_json({"error": "no such job"}, 404)
                if job["state"] in ("pending", "running"):
                    job["state"] = "cancelled"
                    job["updated"] = time.time()
                    atomic_write_json(job_path(job_id), job)
            return self.send_json({"id": job_id, "state": job["state"]})
        if path == "/editor/jobs/clear-finished":
            body = self.read_json()
            if body is None:
                return self.send_json({"error": "invalid json"}, 400)
            with lock:
                cleared = clear_finished_jobs(body.get("ids"))
            return self.send_json({"ok": True, "cleared": cleared})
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
                if job["state"] == "cancelled":
                    return self.send_json({"error": "job is cancelled"}, 409)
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
                    "files": body.get("files") or [],
                    "summary": body.get("summary"),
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
    deadline = time.time() + (15 if os.environ.get(
        "CLICKCHAT_VIDEO_BRIDGE_RESTART_WAIT") == "1" else 0)
    while True:
        try:
            server = ThreadingHTTPServer((HOST, PORT), Handler)
            break
        except OSError:
            if time.time() >= deadline:
                raise
            time.sleep(0.25)
    print(f"[clickchat-video-bridge] http://{HOST}:{PORT} "
          f"root={ROOT} echo={ECHO}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
