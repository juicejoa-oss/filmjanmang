//! ClickChat panel (ClickChat Agent Video Editor): designate a timeline range
//! and/or selected clips, write an instruction, and queue it as an edit-ops
//! job on the local bridge (`assets/bridge/video_bridge.py`, port 8189).
//! The user's own agent claims the job and returns a list of FilmCraft
//! engine operations; returned operations apply on arrival through
//! `Session::execute`, so every change
//! is undoable and the original media is untouched. All network work runs
//! on worker threads; the panel
//! only polls results, so the window never stalls on the bridge.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::i18n;

/// Agent results may run any engine command (user decision 2026-12-18:
/// allow all, masks included). Only an empty command id is rejected.
pub fn operation_allowed(command: &str) -> bool {
    !command.trim().is_empty()
}

#[derive(Clone, Debug, Default)]
pub struct JobRow {
    pub id: String,
    pub prompt: String,
    pub state: String,
    pub note: String,
    pub kind: String,
    pub operations: Vec<Value>,
    /// Per-operation checkbox for the pre-apply review list.
    pub selected_ops: Vec<bool>,
    /// Batch per-file report (`result.files[]`) for the review list.
    pub files: Vec<Value>,
    pub reviewed_files: Vec<bool>,
    pub previewing: bool,
    pub applied: bool,
    /// How many operations actually ran when Apply was pressed, so the
    /// Undo button beside it can take exactly those steps back.
    pub applied_count: usize,
    pub undone: bool,
    /// Agent-reported progress 0..1 while running, when it reports any.
    pub progress: Option<f32>,
    pub progress_note: String,
    /// `operations`, `report` or empty, as the bridge returned it.
    pub result_type: String,
    /// Finished rows start folded; the user unfolds for detail.
    pub expanded: bool,
    /// Returned operations apply themselves on arrival; this stops a
    /// later poll (or a Ctrl+Z by the user) from applying them again.
    pub auto_attempted: bool,
    /// Bridge `updated` epoch seconds (creation time for a job this
    /// panel just queued): the queue list sorts newest first.
    pub updated: f64,
}

/// How full one job's progress bar is: waiting is empty, done (or
/// applied) is full, and a running job shows what the agent reported
/// (animated by the caller when it reported nothing).
fn job_fraction(job: &JobRow) -> f32 {
    match job.state.as_str() {
        "done" => 1.0,
        "running" | "claimed" => job.progress.unwrap_or(0.0).clamp(0.0, 1.0),
        "error" => job.progress.unwrap_or(0.0).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// A job the agent finished but the user has not applied yet is not
/// "done" from the user's seat: the timeline still shows the old edit.
fn awaiting_apply(job: &JobRow) -> bool {
    job.state == "done" && !job.operations.is_empty() && !job.applied && !job.previewing
}

/// Human-readable one-liner for one returned operation, for the
/// pre-apply review list. The agent may attach `description`; otherwise
/// the command and its key parameters are spelled out.
fn operation_summary(op: &Value) -> String {
    if let Some(d) = op.get("description").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
        return d.to_owned();
    }
    let command = op.get("command").and_then(Value::as_str).unwrap_or("?");
    let params = op.get("params");
    let mut bits = Vec::new();
    if let Some(params) = params.and_then(Value::as_object) {
        for key in ["clip", "clipId", "track", "start", "startSec", "end", "endSec", "time", "timeSec", "value", "text", "name"] {
            if let Some(v) = params.get(key) {
                bits.push(format!("{key}={v}"));
            }
        }
    }
    if bits.is_empty() { command.to_owned() } else { format!("{command} ({})", bits.join(", ")) }
}

/// The only three states the user sees: running, done, failed.
/// A job that came back as a report (no operations, no per-file
/// results) did not edit anything, so it counts as failed, never as
/// a success. A job whose operations wait for Apply is done: the
/// work is finished, the buttons beside it say what is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobClass {
    Running,
    Done,
    Failed,
}

fn job_class(job: &JobRow) -> JobClass {
    match job.state.as_str() {
        "error" => JobClass::Failed,
        "done" if job.operations.is_empty() && job.files.is_empty() && !job.applied => JobClass::Failed,
        "done" => JobClass::Done,
        _ => JobClass::Running,
    }
}

fn job_finished(job: &JobRow) -> bool {
    job_class(job) != JobClass::Running
}

enum Event {
    AgentInfo(Result<Value, String>),
    JobCreated { prompt: String, kind: String, result: Result<String, String> },
    JobUpdated { id: String, result: Result<Value, String> },
    JobList(Result<Value, String>),
    JobsCleared(Result<Value, String>),
    AgentDisconnected(Result<Value, String>),
    BridgeRestarted(Result<Value, String>),
}

/// Copy one bridge job object into a panel row.
fn apply_job_json(row: &mut JobRow, job: &Value) {
    if let Some(updated) = job.get("updated").and_then(Value::as_f64) {
        row.updated = updated;
    } else if let Some(created) = job.get("created").and_then(Value::as_f64) {
        row.updated = created;
    }
    row.state = job.get("state").and_then(Value::as_str).unwrap_or("?").to_owned();
    row.progress = job.get("progress").and_then(Value::as_f64).map(|p| p as f32);
    row.progress_note = job.get("progress_note").and_then(Value::as_str).unwrap_or_default().to_owned();
    if let Some(result) = job.get("result") {
        row.result_type = result.get("result_type").and_then(Value::as_str).unwrap_or_default().to_owned();
        row.note = result.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();
        row.operations = result.get("operations").and_then(Value::as_array).cloned().unwrap_or_default();
        if row.selected_ops.len() != row.operations.len() {
            row.selected_ops = vec![true; row.operations.len()];
        }
        row.files = result.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
        if row.reviewed_files.len() != row.files.len() {
            row.reviewed_files = vec![false; row.files.len()];
        }
    }
    if let Some(error) = job.get("error").and_then(Value::as_str) {
        row.note = error.to_owned();
    }
}

/// One organized command in step 3: a single edit the user confirms
/// before anything is sent to the agent in step 4.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandItem {
    pub text: String,
    pub confirmed: bool,
    /// Timeline In/Out captured when the command was added. The pins
    /// are cleared from the timeline at that moment, so the next
    /// command can point at a new range without the old one lingering.
    pub range_in: Option<f64>,
    pub range_out: Option<f64>,
    /// Timeline clips selected when the command was added, captured
    /// with the range so clicking into the panel cannot lose them.
    pub clip_ids: Vec<u64>,
}

/// Split a free-form instruction into single commands: one per line,
/// semicolon or sentence. Empty pieces drop out.
fn split_commands(instruction: &str) -> Vec<String> {
    instruction
        .split(['\n', ';', '。'])
        .flat_map(|part| part.split(". "))
        .map(|part| part.trim().trim_end_matches('.').trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}


/// How much work the queue holds, for the mini window: counts and the
/// overall fraction. This session's job rows win; the bridge's counts
/// cover a queue from before the editor restarted. A job waiting to be
/// applied does not count as done yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QueueSummary {
    pub total: usize,
    pub pending: usize,
    pub running: usize,
    pub done: usize,
    pub error: usize,
    pub overall: f32,
}

/// Queue display order: newest job first, whatever its state, so
/// the record the user just made sits at the top. Ties (same
/// bridge timestamp) fall back to insertion order, newest last-in
/// first.
fn job_order(jobs: &[JobRow]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by(|&a, &b| {
        jobs[b]
            .updated
            .partial_cmp(&jobs[a].updated)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.cmp(&a))
    });
    order
}

fn queue_summary(state: &ClickChatState) -> QueueSummary {
    // The bridge counts only stand in before the first job-list sync
    // of the session. After that the panel rows are the truth, even
    // when empty: clearing finished jobs emptied the list while the
    // bridge counts still said done 4, and the two disagreed.
    if state.jobs.is_empty() && !state.jobs_synced {
        let [total, pending, running, done, error] = state.bridge_queue;
        let current = state.bridge_current.as_ref().and_then(|(_, p, _)| *p).unwrap_or(0.0);
        let overall = if total == 0 { 0.0 } else { (done as f32 + error as f32 + current) / total as f32 };
        return QueueSummary { total, pending: pending + running, running, done, error, overall: overall.clamp(0.0, 1.0) };
    }
    let done = state.jobs.iter().filter(|j| job_class(j) == JobClass::Done).count();
    let error = state.jobs.iter().filter(|j| job_class(j) == JobClass::Failed).count();
    let running = state.jobs.iter().filter(|j| job_class(j) == JobClass::Running).count();
    let running_progress: f32 =
        state.jobs.iter().filter(|j| job_class(j) == JobClass::Running).map(job_fraction).sum();
    QueueSummary {
        total: state.jobs.len(),
        pending: running,
        running,
        done,
        error,
        overall: ((done + error) as f32 + running_progress) / state.jobs.len() as f32,
    }
}

#[derive(Default)]
pub struct ClickChatState {
    instruction: String,
    /// Step 3's organized commands, awaiting confirmation.
    commands: Vec<CommandItem>,
    /// Prompt of the most recently queued job, for the copy-a-message
    /// button that tells an outside agent (e.g. Muse) to pick it up.
    last_queued_prompt: Option<String>,
    jobs: Vec<JobRow>,
    status: String,
    bridge_ok: Option<bool>,
    /// Something answers on the bridge port but is not a current
    /// FilmJanMang bridge (an old development bridge, typically):
    /// starting another bridge cannot fix that, so say so instead.
    bridge_conflict: bool,
    /// The agent connected to the bridge queue, as the bridge reports it.
    agent_name: Option<String>,
    /// Pairing (VectorJanMang-style): the 6-digit code the panel
    /// shows, whether agents on other devices may connect, and who
    /// is paired (id, name). Tokens never reach the panel.
    pairing_code: Option<String>,
    pairing_allow_remote: bool,
    paired_agents: Vec<(String, String)>,
    agent_waiting: bool,
    agent_allowed: Option<String>,
    /// Seconds since the agent last touched the bridge, at fetch time.
    agent_seen_ago: Option<f64>,
    /// Queue counts from the bridge (survives an editor restart, unlike
    /// this session's job rows): total, pending, running, done, error.
    bridge_queue: [usize; 5],
    /// The bridge job list has synced at least once this session, so
    /// the panel rows (even an empty list after clearing) are the
    /// queue's truth and the bridge counts no longer stand in.
    jobs_synced: bool,
    bridge_current: Option<(String, Option<f32>, String)>,
    last_poll: f64,
    pinged: bool,
    bridge_autostart_tried: bool,
    /// The diagnostics button was pressed this session, so the panel
    /// can say the copy happened next to the button itself.
    diagnostics_copied: bool,
    /// Consent dialog open: diagnostics now include the personal
    /// skill file, so copying waits for an explicit confirmation.
    diagnostics_confirm: bool,
    /// Queue filter: 0 all, 1 running, 2 done, 3 failed.
    queue_filter: u8,
    /// The user pressed Execute once with no range or clip target and
    /// saw the warning; a second press queues anyway.
    confirm_no_target: bool,
    /// Apply-ready job ids already shown, so a newly finished job can
    /// scroll itself into view once.
    seen_apply_ids: Vec<String>,
    /// Jobs the user cleared; list sync must not resurrect them.
    dismissed_ids: Vec<String>,
    tx: Option<Sender<Event>>,
    rx: Option<Receiver<Event>>,
}

impl ClickChatState {
    fn sender(&mut self) -> Sender<Event> {
        if self.tx.is_none() {
            let (tx, rx) = channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        match &self.tx {
            Some(tx) => tx.clone(),
            None => channel().0,
        }
    }

    fn drain(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                Event::AgentInfo(result) => match result {
                    Ok(info) => {
                        self.bridge_ok = Some(true);
                        let agent = info.get("agent");
                        self.agent_name =
                            agent.and_then(|a| a.get("name")).and_then(Value::as_str).map(str::to_owned);
                        self.agent_waiting = info.get("waiting").and_then(Value::as_bool).unwrap_or(false);
                        let pairing = info.get("pairing");
                        self.pairing_code =
                            pairing.and_then(|p| p.get("code")).and_then(Value::as_str).map(str::to_owned);
                        self.pairing_allow_remote =
                            pairing.and_then(|p| p.get("allow_remote")).and_then(Value::as_bool).unwrap_or(false);
                        self.paired_agents = pairing
                            .and_then(|p| p.get("paired_agents"))
                            .and_then(Value::as_array)
                            .map(|list| {
                                list.iter()
                                    .filter_map(|a| {
                                        Some((
                                            a.get("id").and_then(Value::as_str)?.to_owned(),
                                            a.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                                        ))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.agent_allowed =
                            info.get("allowed_name").and_then(Value::as_str).map(str::to_owned);
                        let last_seen = agent.and_then(|a| a.get("last_seen")).and_then(Value::as_f64);
                        self.agent_seen_ago = last_seen.map(|seen| {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs_f64())
                                .unwrap_or(seen);
                            (now - seen).max(0.0)
                        });
                        let queue = info.get("queue");
                        let count = |key: &str| {
                            queue.and_then(|q| q.get(key)).and_then(Value::as_u64).unwrap_or(0) as usize
                        };
                        self.bridge_queue =
                            [count("total"), count("pending"), count("running"), count("done"), count("error")];
                        self.bridge_current = queue.and_then(|q| q.get("current")).and_then(|c| {
                            let prompt = c.get("prompt").and_then(Value::as_str)?.to_owned();
                            let progress = c.get("progress").and_then(Value::as_f64).map(|v| v as f32);
                            let note =
                                c.get("progress_note").and_then(Value::as_str).unwrap_or_default().to_owned();
                            Some((prompt, progress, note))
                        });
                    }
                    Err(e) => {
                        self.bridge_ok = Some(false);
                        // A refused connection is simply "not running".
                        // Anything else means something answered on the
                        // port that is not a current bridge.
                        self.bridge_conflict = !e.contains("connection failed");
                    }
                },
                Event::JobCreated { prompt, kind, result } => match result {
                    Ok(id) => {
                        self.bridge_ok = Some(true);
                        self.last_queued_prompt = Some(prompt.clone());
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs_f64())
                            .unwrap_or(0.0);
                        self.jobs.push(JobRow { id, prompt, kind, state: "pending".into(), updated: now, ..Default::default() });
                        self.status = tl!("Queued. The status changes when the agent picks it up.").into();
                    }
                    Err(e) => {
                        self.bridge_ok = Some(false);
                        self.status = tlf!("Could not queue the job: {error}", error = e);
                    }
                },
                Event::JobUpdated { id, result } => {
                    if let Ok(job) = result
                        && let Some(row) = self.jobs.iter_mut().find(|j| j.id == id)
                    {
                        apply_job_json(row, &job);
                    }
                }
                Event::JobList(result) => {
                    // Sync with the bridge's whole recent list, so a
                    // job the agent created from chat (never through
                    // this panel) still shows as done/failed here.
                    // The agent endpoint answering while the job list
                    // does not is the old-bridge signature: it predates
                    // GET /editor/jobs, so panel sync and auto-apply
                    // cannot work until it is closed.
                    self.bridge_conflict = result.is_err() && self.bridge_ok == Some(true);
                    if let Ok(value) = result
                        && let Some(list) = value.get("jobs").and_then(Value::as_array)
                    {
                        self.jobs_synced = true;
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs_f64())
                            .unwrap_or(0.0);
                        for job in list {
                            let Some(id) = job.get("id").and_then(Value::as_str) else { continue };
                            if self.dismissed_ids.iter().any(|d| d == id) {
                                continue;
                            }
                            if let Some(row) = self.jobs.iter_mut().find(|j| j.id == id) {
                                apply_job_json(row, job);
                            } else {
                                let mut row = JobRow {
                                    id: id.to_owned(),
                                    prompt: job.get("prompt").and_then(Value::as_str).unwrap_or_default().to_owned(),
                                    kind: job.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned(),
                                    ..Default::default()
                                };
                                apply_job_json(&mut row, job);
                                // A finished job first seen long after
                                // it finished belongs to an earlier
                                // session: show it, never re-apply it.
                                // One that just finished (chat-created
                                // while the panel is open) auto-applies
                                // like a panel job.
                                let updated = job.get("updated").and_then(Value::as_f64).unwrap_or(0.0);
                                if row.state == "done" && !row.operations.is_empty() && now - updated > 120.0 {
                                    row.auto_attempted = true;
                                    row.applied = true;
                                }
                                self.jobs.push(row);
                            }
                        }
                        // Recent only; running jobs are never dropped.
                        while self.jobs.len() > 30 {
                            let Some(pos) = self.jobs.iter().position(|j| job_finished(j)) else { break };
                            self.jobs.remove(pos);
                        }
                    }
                }
                Event::JobsCleared(result) => {
                    // The bridge deleted the cleared jobs for good, so
                    // they cannot return on a later sync. On failure
                    // they stay dismissed for this session only, and
                    // the status line says clearing did not stick.
                    match result {
                        Ok(value) => {
                            // Keep the bridge counts in step until the
                            // next poll replaces them.
                            let cleared = value.get("cleared").and_then(Value::as_array).map_or(0, |ids| ids.len());
                            self.bridge_queue[0] = self.bridge_queue[0].saturating_sub(cleared);
                            let from_done = cleared.min(self.bridge_queue[3]);
                            self.bridge_queue[3] -= from_done;
                            self.bridge_queue[4] = self.bridge_queue[4].saturating_sub(cleared - from_done);
                        }
                        Err(e) => {
                            self.status = tlf!("Could not clear finished jobs in the bridge: {error}", error = e);
                        }
                    }
                }
                Event::AgentDisconnected(result) => match result {
                    Ok(_) => {
                        self.agent_name = None;
                        self.agent_waiting = false;
                        self.pinged = false;
                        self.status = tl!("Agent disconnected. Connect the agent you want to use.").into();
                    }
                    Err(e) => {
                        self.status = tlf!("Could not disconnect the agent: {error}", error = e);
                    }
                },
                Event::BridgeRestarted(result) => match result {
                    Ok(_) => {
                        self.agent_name = None;
                        self.agent_waiting = false;
                        self.bridge_ok = None;
                        self.pinged = false;
                        self.status = tl!("Bridge restarted. The agent connection was cleared.").into();
                    }
                    Err(e) => {
                        self.status = tlf!("Could not restart the bridge: {error}", error = e);
                    }
                },
            }
        }
        // No auto-mini on job start: a running full window never
        // converts (see app.rs logic_inner).
    }
}

/// The program is closing (window close or tray Quit): drop the agent
/// connection in the bridge so no stale agent stays "connected", and
/// running jobs go back to pending. Release, not disconnect: the same
/// agent may reconnect on the next launch. Blocking but short (the
/// bridge is loopback); errors are ignored on the way out.
pub(crate) fn release_agent_on_exit() {
    let _ = http("POST", "/editor/agent/disconnect", Some(&json!({"mode": "release"})));
}

fn bridge_port() -> u16 {
    std::env::var("CLICKCHAT_VIDEO_BRIDGE_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(8189)
}

/// One HTTP/1.0 JSON request to the loopback bridge. Blocking; callers run
/// this on a worker thread.
fn http(method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], bridge_port()));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
        .map_err(|e| format!("127.0.0.1:{} connection failed ({e})", bridge_port()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(request.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).map_err(|e| e.to_string())?;
    let (head, text) = raw.split_once("\r\n\r\n").ok_or("The bridge sent an empty response")?;
    let status: u32 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let value: Value = serde_json::from_str(text).map_err(|_| format!("Could not read the bridge response: {text}"))?;
    if (200..300).contains(&status) {
        Ok(value)
    } else {
        Err(value.get("error").and_then(Value::as_str).unwrap_or("Bridge error").to_owned())
    }
}

fn spawn<F>(tx: Sender<Event>, work: F)
where
    F: FnOnce() -> Event + Send + 'static,
{
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
}

/// Where the bridge keeps its queue data. Installed builds live in a
/// folder the user may not write to (Program Files), so the data goes
/// under the per-user app data folder, never beside the executable.
fn bridge_data_root() -> Option<std::path::PathBuf> {
    if let Ok(root) = std::env::var("CLICKCHAT_VIDEO_BRIDGE_ROOT") {
        return Some(root.into());
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|base| std::path::PathBuf::from(base).join("FilmJanMang").join("bridge"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Starts the bridge hidden (no console window on Windows). The
/// installed build ships `filmjanmang-bridge.exe` beside the app, so
/// no Python is needed on the user's PC; the Python script beside the
/// app (or at `CLICKCHAT_VIDEO_BRIDGE_SCRIPT`) is the development
/// fallback. Returns what was started, for the status line.
fn start_bridge() -> Result<std::path::PathBuf, String> {
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let mut exe_candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("CLICKCHAT_VIDEO_BRIDGE_EXE") {
        exe_candidates.push(p.into());
    }
    if let Some(dir) = &exe_dir {
        exe_candidates.push(dir.join("filmjanmang-bridge.exe"));
        exe_candidates.push(dir.join("bridge/filmjanmang-bridge.exe"));
    }
    let mut cmd = if let Some(bridge_exe) = exe_candidates.iter().find(|p| p.is_file()) {
        let mut cmd = std::process::Command::new(bridge_exe);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        (cmd, bridge_exe.clone())
    } else {
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(p) = std::env::var("CLICKCHAT_VIDEO_BRIDGE_SCRIPT") {
            candidates.push(p.into());
        }
        if let Some(dir) = &exe_dir {
            candidates.push(dir.join("assets/bridge/video_bridge.py"));
            candidates.push(dir.join("bridge/video_bridge.py"));
        }
        candidates.push("assets/bridge/video_bridge.py".into());
        let script = candidates
            .iter()
            .find(|p| p.is_file())
            .ok_or_else(|| tl!("Bridge not found (filmjanmang-bridge.exe)").to_owned())?;
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut cmd = std::process::Command::new(python);
        cmd.arg(script).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        (cmd, script.clone())
    };
    if let Some(root) = bridge_data_root() {
        let _ = std::fs::create_dir_all(&root);
        cmd.0.env("CLICKCHAT_VIDEO_BRIDGE_ROOT", &root);
    }
    cmd.0.env("CLICKCHAT_VIDEO_BRIDGE_PORT", bridge_port().to_string());
    // The bridge binds every interface so a paired agent on another
    // device can reach it without SSH, but the bridge itself refuses
    // other-device access until the user allows it in the panel, and
    // then only with a paired token. Editor endpoints stay loopback.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.0.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.0.spawn().map_err(|e| tlf!("Could not start the bridge: {error}", error = e))?;
    Ok(cmd.1)
}

/// The Windows product name and build from the registry, for the
/// diagnostics copy. Read once; no user name or path is involved.
#[cfg(windows)]
fn windows_version() -> String {
    use std::sync::OnceLock;
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let mut cmd = std::process::Command::new("reg");
            cmd.args(["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion"]);
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let Ok(out) = cmd.output() else { return "Windows".to_owned() };
            let text = String::from_utf8_lossy(&out.stdout);
            let field = |name: &str| {
                text.lines()
                    .find(|line| line.trim_start().starts_with(name))
                    .map(|line| line.split_whitespace().skip(2).collect::<Vec<_>>().join(" ")).filter(|value| !value.is_empty())
            };
            let product = field("ProductName").unwrap_or_else(|| "Windows".to_owned());
            match (field("DisplayVersion"), field("CurrentBuildNumber")) {
                (Some(display), Some(build)) => format!("{product} {display} (build {build})"),
                (None, Some(build)) => format!("{product} (build {build})"),
                _ => product,
            }
        })
        .clone()
}

#[cfg(not(windows))]
fn windows_version() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// What the diagnostics button copies: enough for a beta tester to
/// paste into the feedback form, nothing personal — no file paths,
/// no user name, no token, no media content.
/// The personal skill file next to the executable, if present.
/// Included in diagnostics only after the consent dialog.
fn personal_skill_text() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("AGENT_SKILL_PERSONAL.md");
    let text = std::fs::read_to_string(path).ok()?;
    const MAX: usize = 20_000;
    if text.chars().count() > MAX {
        Some(format!("{}\n...[truncated]", text.chars().take(MAX).collect::<String>()))
    } else { Some(text) }
}

fn diagnostics_text(app: &FilmcraftApp) -> String {
    let bridge = match app.clickchat.bridge_ok {
        Some(true) => "connected",
        Some(false) => "not connected",
        None => "checking",
    };
    let agent = app.clickchat.agent_name.as_deref().unwrap_or("none");
    let last_seen = app.clickchat.agent_seen_ago.map(|ago| format!("{} ago", fmt_ago_en(ago))).unwrap_or_else(|| "unknown".to_owned());
    format!(
        "FilmJanMang diagnostics\nVersion: {}\nOS: {}\nBridge: {bridge} (port {})\nAgent: {agent}\nAgent last seen: {last_seen}\nPaired agents: {}\nAllow agents on other devices: {}\nPanel language: {}\nInterface language: {}\n",
        crate::os_window::display_version(),
        windows_version(),
        bridge_port(),
        app.clickchat.paired_agents.len(),
        if app.clickchat.pairing_allow_remote { "yes" } else { "no" },
        i18n::code(panel_lang(app)),
        // The panel draws in its own language, so `i18n::lang()` here
        // would report the panel's, not the menus'. `ui.language` is
        // the code the interface actually shows.
        app.ui.language,
    ) + &match personal_skill_text() {
        Some(personal) => format!("\n--- AGENT_SKILL_PERSONAL.md (personal skill, included with consent) ---\n{personal}\n"),
        None => "\n--- AGENT_SKILL_PERSONAL.md: not found ---\n".to_owned(),
    }
}

fn fmt_time(sec: f64) -> String {
    let total = sec.max(0.0);
    format!("{}:{:05.2}", (total / 60.0) as u64, total % 60.0)
}

/// How long ago, in days/hours/minutes/seconds with zero units left
/// out: 2157 seconds is "35 minutes 57 seconds", never "0 days ...".
/// Diagnostics are pasted into feedback forms and read by the
/// developer, so their duration is always English; the panel's own
/// "last seen" line uses the localized `fmt_ago` instead. Mixing the
/// two gave "17 분 46 초 ago".
fn fmt_ago_en(ago: f64) -> String {
    let total = ago.round().max(0.0) as i64;
    let units = [
        (total / 86_400, "days"),
        (total % 86_400 / 3_600, "hours"),
        (total % 3_600 / 60, "minutes"),
        (total % 60, "seconds"),
    ];
    let parts: Vec<String> = units.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| format!("{n} {unit}")).collect();
    if parts.is_empty() { "0 seconds".to_owned() } else { parts.join(" ") }
}

fn fmt_ago(ago: f64) -> String {
    let total = ago.round().max(0.0) as i64;
    let units = [
        (total / 86_400, tl!("days")),
        (total % 86_400 / 3_600, tl!("hours")),
        (total % 3_600 / 60, tl!("minutes")),
        (total % 60, tl!("seconds")),
    ];
    let parts: Vec<String> = units.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| format!("{n} {unit}")).collect();
    if parts.is_empty() { format!("0 {}", tl!("seconds")) } else { parts.join(" ") }
}

/// The language the ClickChat panel draws in: its own preference
/// (`general.clickchatLanguage`, Korean by default), or the interface
/// language when that preference says `app`. The menus keep the
/// interface language either way.
fn panel_lang(app: &FilmcraftApp) -> i18n::Lang {
    match app.session.prefs.general.clickchat_language.as_str() {
        "app" => i18n::lang(),
        code => i18n::code_lang(code).unwrap_or_else(|| i18n::code_lang("ko").unwrap_or(i18n::Lang::EN)),
    }
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect) {
    show_salted(app, ui, rect, "panel");
}

/// What the mini window's top window-switch row asked for. The row
/// carries the same buttons, in the same order, as the full window's
/// top right: mini window, full screen, minimize, restore, close.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiniAction {
    #[default]
    None,
    /// The user grabbed the mini window's top bar to move it.
    Drag,
    FullWindow,
    Fullscreen,
    Minimize,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MiniIcon {
    Mini,
    Fullscreen,
    Minimize,
    Restore,
    Close,
}

/// One caption-style icon button of the mini window's top row, drawn
/// to match the full window's top-right buttons.
pub(crate) fn mini_window_button(ui: &mut egui::Ui, icon: MiniIcon, label: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34.0, 28.0), egui::Sense::click());
    let response = response.on_hover_text(label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    {
        let painter = ui.painter();
        let hovered = response.hovered();
        if selected || hovered {
            let fill = if icon == MiniIcon::Close && hovered {
                egui::Color32::from_rgb(196, 43, 28)
            } else {
                ui.style().interact(&response).bg_fill
            };
            painter.rect_filled(rect, 4.0, fill);
        }
        let color = if icon == MiniIcon::Close && hovered {
            egui::Color32::WHITE
        } else {
            ui.visuals().strong_text_color()
        };
        let stroke = egui::Stroke::new(1.4, color);
        let c = rect.center();
        let line = |a: egui::Pos2, b: egui::Pos2| painter.line_segment([a, b], stroke);
        let at = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y);
        match icon {
            MiniIcon::Mini => {
                // Monitor: screen, stand and base.
                painter.rect_stroke(egui::Rect::from_min_max(at(-7.0, -5.0), at(7.0, 3.0)), 1.0, stroke, egui::StrokeKind::Inside);
                line(at(0.0, 3.0), at(0.0, 6.0));
                line(at(-4.0, 6.0), at(4.0, 6.0));
            }
            MiniIcon::Fullscreen => {
                // Diagonal arrows to the top-right and bottom-left.
                line(at(1.0, -1.0), at(6.0, -6.0));
                line(at(2.0, -6.0), at(6.0, -6.0));
                line(at(6.0, -6.0), at(6.0, -2.0));
                line(at(-1.0, 1.0), at(-6.0, 6.0));
                line(at(-2.0, 6.0), at(-6.0, 6.0));
                line(at(-6.0, 6.0), at(-6.0, 2.0));
            }
            MiniIcon::Minimize => {
                line(at(-6.0, 1.0), at(6.0, 1.0));
            }
            MiniIcon::Restore => {
                // Two overlapping squares; only the back one's top and
                // right edges show, as in a window restore glyph.
                painter.rect_stroke(egui::Rect::from_min_max(at(-6.0, -1.0), at(3.0, 7.0)), 0.0, stroke, egui::StrokeKind::Inside);
                line(at(-2.0, -6.0), at(7.0, -6.0));
                line(at(7.0, -6.0), at(7.0, 3.0));
                line(at(3.0, 3.0), at(7.0, 3.0));
                line(at(-2.0, -6.0), at(-2.0, -1.0));
            }
            MiniIcon::Close => {
                line(at(-5.0, -5.0), at(5.0, 5.0));
                line(at(5.0, -5.0), at(-5.0, 5.0));
            }
        }
    }
    response.clicked()
}

/// The mini window: progress only (which agent is connected, how much
/// work the queue holds and how far it has got). No web page here;
/// that belongs to the full window. The top row carries the same
/// window-switch buttons as the full window's top right, in the same
/// order: mini window (shown selected), full screen, minimize,
/// restore to the full window, close.
pub fn show_mini(app: &mut FilmcraftApp, ui: &mut egui::Ui) -> MiniAction {
    let lang = panel_lang(app);
    i18n::in_lang(lang, || {
        poll_bridge(app, ui.ctx());
        let summary = queue_summary(&app.clickchat);
        let mut action = MiniAction::None;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                // No native title bar in mini mode: the bar left of
                // the window-switch buttons is the drag handle.
                let drag_width = (ui.available_width() - 5.0 * 36.0).max(60.0);
                let (drag_rect, drag) = ui.allocate_exact_size(egui::vec2(drag_width, 28.0), egui::Sense::click_and_drag());
                ui.painter().text(
                    egui::pos2(drag_rect.min.x + 2.0, drag_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "ClickChat",
                    egui::FontId::proportional(14.0),
                    ui.visuals().strong_text_color(),
                );
                if drag.drag_started() {
                    action = MiniAction::Drag;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Right-to-left: added in reverse so the row reads
                    // mini, full screen, minimize, restore, close.
                    if mini_window_button(ui, MiniIcon::Close, tl!("Close"), false) {
                        action = MiniAction::Close;
                    }
                    if mini_window_button(ui, MiniIcon::Restore, tl!("Go to full window"), false) {
                        action = MiniAction::FullWindow;
                    }
                    if mini_window_button(ui, MiniIcon::Minimize, tl!("Minimize"), false) {
                        action = MiniAction::Minimize;
                    }
                    if mini_window_button(ui, MiniIcon::Fullscreen, tl!("Full screen"), false) {
                        action = MiniAction::Fullscreen;
                    }
                    // Already in the mini window: shown selected, no-op.
                    let _ = mini_window_button(ui, MiniIcon::Mini, tl!("Mini window"), true);
                });
            });
            ui.separator();
            match (&app.clickchat.agent_name, app.clickchat.bridge_ok) {
                (Some(name), _) => {
                    ui.label(tlf!("Agent: {name}", name = name));
                    if let Some(ago) = app.clickchat.agent_seen_ago {
                        ui.label(tlf!("Last seen {ago} ago", ago = fmt_ago(ago)));
                    }
                }
                (None, Some(false)) => {
                    ui.label(tl!("Bridge not connected"));
                }
                (None, _) if app.clickchat.agent_waiting => {
                    ui.label(tl!("Waiting for an agent to connect…"));
                }
                (None, _) => {
                    ui.label(tl!("No agent connected yet"));
                }
            }
            ui.separator();
            if summary.total == 0 {
                ui.label(tl!("No jobs in the queue"));
            } else {
                ui.add(
                    egui::ProgressBar::new(summary.overall)
                        .text(tlf!(
                            "{done} of {total} done ({percent}%)",
                            done = summary.done,
                            total = summary.total,
                            percent = (summary.overall * 100.0).round() as i64
                        ))
                        .animate(summary.running > 0),
                );
                ui.label(tlf!(
                    "Running {running} · Done {done} · Failed {error}",
                    running = summary.pending,
                    done = summary.done,
                    error = summary.error
                ));
                let current = app
                    .clickchat
                    .jobs
                    .iter()
                    .find(|j| j.state == "running" || j.state == "claimed")
                    .map(|j| (j.prompt.clone(), j.progress, j.progress_note.clone()))
                    .or_else(|| app.clickchat.bridge_current.clone());
                if let Some((prompt, progress, note)) = current {
                    ui.separator();
                    ui.label(prompt);
                    let mut bar = egui::ProgressBar::new(progress.unwrap_or(0.0).clamp(0.0, 1.0)).animate(true);
                    if let Some(progress) = progress {
                        bar = bar.text(format!("{}%", (progress.clamp(0.0, 1.0) * 100.0).round() as i64));
                    }
                    ui.add(bar);
                    if !note.is_empty() {
                        ui.label(note);
                    }
                }
            }
        });
        action
    })
}


/// Drain bridge events, start the bridge once if it is down, and poll
/// the agent connection plus pending jobs about every two seconds.
pub(crate) fn poll_bridge(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    app.clickchat.drain();
    // No review gate: returned operations apply to the timeline as
    // soon as they arrive, through the normal command path, so the
    // undo history holds every step and Ctrl+Z walks back. The user
    // plays the result and points at whatever should be reverted or
    // fixed, instead of approving operations one by one beforehand.
    for i in 0..app.clickchat.jobs.len() {
        let job = &app.clickchat.jobs[i];
        if job.state != "done" || job.operations.is_empty() || job.applied || job.auto_attempted {
            continue;
        }
        let operations = job.operations.clone();
        let mut done = 0usize;
        let mut errors = Vec::new();
        for op in &operations {
            let command = op.get("command").and_then(Value::as_str).unwrap_or_default();
            if !operation_allowed(command) {
                errors.push(tlf!("Disallowed command: {command}", command));
                continue;
            }
            let params = op.get("params").cloned().unwrap_or_else(|| json!({}));
            match app.session.execute(command, params) {
                Ok(_) => done += 1,
                Err(e) => errors.push(format!("{command}: {e}")),
            }
        }
        let job = &mut app.clickchat.jobs[i];
        job.auto_attempted = true;
        job.applied_count = done;
        if done > 0 {
            job.applied = true;
        }
        if !errors.is_empty() {
            let failure = tlf!("Applied {count}; failed: {errors}", count = done, errors = errors.join(" / "));
            job.note = if job.note.is_empty() { failure } else { format!("{}\n{failure}", job.note) };
            if done == 0 {
                job.state = "error".into();
            }
        }
        app.clickchat.status = if errors.is_empty() {
            tlf!("Applied {count} edit operations.", count = done)
        } else {
            job.note.clone()
        };
    }
    if app.clickchat.bridge_ok == Some(false) && !app.clickchat.bridge_autostart_tried {
        app.clickchat.bridge_autostart_tried = true;
        match start_bridge() {
            Ok(script) => {
                let _ = script;
                app.clickchat.status = tl!("Started the bridge.").into();
                app.clickchat.bridge_ok = None;
                app.clickchat.pinged = false;
            }
            Err(e) => app.clickchat.status = e,
        }
    }
    if !app.clickchat.pinged || now - app.clickchat.last_poll > 2.0 {
        app.clickchat.pinged = true;
        app.clickchat.last_poll = now;
        ctx.request_repaint_after(Duration::from_secs(2));
        let tx = app.clickchat.sender();
        spawn(tx, || Event::AgentInfo(http("GET", "/editor/agent", None)));
        let tx = app.clickchat.sender();
        spawn(tx, || Event::JobList(http("GET", "/editor/jobs", None)));
    }
}

/// The panel language selector, at the top of the panel where a
/// first-time user can see it. The panel language is separate from
/// the menu language on purpose.
fn show_language_selector(app: &mut FilmcraftApp, ui: &mut egui::Ui, salt: &'static str) {
    ui.horizontal(|ui| {
        ui.label(tl!("ClickChat Language"));
        let current = app.session.prefs.general.clickchat_language.clone();
        let shown = if current == "app" {
            tl!("Follow Interface Language").to_owned()
        } else {
            i18n::LANGUAGES
                .iter()
                .find(|(code, _)| *code == current)
                .map(|(_, name)| (*name).to_owned())
                .unwrap_or_else(|| current.clone())
        };
        let mut chosen: Option<&str> = None;
        egui::ComboBox::from_id_salt(("clickchat.language", salt)).selected_text(shown).show_ui(ui, |ui| {
            if ui.selectable_label(current == "app", tl!("Follow Interface Language")).clicked() {
                chosen = Some("app");
            }
            for (code, name) in i18n::LANGUAGES {
                if ui.selectable_label(current == *code, *name).clicked() {
                    chosen = Some(*code);
                }
            }
        });
        if let Some(code) = chosen
            && code != current
        {
            let _ = app.session.execute("prefs.set", json!({"key": "general.clickchatLanguage", "value": code}));
        }
    });
}

fn show_salted(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, salt: &'static str) {
    // Everything the panel draws (and the statuses it formats) goes
    // through `tl!` in the panel's own language.
    let lang = panel_lang(app);
    i18n::in_lang(lang, || show_panel(app, ui, rect, salt));
}

/// Remove the timeline In/Out pins after a command captured them.
fn clear_range_pins(app: &mut FilmcraftApp) {
    let _ = app.session.execute("markers.clearInOut", json!({"target": "program"}));
}

fn show_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, salt: &'static str) {
    poll_bridge(app, ui.ctx());
    let seq = app.session.active_sequence().cloned();
    let seq_id = app.session.state.active_sequence;
    let playhead = seq_id.and_then(|id| app.session.state.playheads.get(&id).copied()).map(|t| t.0 as f64 / 254_016_000_000.0);
    let selection: Vec<u64> = app.session.state.selection.iter().map(|c| c.0).collect();
    let seq_in = seq.as_ref().and_then(|s| s.mark_in).map(|t| t.0 as f64 / 254_016_000_000.0);
    let seq_out = seq.as_ref().and_then(|s| s.mark_out).map(|t| t.0 as f64 / 254_016_000_000.0);
    let fps = seq.as_ref().map(|s| s.settings.frame_rate.as_f64()).unwrap_or(0.0);
    // Clips the current range overlaps, so a range alone still names
    // its target clips in the job payload.
    let overlap_clips: Vec<u64> = match (&seq, seq_in) {
        (Some(seq), Some(a)) => {
            let b = seq_out.unwrap_or(f64::MAX);
            let mut ids = Vec::new();
            for track in seq.video_tracks.iter().chain(seq.audio_tracks.iter()) {
                for item in &track.items {
                    let start = item.start.0 as f64 / 254_016_000_000.0;
                    let end = start + item.duration.0 as f64 / 254_016_000_000.0;
                    if start < b && end > a && !ids.contains(&item.id.0) {
                        ids.push(item.id.0);
                    }
                }
            }
            ids
        }
        _ => Vec::new(),
    };
    let has_target = seq_in.is_some() || !selection.is_empty();

    let ui = &mut super::padded_body(ui, rect);

    // --- One status line: version, bridge, agent -------------------------
    ui.horizontal(|ui| {
        ui.strong("ClickChat");
        ui.weak(format!("v{}", crate::os_window::display_version()));
        let dot_color = match app.clickchat.bridge_ok {
            Some(true) => egui::Color32::from_rgb(46, 204, 113),
            Some(false) => egui::Color32::from_rgb(231, 76, 60),
            None => egui::Color32::GRAY,
        };
        let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(dot_rect.center(), 5.0, dot_color);
        match (&app.clickchat.agent_name, app.clickchat.bridge_ok) {
            (Some(name), _) => {
                ui.label(name);
                if let Some(ago) = app.clickchat.agent_seen_ago {
                    ui.weak(tlf!("Last seen {ago} ago", ago = fmt_ago(ago)));
                }
            }
            (None, Some(false)) => {
                ui.label(tl!("Bridge not connected"));
            }
            (None, _) => {
                ui.label(tl!("No agent connected yet"));
            }
        }
    });

    if app.clickchat.bridge_conflict {
        ui.colored_label(
            egui::Color32::from_rgb(230, 170, 60),
            tlf!(
                "Another bridge is using port {port}. Close the old bridge program, then restart the bridge under More.",
                port = bridge_port()
            ),
        );
    }

    // Language first: an overseas user who cannot read the panel
    // must find this without opening anything.
    show_language_selector(app, ui, salt);

    // --- Pairing: code + other-device opt-in (VectorJanMang-style).
    // The user tells their agent the code once; the agent keeps the
    // issued token and connects directly, no SSH into this PC.
    ui.separator();
    ui.strong(tl!("Agent connection"));
    ui.weak(tlf!(
        "The bridge is receiving connections on port {port} from this computer and other devices.",
        port = bridge_port()
    ));
    if let Some(code) = app.clickchat.pairing_code.clone() {
        ui.label(tl!("New agent pairing"));
        ui.weak(tl!("Tell your agent this pairing code:"));
        ui.horizontal(|ui| {
            ui.heading(&code);
            if ui.small_button(tl!("New code")).clicked() {
                let tx = app.clickchat.sender();
                spawn(tx, move || {
                    Event::AgentInfo(http("POST", "/editor/pairing", Some(&json!({"new_code": true}))))
                });
            }
        });
        ui.weak(tl!("The code changes every time an agent pairs."));
    }
    let mut allow_remote = app.clickchat.pairing_allow_remote;
    if ui.checkbox(&mut allow_remote, tl!("Allow agents on other devices")).changed() {
        app.clickchat.pairing_allow_remote = allow_remote;
        let tx = app.clickchat.sender();
        spawn(tx, move || {
            Event::AgentInfo(http("POST", "/editor/pairing", Some(&json!({"allow_remote": allow_remote}))))
        });
    }
    ui.weak(tl!(
        "Anyone who can reach this computer can try to pair. Use it only on a trusted private network such as Tailscale."
    ));
    if app.clickchat.paired_agents.is_empty() {
        ui.weak(tl!("No paired agents yet."));
    } else {
        ui.label(tl!("Paired agents"));
        let mut revoke: Option<String> = None;
        for (id, name) in app.clickchat.paired_agents.clone() {
            ui.horizontal(|ui| {
                ui.label(&name);
                if ui.small_button(tl!("Revoke")).clicked() {
                    revoke = Some(id.clone());
                }
            });
        }
        if let Some(id) = revoke {
            let tx = app.clickchat.sender();
            spawn(tx, move || {
                Event::AgentInfo(http("POST", "/editor/pairing", Some(&json!({"revoke_agent_id": id}))))
            });
        }
    }
    ui.separator();

    // Agent consent has no visible entry in the simple layout (the
    // menu bar is hidden), so the panel itself opens the settings
    // page. Turning it on stays the user's own click there; the
    // panel never flips the switch for them.
    if !app.session.prefs.integrations.connect_agents {
        ui.horizontal(|ui| {
            ui.colored_label(
                egui::Color32::from_rgb(230, 170, 60),
                tl!("Agents are not allowed to use this window yet."),
            );
            if ui.small_button(tl!("Open AI Integrations settings")).clicked() {
                let _ = super::settings::open(app, "integrations");
            }
        });
    }

    // --- Point: the range and the clips it covers ------------------------
    match (seq_in, seq_out) {
        (Some(a), Some(b)) => {
            ui.label(tlf!(
                "Range {start} → {end} · {count} clips",
                start = fmt_time(a),
                end = fmt_time(b),
                count = overlap_clips.len()
            ));
        }
        (Some(a), None) => {
            ui.label(tlf!("Range {start} → to the end · {count} clips", start = fmt_time(a), count = overlap_clips.len()));
        }
        _ if !selection.is_empty() => {
            ui.label(tlf!("Selected clips: {count}", count = selection.len()));
        }
        _ => {
            ui.weak(tl!("No range — press I and O on the timeline (not markers)"));
        }
    }

    // --- Write: quick chips, instruction, queued command chips -----------
    ui.horizontal_wrapped(|ui| {
        for chip in [tl!("Add captions"), tl!("Cut the silence"), tl!("Match the BGM volume")] {
            if ui.small_button(chip).clicked() {
                app.clickchat.commands.push(CommandItem {
                    text: chip.to_owned(),
                    confirmed: true,
                    range_in: seq_in,
                    range_out: seq_out,
                    clip_ids: if selection.is_empty() { overlap_clips.clone() } else { selection.clone() },
                });
                if seq_in.is_some() || seq_out.is_some() {
                    clear_range_pins(app);
                }
            }
        }
    });
    ui.add(
        egui::TextEdit::multiline(&mut app.clickchat.instruction)
            .desired_width(f32::INFINITY)
            .desired_rows(2)
            .hint_text(tl!("e.g. Cut the silence in this range / Add captions and duck the BGM")),
    );
    let mut remove_command: Option<usize> = None;
    for (i, command) in app.clickchat.commands.iter().enumerate() {
        ui.horizontal(|ui| {
            match (command.range_in, command.range_out) {
                (Some(a), Some(b)) => ui.label(format!("{} ({} → {})", command.text, fmt_time(a), fmt_time(b))),
                (Some(a), None) => ui.label(format!("{} ({} →)", command.text, fmt_time(a))),
                _ => ui.label(&command.text),
            };
            if ui.small_button("✕").clicked() {
                remove_command = Some(i);
            }
        });
    }
    if let Some(i) = remove_command {
        app.clickchat.commands.remove(i);
    }

    // --- Execute ----------------------------------------------------------
    let instruction_items: Vec<CommandItem> = split_commands(&app.clickchat.instruction)
        .into_iter()
        .map(|text| CommandItem {
            text,
            confirmed: true,
            range_in: seq_in,
            range_out: seq_out,
            clip_ids: if selection.is_empty() { overlap_clips.clone() } else { selection.clone() },
        })
        .collect();
    let items: Vec<CommandItem> = app.clickchat.commands.iter().cloned().chain(instruction_items.iter().cloned()).collect();
    let items_have_target = items.iter().any(|c| c.range_in.is_some() || !c.clip_ids.is_empty());
    let no_target = !items.is_empty() && !items_have_target && !has_target;
    if no_target {
        ui.colored_label(
            egui::Color32::from_rgb(230, 170, 60),
            tl!("No range or clip pointed at. If you can explain it in words, just tell your agent in chat; use this panel when you need to point."),
        );
    }
    let execute_label = if no_target && app.clickchat.confirm_no_target {
        tl!("Execute without a target")
    } else {
        tl!("Execute")
    };
    let can_queue = !items.is_empty() && seq.is_some();
    if ui.add_enabled(can_queue, egui::Button::new(execute_label)).clicked() {
        if no_target && !app.clickchat.confirm_no_target {
            app.clickchat.confirm_no_target = true;
            app.clickchat.status = tl!("Point at a range (I/O) or select a clip, or press Execute again to queue it anyway.").into();
        } else {
            let prompt = items
                .iter()
                .map(|c| match (c.range_in, c.range_out) {
                    (Some(a), Some(b)) => format!("- {} (range {a:.2}s-{b:.2}s)", c.text),
                    (Some(a), None) => format!("- {} (range from {a:.2}s)", c.text),
                    _ => format!("- {}", c.text),
                })
                .collect::<Vec<_>>()
                .join("\n");
            let captured = items.iter().find(|c| c.range_in.is_some() || c.range_out.is_some());
            let range_in = captured.and_then(|c| c.range_in).or(seq_in);
            let range_out = captured.and_then(|c| c.range_out).or(seq_out);
            let mut clip_ids: Vec<u64> = Vec::new();
            for c in &items {
                for id in &c.clip_ids {
                    if !clip_ids.contains(id) {
                        clip_ids.push(*id);
                    }
                }
            }
            if clip_ids.is_empty() {
                clip_ids = if selection.is_empty() { overlap_clips.clone() } else { selection.clone() };
            }
            let command_details: Vec<Value> = items
                .iter()
                .map(|c| json!({"text": c.text, "range": {"in_sec": c.range_in, "out_sec": c.range_out}, "clip_ids": c.clip_ids}))
                .collect();
            let confirmed: Vec<String> = items.iter().map(|c| c.text.clone()).collect();
            let body = json!({
                "kind": "edit-ops",
                "prompt": prompt,
                "commands": confirmed,
                "command_details": command_details,
                "project": app.session.path,
                "sequence": seq_id.map(|id| id.0),
                "range": {"in_sec": range_in, "out_sec": range_out, "fps": fps},
                "selection": {"clip_ids": clip_ids},
                "context": {"playhead_sec": playhead},
                "panel_language": i18n::code(panel_lang(app)),
            });
            let tx = app.clickchat.sender();
            spawn(tx, move || {
                let result = http("POST", "/editor/jobs", Some(&body))
                    .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| "The job has no id".to_owned()));
                Event::JobCreated { prompt, kind: "edit-ops".into(), result }
            });
            app.clickchat.commands.clear();
            app.clickchat.instruction.clear();
            app.clickchat.confirm_no_target = false;
            if seq_in.is_some() || seq_out.is_some() {
                clear_range_pins(app);
            }
        }
    }
    if seq.is_none() {
        ui.weak(tl!("Open a sequence to queue instructions."));
    }
    // No watcher polls the queue (that would burn tokens), so after
    // queueing, the user tells their outside agent to pick the job up.
    let notify_prompt = app
        .clickchat
        .jobs
        .iter()
        .rev()
        .find(|j| job_class(j) == JobClass::Running)
        .map(|j| j.prompt.clone())
        .or_else(|| app.clickchat.last_queued_prompt.clone());
    if let Some(prompt) = notify_prompt
        && app.clickchat.jobs.iter().any(|j| job_class(j) == JobClass::Running)
        && ui.small_button(tl!("Copy a message to tell Muse")).clicked()
    {
        let message = format!("{}\n{prompt}", tl!("I queued a job in FilmJanMang. Pick it up from the bridge queue and process it."));
        ui.ctx().copy_text(message);
        app.clickchat.status = tl!("Copied. Paste it into your Muse chat.").into();
    }
    if !app.clickchat.status.is_empty() {
        ui.weak(&app.clickchat.status);
    }

    // --- More sits right under Execute, above the job list, so it
    // stays visible however many jobs pile up below it.
    // --- More: settings, diagnostics, bridge recovery -------------------
    // Folder work is not here: it needs no pointing, so it is asked
    // for in agent chat like any other words-only instruction. The
    // bridge still carries batch jobs an agent creates from chat.
    egui::CollapsingHeader::new(tl!("More"))
        .id_salt(("clickchat.more", salt))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tl!("Settings")).clicked() {
                    let _ = super::settings::open(app, "general");
                }
                if ui.button(tl!("Copy diagnostics")).clicked() {
                    app.clickchat.diagnostics_confirm = true;
                }
                if app.clickchat.diagnostics_copied {
                    ui.weak(tl!("Copied"));
                }
                // Disconnect/switch path: release the connected agent
                // (running jobs go back to pending) so another agent
                // can connect. Release, not block: the same agent may
                // reconnect when the user asks it to.
                let agent_connected = app.clickchat.agent_name.is_some() || app.clickchat.agent_waiting;
                if ui.add_enabled(agent_connected, egui::Button::new(tl!("Disconnect agent"))).clicked() {
                    let tx = app.clickchat.sender();
                    spawn(tx, move || {
                        Event::AgentDisconnected(http(
                            "POST",
                            "/editor/agent/disconnect",
                            Some(&json!({"mode": "release"})),
                        ))
                    });
                }
                if ui.button(tl!("Restart bridge")).clicked() {
                    if app.clickchat.bridge_conflict {
                        app.clickchat.status = tlf!(
                            "Another bridge is using port {port}. Close the old bridge program, then restart the bridge under More.",
                            port = bridge_port()
                        );
                    } else if app.clickchat.bridge_ok == Some(true) {
                        // Actually restart the bridge process (which
                        // also clears the agent connection), instead
                        // of only reporting that it is running: a
                        // stuck connection must be clearable here.
                        let tx = app.clickchat.sender();
                        spawn(tx, move || Event::BridgeRestarted(http("POST", "/editor/restart", Some(&json!({})))));
                    } else {
                        match start_bridge() {
                            Ok(_) => {
                                app.clickchat.status = tl!("Started the bridge.").into();
                                app.clickchat.bridge_autostart_tried = false;
                                app.clickchat.pinged = false;
                            }
                            Err(e) => app.clickchat.status = e,
                        }
                    }
                }
            });
        });

    if app.clickchat.diagnostics_confirm {
        let ko = i18n::code(panel_lang(app)) == "ko";
        let (title, body, yes, no) = if ko {
            ("진단 정보 복사", "개인화 스킬 파일(AGENT_SKILL_PERSONAL.md) 내용이 포함됩니다. 피드백 폼에 붙여넣으면 개발자에게 전달돼요. 포함해서 복사할까요?", "포함해서 복사", "취소")
        } else {
            ("Copy diagnostics", "This includes your personal skill file (AGENT_SKILL_PERSONAL.md). Pasting it into the feedback form sends it to the developer. Copy with it included?", "Copy with personal skill", "Cancel")
        };
        let mut open = true;
        egui::Window::new(title).open(&mut open).collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ui.ctx(), |ui| {
                ui.label(body);
                ui.horizontal(|ui| {
                    if ui.button(yes).clicked() {
                        ui.ctx().copy_text(diagnostics_text(app));
                        app.clickchat.diagnostics_copied = true;
                        app.clickchat.diagnostics_confirm = false;
                        app.clickchat.status = tl!("Diagnostics copied. Paste them into the feedback form.").into();
                    }
                    if ui.button(no).clicked() { app.clickchat.diagnostics_confirm = false; }
                });
            });
        if !open { app.clickchat.diagnostics_confirm = false; }
    }

    // --- Review: the queue, apply-ready first ----------------------------
    ui.separator();
    let summary = queue_summary(&app.clickchat);
    ui.horizontal(|ui| {
        ui.strong(tl!("Jobs"));
        if summary.total > 0 {
            ui.weak(tlf!(
                "Running {running} · Done {done} · Failed {error}",
                running = summary.pending,
                done = summary.done,
                error = summary.error
            ));
        }
        if app.clickchat.jobs.iter().any(|j| job_finished(j) && !j.previewing)
            && ui.small_button(tl!("Clear finished")).clicked()
        {
            let cleared: Vec<String> = app
                .clickchat
                .jobs
                .iter()
                .filter(|j| job_finished(j) && !j.previewing)
                .map(|j| j.id.clone())
                .collect();
            app.clickchat.dismissed_ids.extend(cleared.iter().cloned());
            app.clickchat.jobs.retain(|j| !job_finished(j) || j.previewing);
            // Clear in the bridge too, not just this list: its stored
            // jobs otherwise return on the next sync after a restart
            // or update. The bridge itself refuses to delete pending
            // or running jobs.
            let tx = app.clickchat.sender();
            spawn(tx, move || {
                Event::JobsCleared(http("POST", "/editor/jobs/clear-finished", Some(&json!({ "ids": cleared }))))
            });
        }
    });
    if summary.total > 0 {
        ui.horizontal(|ui| {
            for (value, label) in [(0u8, tl!("All")), (1, tl!("Running")), (2, tl!("Done")), (3, tl!("Failed"))] {
                if ui.selectable_label(app.clickchat.queue_filter == value, label).clicked() {
                    app.clickchat.queue_filter = value;
                }
            }
        });
    }
    let queue_height = ui.available_height().max(80.0);
    let mut revert_request: Option<String> = None;
    egui::ScrollArea::vertical()
        .id_salt(("clickchat.queue", salt))
        .max_height(queue_height)
        .show(ui, |ui| {
            if app.clickchat.jobs.is_empty() {
                ui.weak(tl!("No jobs in the queue"));
            }
            // Newest job first, whatever its state.
            let order = job_order(&app.clickchat.jobs);
            let filter = app.clickchat.queue_filter;
            for i in order {
                let job = &mut app.clickchat.jobs[i];
                let class = job_class(job);
                let shown = match filter {
                    1 => class == JobClass::Running,
                    2 => class == JobClass::Done,
                    3 => class == JobClass::Failed,
                    _ => true,
                };
                if !shown {
                    continue;
                }
                let state_label = match class {
                    JobClass::Running => tl!("Running"),
                    JobClass::Done => tl!("Done"),
                    JobClass::Failed => tl!("Failed"),
                };
                let first_line = job.prompt.lines().next().unwrap_or_default().to_owned();
                let header = ui.horizontal(|ui| {
                    ui.strong(format!("[{state_label}]"));
                    ui.label(first_line);
                    if class != JobClass::Running && !awaiting_apply(job) && !job.previewing {
                        let label = if job.expanded { tl!("Hide") } else { tl!("Details") };
                        if ui.small_button(label).clicked() {
                            job.expanded = !job.expanded;
                        }
                    }
                });
                // A job that just became apply-ready scrolls itself
                // into view once, so the review buttons are not
                // hiding below the fold.
                if awaiting_apply(job) && !app.clickchat.seen_apply_ids.contains(&job.id) {
                    app.clickchat.seen_apply_ids.push(job.id.clone());
                    header.response.scroll_to_me(Some(egui::Align::TOP));
                }
                if class == JobClass::Failed && !job.expanded && !job.note.is_empty() {
                    ui.weak(job.note.lines().next().unwrap_or_default());
                }
                if class == JobClass::Done && !job.expanded {
                    if let Some(op) = job.operations.first() {
                        ui.weak(operation_summary(op));
                    }
                }
                if class == JobClass::Running {
                    let mut bar = egui::ProgressBar::new(job_fraction(job)).desired_height(10.0).animate(true);
                    if let Some(progress) = job.progress {
                        bar = bar.text(format!("{}%", (progress.clamp(0.0, 1.0) * 100.0).round() as i64));
                    }
                    ui.add(bar);
                    if !job.progress_note.is_empty() {
                        ui.weak(&job.progress_note);
                    }
                    continue;
                }
                let detail = job.expanded;
                if !detail {
                    continue;
                }
                if !job.note.is_empty() {
                    ui.label(&job.note);
                }
                for op in &job.operations {
                    ui.weak(operation_summary(op));
                }
                if !job.files.is_empty() {
                    if job.reviewed_files.len() != job.files.len() {
                        job.reviewed_files = vec![false; job.files.len()];
                    }
                    for (file, reviewed) in job.files.iter().zip(job.reviewed_files.iter_mut()) {
                        let name = file.get("name").and_then(Value::as_str).unwrap_or("?");
                        let status = file.get("status").and_then(Value::as_str).unwrap_or("?");
                        let detail = file
                            .get("output")
                            .and_then(Value::as_str)
                            .or_else(|| file.get("reason").and_then(Value::as_str))
                            .unwrap_or("");
                        ui.checkbox(reviewed, format!("[{status}] {name} {detail}"));
                    }
                    let reviewed = job.reviewed_files.iter().filter(|r| **r).count();
                    ui.weak(tlf!("Reviewed {reviewed} of {total} files", reviewed = reviewed, total = job.files.len()));
                }
                if job.applied {
                    ui.horizontal(|ui| {
                        ui.weak(tl!("Applied (Ctrl+Z to undo)"));
                        if ui.small_button(tl!("Ask to revert this")).clicked() {
                            revert_request = Some(job.prompt.clone());
                        }
                    });
                }
                ui.separator();
            }
        });
    if let Some(prompt) = revert_request {
        let first = prompt.lines().next().unwrap_or_default();
        app.clickchat.instruction = tlf!("Revert this edit: {prompt}", prompt = first);
        app.clickchat.status = tl!("Point at the range to revert, then press Execute.").into();
    }
}


#[cfg(test)]
mod tests {
    use super::{
        ClickChatState, JobClass, JobRow, awaiting_apply, fmt_ago, fmt_ago_en, job_class, job_finished, job_fraction,
        job_order, operation_allowed, panel_lang, operation_summary, queue_summary, split_commands,
    };
    use crate::i18n;

    /// After clearing finished jobs the list is empty and the counts
    /// must read zero with it, not fall back to the bridge's stale
    /// done count. Before the first sync the bridge counts stand in.
    #[test]
    fn cleared_queue_counts_read_zero_with_the_empty_list() {
        let mut state = ClickChatState { bridge_queue: [4, 0, 0, 4, 0], ..Default::default() };
        assert_eq!(queue_summary(&state).done, 4, "before sync, bridge counts stand in");
        state.jobs_synced = true;
        let summary = queue_summary(&state);
        assert_eq!((summary.total, summary.done, summary.error), (0, 0, 0), "after sync, the empty list is the truth");
    }

    #[test]
    fn queue_list_puts_the_newest_job_first() {
        let job = |state: &str, updated: f64| JobRow { state: state.into(), updated, ..Default::default() };
        // An old failure must not sit above the job just finished.
        let jobs = vec![job("error", 100.0), job("done", 300.0), job("running", 200.0)];
        assert_eq!(job_order(&jobs), [1, 2, 0]);
        // Same timestamp: last inserted first.
        let tied = vec![job("done", 100.0), job("done", 100.0)];
        assert_eq!(job_order(&tied), [1, 0]);
    }

    #[test]
    fn all_operations_are_allowed_including_masks() {
        assert!(operation_allowed("markers.add"));
        assert!(operation_allowed("captions.add"));
        assert!(operation_allowed("sequence.addEdit"));
        assert!(operation_allowed("file.openProject"));
        assert!(operation_allowed("project.setNotes"));
        assert!(operation_allowed("prefs.set")); assert!(operation_allowed("masks.add")); assert!(operation_allowed("masks.set"));
        assert!(!operation_allowed(""));
    }

    #[test]
    fn an_instruction_splits_into_single_commands() {
        assert_eq!(split_commands("자막 넣어줘\n침묵 잘라줘; BGM 덕킹해줘."), ["자막 넣어줘", "침묵 잘라줘", "BGM 덕킹해줘"]);
        assert_eq!(split_commands("  "), Vec::<String>::new());
        assert_eq!(split_commands("하나만"), ["하나만"]);
    }

    #[test]
    fn review_summaries_are_plain() {
        let op = serde_json::json!({"command": "clip.setScale", "params": {"clip": 58, "value": 108}});
        assert!(operation_summary(&op).contains("clip.setScale"));
        let described = serde_json::json!({"command": "x", "description": "1.21~4.38초 확대"});
        assert_eq!(operation_summary(&described), "1.21~4.38초 확대");
    }

    #[test]
    fn ago_uses_days_hours_minutes_seconds_and_omits_zero_units() {
        assert_eq!(fmt_ago(0.0), "0 seconds");
        assert_eq!(fmt_ago(45.0), "45 seconds");
        assert_eq!(fmt_ago(2157.0), "35 minutes 57 seconds");
        assert_eq!(fmt_ago(3600.0), "1 hours");
        assert_eq!(fmt_ago(90_061.0), "1 days 1 hours 1 minutes 1 seconds");
        assert_eq!(fmt_ago(172_800.0), "2 days");
        // Diagnostics stay English whatever the panel language is.
        assert_eq!(fmt_ago_en(1066.0), "17 minutes 46 seconds");
    }

    #[test]
    fn job_progress_bar_follows_state_and_reported_progress() {
        let job = |state: &str, progress: Option<f32>| JobRow { state: state.into(), progress, ..Default::default() };
        assert_eq!(job_fraction(&job("pending", None)), 0.0);
        assert_eq!(job_fraction(&job("running", None)), 0.0);
        assert_eq!(job_fraction(&job("running", Some(0.4))), 0.4);
        assert_eq!(job_fraction(&job("running", Some(2.0))), 1.0);
        assert_eq!(job_fraction(&job("done", None)), 1.0);
        assert_eq!(job_fraction(&job("error", Some(0.7))), 0.7);
    }

    #[test]
    fn a_done_job_is_finished_and_clearable_once_returned() {
        // Auto-apply (0.4.1): returned operations apply on arrival,
        // so a done job counts as finished (and clearable) whether
        // or not the applied flag has been set yet.
        let mut job = JobRow { state: "done".into(), operations: vec![serde_json::json!({})], ..Default::default() };
        assert!(awaiting_apply(&job));
        assert!(job_finished(&job));
        job.applied = true;
        assert!(!awaiting_apply(&job));
        assert!(job_finished(&job));
        let no_ops = JobRow { state: "done".into(), ..Default::default() };
        assert!(!awaiting_apply(&no_ops));
        // A report with no operations edited nothing: failed, not done.
        assert_eq!(job_class(&no_ops), JobClass::Failed);
        assert!(job_finished(&no_ops));
    }

    /// The panel language follows its own preference, not the menus':
    /// Korean by default even in an English interface, `app` follows
    /// the interface, and a bad value falls back to Korean.
    #[test]
    fn panel_language_is_independent_of_the_interface() {
        let mut app = crate::FilmcraftApp::new(filmcraft_engine::Session::default(), &egui::Context::default());
        assert_eq!(i18n::code(panel_lang(&app)), "ko");
        app.session.prefs.general.clickchat_language = "en".into();
        assert_eq!(panel_lang(&app), i18n::Lang::EN);
        app.session.prefs.general.clickchat_language = "app".into();
        assert_eq!(panel_lang(&app), i18n::lang());
        app.session.prefs.general.clickchat_language = "xx".into();
        assert_eq!(i18n::code(panel_lang(&app)), "ko");
    }
}
