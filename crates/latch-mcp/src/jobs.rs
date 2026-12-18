use std::path::Path;
use std::process::{Command as StdCommand, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::sandbox::{format_iso_utc, unix_ms};
use crate::state::{
    ActiveProcessEntry, JobRecord, ProcControlMsg, SharedState, MAX_FINISHED_PROCS,
    MAX_RUNNING_JOBS, PROC_RING_LINES,
};

const MAX_ACTIVITY_CHUNK_BYTES: usize = 8 * 1024;
const MAX_EXEC_BUFFER: usize = 4 * 1024 * 1024;

pub fn clean_child_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(k, _)| {
            let up = k.to_ascii_uppercase();
            !up.starts_with("LATCH_")
        })
        .collect()
}

pub fn build_shell_command(cmd: &str, cwd: &Path, is_pwsh: bool) -> Command {
    let mut command = if is_pwsh {
        let mut c = Command::new(if cfg!(windows) { "powershell.exe" } else { "pwsh" });
        c.args(["-NoProfile", "-Command", cmd]);
        c
    } else {
        #[cfg(windows)]
        {
            let mut c = Command::new("cmd.exe");
            // Use raw_arg on Windows so quotes inside `cmd` (e.g. `node -e "console.log('hi')"`) are passed verbatim!
            c.raw_arg(format!("/d /s /c \"{cmd}\""));
            c.creation_flags(0x0800_0000);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", cmd]);
            c
        }
    };
    #[cfg(windows)]
    if is_pwsh {
        command.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    command.current_dir(cwd);
    command.env_clear();
    command.envs(clean_child_env());
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command
}

pub fn kill_process_tree_pid(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        StdCommand::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let group_ok = StdCommand::new("kill")
            .args(["-TERM", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if group_ok {
            return true;
        }
        StdCommand::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code) != 0;
            CloseHandle(handle);
            ok && exit_code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(windows))]
    {
        StdCommand::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

fn append_proc_ring(entry: &mut ActiveProcessEntry, text: &str) {
    let normalized = text.replace("\r\n", "\n");
    let mut parts: Vec<String> = normalized.split('\n').map(String::from).collect();
    if !entry.partial_line.is_empty() && !parts.is_empty() {
        parts[0] = format!("{}{}", entry.partial_line, parts[0]);
        entry.partial_line.clear();
    }
    if !normalized.ends_with('\n') {
        entry.partial_line = parts.pop().unwrap_or_default();
    } else if parts.last().map(String::as_str) == Some("") {
        parts.pop();
    }
    for line in parts {
        entry.output_ring.push(line);
        if entry.output_ring.len() > PROC_RING_LINES {
            entry.output_ring.remove(0);
        }
    }
}

fn emit_proc_output(state: &SharedState, entry_id: &str, stream: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let mut st = state.lock().unwrap();
    if let Some(entry) = st.active_processes.get_mut(entry_id) {
        append_proc_ring(entry, text);
    }
    let bytes = text.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = (start + 4096.min(MAX_ACTIVITY_CHUNK_BYTES)).min(bytes.len());
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = (start + 1).min(bytes.len());
            while end < bytes.len() && !text.is_char_boundary(end) {
                end += 1;
            }
        }
        let slice = &text[start..end];
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("cmd-output"));
        m.insert("id".to_string(), json!(entry_id));
        m.insert("stream".to_string(), json!(stream));
        m.insert("chunk".to_string(), json!(slice));
        st.emit_activity(m);
        start = end;
    }
}

fn prune_finished_active_processes(st: &mut crate::state::McpState) {
    let mut finished: Vec<(String, u64)> = st
        .active_processes
        .iter()
        .filter(|(_, p)| p.status != "running")
        .map(|(id, p)| (id.clone(), p.end_time.unwrap_or(0)))
        .collect();
    if finished.len() <= MAX_FINISHED_PROCS {
        return;
    }
    finished.sort_by_key(|(_, t)| *t);
    let to_drop = finished.len() - MAX_FINISHED_PROCS;
    for (id, _) in finished.into_iter().take(to_drop) {
        st.active_processes.remove(&id);
    }
}

pub fn emit_cmd_exit(
    st: &mut crate::state::McpState,
    entry_id: &str,
    code: Option<i32>,
    signal: Option<String>,
    status: &str,
) {
    let Some(entry) = st.active_processes.get_mut(entry_id) else {
        return;
    };
    if entry.exit_emitted {
        return;
    }
    entry.exit_emitted = true;
    if !entry.partial_line.is_empty() {
        let pl = std::mem::take(&mut entry.partial_line);
        entry.output_ring.push(pl);
        if entry.output_ring.len() > PROC_RING_LINES {
            entry.output_ring.remove(0);
        }
    }
    entry.status = status.to_string();
    entry.code = code;
    entry.signal = signal.clone();
    entry.end_time = Some(unix_ms());
    entry.stdin_open = false;
    entry.ctrl_tx = None;

    let mut m = serde_json::Map::new();
    m.insert("kind".to_string(), json!("cmd-exit"));
    m.insert("id".to_string(), json!(entry_id));
    m.insert("code".to_string(), json!(code));
    m.insert("signal".to_string(), json!(signal));
    m.insert("status".to_string(), json!(status));
    st.emit_activity(m);
    prune_finished_active_processes(st);
}

pub fn prune_finished_jobs(st: &mut crate::state::McpState) {
    let cutoff = unix_ms().saturating_sub(30 * 60 * 1000);
    st.background_jobs
        .retain(|_, j| j.status == "running" || j.end_time.map(|t| t >= cutoff).unwrap_or(true));
}

pub fn clear_finished_processes(st: &mut crate::state::McpState, ids: &[String]) -> usize {
    let mut removed = 0usize;
    for id in ids {
        let should_remove = st
            .active_processes
            .get(id)
            .map(|p| p.status != "running")
            .unwrap_or(false);
        if should_remove {
            st.active_processes.remove(id);
            removed += 1;
        }
    }
    removed
}

pub fn reconcile_running_processes(st: &mut crate::state::McpState) -> usize {
    let running_ids: Vec<(String, Option<u32>, Option<u64>, bool)> = st
        .active_processes
        .iter()
        .filter(|(_, p)| p.status == "running")
        .map(|(id, p)| (id.clone(), p.pid, p.job_id, p.stopped_by_user))
        .collect();
    let mut reconciled = 0usize;
    for (id, pid, job_id, stopped) in running_ids {
        let dead = pid.map(|p| !is_pid_alive(p)).unwrap_or(false);
        if dead {
            if let Some(jid) = job_id {
                if let Some(jr) = st.background_jobs.get_mut(&jid) {
                    if jr.status == "running" {
                        jr.status = "exited (process no longer running)".to_string();
                        jr.end_time = Some(unix_ms());
                    }
                }
            }
            emit_cmd_exit(st, &id, None, None, if stopped { "stopped" } else { "exited" });
            reconciled += 1;
        }
    }
    reconciled
}

fn find_process_key(st: &crate::state::McpState, id: &str) -> Option<String> {
    if st.active_processes.contains_key(id) {
        return Some(id.to_string());
    }
    let alt = format!("job-{id}");
    if st.active_processes.contains_key(&alt) {
        return Some(alt);
    }
    None
}

pub fn stop_process_by_id(st: &mut crate::state::McpState, id: &str) -> bool {
    let Some(key) = find_process_key(st, id) else {
        if !id.trim().is_empty() {
            let mut m = serde_json::Map::new();
            m.insert("kind".to_string(), json!("cmd-exit"));
            m.insert("id".to_string(), json!(id));
            m.insert("code".to_string(), Value::Null);
            m.insert("signal".to_string(), json!("SIGTERM"));
            m.insert("status".to_string(), json!("stopped"));
            st.emit_activity(m);
        }
        return false;
    };
    let (status, code, signal, pid, job_id, ctrl_tx) = {
        let entry = st.active_processes.get_mut(&key).unwrap();
        if entry.status != "running" {
            (
                entry.status.clone(),
                entry.code,
                entry.signal.clone(),
                None,
                None,
                None,
            )
        } else {
            entry.stopped_by_user = true;
            (
                "running".to_string(),
                None,
                None,
                entry.pid,
                entry.job_id,
                entry.ctrl_tx.clone(),
            )
        }
    };
    if status != "running" {
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("cmd-exit"));
        m.insert("id".to_string(), json!(key));
        m.insert("code".to_string(), json!(code));
        m.insert("signal".to_string(), json!(signal));
        m.insert("status".to_string(), json!(status));
        st.emit_activity(m);
        return true;
    }
    if let Some(jid) = job_id {
        if let Some(jr) = st.background_jobs.get_mut(&jid) {
            jr.status = "stopped".to_string();
            jr.end_time = Some(unix_ms());
        }
    }
    if let Some(tx) = ctrl_tx {
        let _ = tx.send(ProcControlMsg::Kill);
    }
    if let Some(p) = pid {
        kill_process_tree_pid(p);
    }
    emit_cmd_exit(st, &key, None, Some("SIGTERM".to_string()), "stopped");
    true
}

pub fn write_process_input(st: &mut crate::state::McpState, id: &str, data: &str) -> bool {
    let Some(key) = find_process_key(st, id) else {
        return false;
    };
    let Some(entry) = st.active_processes.get(&key) else {
        return false;
    };
    if entry.status != "running" || !entry.stdin_open {
        return false;
    }
    if let Some(ref tx) = entry.ctrl_tx {
        tx.send(ProcControlMsg::Input(data.to_string())).is_ok()
    } else {
        false
    }
}

pub fn end_process_input(st: &mut crate::state::McpState, id: &str) -> bool {
    let Some(key) = find_process_key(st, id) else {
        return false;
    };
    let Some(entry) = st.active_processes.get_mut(&key) else {
        return false;
    };
    if entry.status != "running" {
        return false;
    }
    if let Some(ref tx) = entry.ctrl_tx {
        let _ = tx.send(ProcControlMsg::Eof);
    }
    entry.stdin_open = false;
    let mut m = serde_json::Map::new();
    m.insert("kind".to_string(), json!("cmd-stdin-closed"));
    m.insert("id".to_string(), json!(key));
    m.insert("stdinOpen".to_string(), json!(false));
    st.emit_activity(m);
    true
}

pub fn stop_all_jobs(st: &mut crate::state::McpState) {
    if st.shutting_down {
        return;
    }
    st.shutting_down = true;
    let pids: Vec<u32> = st
        .active_processes
        .values()
        .filter(|p| p.status == "running")
        .filter_map(|p| p.pid)
        .collect();
    for entry in st.active_processes.values() {
        if let Some(ref tx) = entry.ctrl_tx {
            let _ = tx.send(ProcControlMsg::Kill);
        }
    }
    for pid in pids {
        kill_process_tree_pid(pid);
    }
}

pub fn build_snapshot_payload(st: &mut crate::state::McpState) -> Value {
    reconcile_running_processes(st);
    let commands: Vec<Value> = st
        .active_processes
        .values()
        .map(|p| {
            let mut lines = p.output_ring.clone();
            if !p.partial_line.is_empty() {
                lines.push(p.partial_line.clone());
            }
            json!({
                "id": p.id,
                "command": p.command,
                "cwd": p.cwd,
                "background": p.background,
                "pid": p.pid,
                "startTime": p.start_time,
                "endTime": p.end_time,
                "status": p.status,
                "code": p.code,
                "signal": p.signal,
                "stdinOpen": p.status == "running" && p.stdin_open,
                "lines": lines,
            })
        })
        .collect();
    let files: Vec<Value> = st
        .session_file_changes
        .values()
        .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
        .collect();
    json!({
        "type": "snapshot",
        "root": st.root_dir.to_string_lossy(),
        "files": files,
        "commands": commands,
    })
}

pub async fn run_foreground_command(
    state: &SharedState,
    cmd: &str,
    exec_cwd: &Path,
    timeout_secs: u64,
    is_pwsh: bool,
) -> Result<String, String> {
    let timeout_ms = timeout_secs.clamp(5, 180) * 1000;
    let checkpoint_ms = {
        let s = state.lock().unwrap().auto_checkpoint_sec;
        if s > 0 { s * 1000 } else { 0 }
    };

    let mut command = build_shell_command(cmd, exec_cwd, is_pwsh);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Failed to spawn command: {e}"))?;
    let pid = child.id();
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ProcControlMsg>();
    let cwd_str = exec_cwd.to_string_lossy().into_owned();
    let cmd_id = {
        let mut st = state.lock().unwrap();
        let id = format!("cmd-{}", st.next_cmd_id);
        st.next_cmd_id += 1;
        let now = unix_ms();
        st.active_processes.insert(
            id.clone(),
            ActiveProcessEntry {
                id: id.clone(),
                command: cmd.to_string(),
                cwd: cwd_str.clone(),
                background: false,
                pid,
                start_time: now,
                end_time: None,
                status: "running".to_string(),
                code: None,
                signal: None,
                output_ring: Vec::new(),
                partial_line: String::new(),
                exit_emitted: false,
                stopped_by_user: false,
                stdin_open: stdin.is_some(),
                job_id: None,
                ctrl_tx: Some(ctrl_tx),
            },
        );
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("cmd-start"));
        m.insert("id".to_string(), json!(id));
        m.insert("command".to_string(), json!(cmd));
        m.insert("cwd".to_string(), json!(cwd_str));
        m.insert("background".to_string(), json!(false));
        m.insert("pid".to_string(), json!(pid));
        st.emit_activity(m);
        id
    };

    let out_buf = Arc::new(Mutex::new(String::new()));
    let err_buf = Arc::new(Mutex::new(String::new()));
    let promoted_job_id = Arc::new(Mutex::new(Option::<u64>::None));

    // Stdout reader
    let out_task = {
        let st_c = state.clone();
        let id_c = cmd_id.clone();
        let out_c = out_buf.clone();
        let pj_c = promoted_job_id.clone();
        tokio::spawn(async move {
            if let Some(ref mut r) = stdout {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&chunk[..n]).into_owned();
                    let pj = *pj_c.lock().unwrap();
                    if let Some(jid) = pj {
                        let mut st = st_c.lock().unwrap();
                        if let Some(jr) = st.background_jobs.get_mut(&jid) {
                            let tail: String = text.chars().rev().take(8000).collect::<String>().chars().rev().collect();
                            jr.logs.push(tail);
                            if jr.logs.len() > 50 {
                                jr.logs.remove(0);
                            }
                        }
                    } else {
                        let mut b = out_c.lock().unwrap();
                        if b.len() < MAX_EXEC_BUFFER {
                            b.push_str(&text);
                        }
                    }
                    emit_proc_output(&st_c, &id_c, "out", &text);
                }
            }
        })
    };

    // Stderr reader
    let err_task = {
        let st_c = state.clone();
        let id_c = cmd_id.clone();
        let err_c = err_buf.clone();
        let pj_c = promoted_job_id.clone();
        tokio::spawn(async move {
            if let Some(ref mut r) = stderr {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&chunk[..n]).into_owned();
                    let pj = *pj_c.lock().unwrap();
                    if let Some(jid) = pj {
                        let mut st = st_c.lock().unwrap();
                        if let Some(jr) = st.background_jobs.get_mut(&jid) {
                            let tail: String = text.chars().rev().take(8000).collect::<String>().chars().rev().collect();
                            jr.logs.push(tail);
                            if jr.logs.len() > 50 {
                                jr.logs.remove(0);
                            }
                        }
                    } else {
                        let mut b = err_c.lock().unwrap();
                        if b.len() < MAX_EXEC_BUFFER {
                            b.push_str(&text);
                        }
                    }
                    emit_proc_output(&st_c, &id_c, "err", &text);
                }
            }
        })
    };

    // Stdin + kill pump task
    let (exit_tx, exit_rx) = oneshot::channel::<Option<i32>>();
    {
        let st_c = state.clone();
        let id_c = cmd_id.clone();
        let pj_c = promoted_job_id.clone();
        tokio::spawn(async move {
            let mut ctrl_closed = false;
            let exit_code: Option<i32> = loop {
                tokio::select! {
                    status = child.wait() => {
                        break status.ok().and_then(|s| s.code());
                    }
                    msg = ctrl_rx.recv(), if !ctrl_closed => {
                        match msg {
                            Some(ProcControlMsg::Input(data)) => {
                                if let Some(ref mut s) = stdin {
                                    let _ = s.write_all(data.as_bytes()).await;
                                    let _ = s.flush().await;
                                }
                            }
                            Some(ProcControlMsg::Eof) => {
                                stdin = None;
                            }
                            Some(ProcControlMsg::Kill) => {
                                stdin = None;
                                if let Some(p) = pid {
                                    kill_process_tree_pid(p);
                                }
                                let _ = child.kill().await;
                            }
                            None => {
                                ctrl_closed = true;
                            }
                        }
                    }
                }
            };
            let _ = tokio::time::timeout(Duration::from_millis(1500), out_task).await;
            let _ = tokio::time::timeout(Duration::from_millis(1500), err_task).await;
            let pj = *pj_c.lock().unwrap();
            {
                let mut st = st_c.lock().unwrap();
                if let Some(jid) = pj {
                    if let Some(jr) = st.background_jobs.get_mut(&jid) {
                        if jr.status == "running" {
                            jr.status = format!("exited with code {}", exit_code.unwrap_or(1));
                        }
                        jr.end_time = Some(unix_ms());
                    }
                }
                let stopped = st
                    .active_processes
                    .get(&id_c)
                    .map(|p| p.stopped_by_user)
                    .unwrap_or(false);
                emit_cmd_exit(
                    &mut st,
                    &id_c,
                    exit_code,
                    None,
                    if stopped { "stopped" } else { "exited" },
                );
            }
            let _ = exit_tx.send(exit_code);
        });
    }

    let use_checkpoint = checkpoint_ms > 0 && timeout_ms > checkpoint_ms;
    let first_wait_ms = if use_checkpoint { checkpoint_ms } else { timeout_ms };

    match tokio::time::timeout(Duration::from_millis(first_wait_ms), exit_rx).await {
        Ok(Ok(exit_code)) => {
            let stdout_str = out_buf.lock().unwrap().clone();
            let stderr_str = err_buf.lock().unwrap().clone();
            let stopped = state
                .lock()
                .unwrap()
                .active_processes
                .get(&cmd_id)
                .map(|p| p.stopped_by_user)
                .unwrap_or(false);
            let mut output = String::new();
            if !stdout_str.trim().is_empty() {
                output.push_str(&format!("STDOUT:\n{}\n", stdout_str.trim()));
            }
            let combined_err = if stopped {
                if stderr_str.is_empty() {
                    "Stopped by user.".to_string()
                } else {
                    format!("{stderr_str}\nStopped by user.")
                }
            } else {
                stderr_str
            };
            if !combined_err.trim().is_empty() {
                output.push_str(&format!("STDERR:\n{}\n", combined_err.trim()));
            }
            if output.is_empty() {
                output = "(Command exited with no output)".to_string();
            }
            Ok(format!(
                "[Latch Execution]\nCommand: {cmd}\nExit Code: {}\nDirectory: {cwd_str}\n\n{}",
                exit_code.unwrap_or(1),
                output.trim()
            ))
        }
        _ if use_checkpoint => {
            // Auto-checkpoint promotion to background job
            let mut st = state.lock().unwrap();
            prune_finished_jobs(&mut st);
            let running_count = st
                .background_jobs
                .values()
                .filter(|j| j.status == "running")
                .count();
            if running_count >= MAX_RUNNING_JOBS {
                if let Some(p) = pid {
                    kill_process_tree_pid(p);
                }
                emit_cmd_exit(&mut st, &cmd_id, None, Some("SIGTERM".to_string()), "timeout");
                return Ok(format!(
                    "[Latch Execution]\nCommand: {cmd}\nExit Code: 1\nDirectory: {cwd_str}\n\nSTDERR:\nStopped at {}s: background job limit reached ({MAX_RUNNING_JOBS} active).",
                    checkpoint_ms / 1000
                ));
            }
            let job_id = st.next_job_id;
            st.next_job_id += 1;
            let stdout_str = out_buf.lock().unwrap().clone();
            let stderr_str = err_buf.lock().unwrap().clone();
            let initial_log = [stdout_str.as_str(), stderr_str.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            let initial_tail: String = initial_log
                .chars()
                .rev()
                .take(8000)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let start_ms = st
                .active_processes
                .get(&cmd_id)
                .map(|p| p.start_time)
                .unwrap_or_else(unix_ms);
            let record = JobRecord {
                id: job_id,
                command: cmd.to_string(),
                cwd: cwd_str.clone(),
                start_time_iso: format_iso_utc(start_ms),
                status: "running".to_string(),
                end_time: None,
                logs: if initial_tail.is_empty() {
                    Vec::new()
                } else {
                    vec![initial_tail.clone()]
                },
            };
            st.background_jobs.insert(job_id, record);
            if let Some(entry) = st.active_processes.get_mut(&cmd_id) {
                entry.background = true;
                entry.job_id = Some(job_id);
            }
            *promoted_job_id.lock().unwrap() = Some(job_id);
            let tail_preview = if initial_tail.is_empty() {
                "(No output yet)".to_string()
            } else {
                initial_tail
                    .chars()
                    .rev()
                    .take(1500)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect()
            };
            Ok(format!(
                "[Latch Auto-Checkpoint ({}s)]\nCommand: {cmd}\nDirectory: {cwd_str}\nStatus: running (moved to Background Job #{job_id}, PID: {})\nBackground Job ID: {job_id}\nFollow-up: manage_background_job (action: \"status\" or \"logs\", job_id: {job_id})\n\nOutput so far:\n{tail_preview}",
                checkpoint_ms / 1000,
                pid.map(|p| p.to_string()).unwrap_or_else(|| "unknown".to_string())
            ))
        }
        _ => {
            // Timed out
            {
                let mut st = state.lock().unwrap();
                if let Some(p) = pid {
                    kill_process_tree_pid(p);
                }
                emit_cmd_exit(&mut st, &cmd_id, None, Some("SIGTERM".to_string()), "timeout");
            }
            let stdout_str = out_buf.lock().unwrap().clone();
            let stderr_str = err_buf.lock().unwrap().clone();
            let mut output = String::new();
            if !stdout_str.trim().is_empty() {
                output.push_str(&format!("STDOUT:\n{}\n", stdout_str.trim()));
            }
            let timeout_msg = format!("Command timed out after {}s.", timeout_ms / 1000);
            let combined_err = if stderr_str.trim().is_empty() {
                timeout_msg
            } else {
                format!("{}\n{timeout_msg}", stderr_str.trim())
            };
            output.push_str(&format!("STDERR:\n{combined_err}"));
            Ok(format!(
                "[Latch Execution]\nCommand: {cmd}\nExit Code: 1\nDirectory: {cwd_str}\n\n{}",
                output.trim()
            ))
        }
    }
}

pub fn start_background_job(
    state: &SharedState,
    cmd: &str,
    job_cwd: &Path,
) -> Result<String, String> {
    {
        let mut st = state.lock().unwrap();
        reconcile_running_processes(&mut st);
        let running = st
            .background_jobs
            .values()
            .filter(|j| j.status == "running")
            .count();
        if running >= MAX_RUNNING_JOBS {
            return Err(format!(
                "Too many background jobs running ({running}). Stop one with action=\"stop\" first."
            ));
        }
        prune_finished_jobs(&mut st);
    }

    let mut command = build_shell_command(cmd, job_cwd, false);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Failed to start background job: {e}"))?;
    let pid = child.id();
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ProcControlMsg>();
    let cwd_str = job_cwd.to_string_lossy().into_owned();
    let (job_id, activity_id) = {
        let mut st = state.lock().unwrap();
        let job_id = st.next_job_id;
        st.next_job_id += 1;
        let activity_id = format!("job-{job_id}");
        let now = unix_ms();
        st.background_jobs.insert(
            job_id,
            JobRecord {
                id: job_id,
                command: cmd.to_string(),
                cwd: cwd_str.clone(),
                start_time_iso: format_iso_utc(now),
                status: "running".to_string(),
                end_time: None,
                logs: Vec::new(),
            },
        );
        st.active_processes.insert(
            activity_id.clone(),
            ActiveProcessEntry {
                id: activity_id.clone(),
                command: cmd.to_string(),
                cwd: cwd_str.clone(),
                background: true,
                pid,
                start_time: now,
                end_time: None,
                status: "running".to_string(),
                code: None,
                signal: None,
                output_ring: Vec::new(),
                partial_line: String::new(),
                exit_emitted: false,
                stopped_by_user: false,
                stdin_open: stdin.is_some(),
                job_id: Some(job_id),
                ctrl_tx: Some(ctrl_tx),
            },
        );
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("cmd-start"));
        m.insert("id".to_string(), json!(activity_id));
        m.insert("command".to_string(), json!(cmd));
        m.insert("cwd".to_string(), json!(cwd_str));
        m.insert("background".to_string(), json!(true));
        m.insert("pid".to_string(), json!(pid));
        st.emit_activity(m);
        (job_id, activity_id)
    };

    let out_task = {
        let st_c = state.clone();
        let id_c = activity_id.clone();
        tokio::spawn(async move {
            if let Some(ref mut r) = stdout {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&chunk[..n]).into_owned();
                    {
                        let mut st = st_c.lock().unwrap();
                        if let Some(jr) = st.background_jobs.get_mut(&job_id) {
                            let tail: String = text.chars().rev().take(8000).collect::<String>().chars().rev().collect();
                            jr.logs.push(tail);
                            if jr.logs.len() > 50 {
                                jr.logs.remove(0);
                            }
                        }
                    }
                    emit_proc_output(&st_c, &id_c, "out", &text);
                }
            }
        })
    };

    let err_task = {
        let st_c = state.clone();
        let id_c = activity_id.clone();
        tokio::spawn(async move {
            if let Some(ref mut r) = stderr {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&chunk[..n]).into_owned();
                    {
                        let mut st = st_c.lock().unwrap();
                        if let Some(jr) = st.background_jobs.get_mut(&job_id) {
                            let tail: String = text.chars().rev().take(8000).collect::<String>().chars().rev().collect();
                            jr.logs.push(tail);
                            if jr.logs.len() > 50 {
                                jr.logs.remove(0);
                            }
                        }
                    }
                    emit_proc_output(&st_c, &id_c, "err", &text);
                }
            }
        })
    };

    let st_c = state.clone();
    let id_c = activity_id.clone();
    tokio::spawn(async move {
        let mut ctrl_closed = false;
        let exit_code: Option<i32> = loop {
            tokio::select! {
                status = child.wait() => {
                    break status.ok().and_then(|s| s.code());
                }
                msg = ctrl_rx.recv(), if !ctrl_closed => {
                    match msg {
                        Some(ProcControlMsg::Input(data)) => {
                            if let Some(ref mut s) = stdin {
                                let _ = s.write_all(data.as_bytes()).await;
                                let _ = s.flush().await;
                            }
                        }
                        Some(ProcControlMsg::Eof) => {
                            stdin = None;
                        }
                        Some(ProcControlMsg::Kill) => {
                            stdin = None;
                            if let Some(p) = pid {
                                kill_process_tree_pid(p);
                            }
                            let _ = child.kill().await;
                        }
                        None => {
                            ctrl_closed = true;
                        }
                    }
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(1500), out_task).await;
        let _ = tokio::time::timeout(Duration::from_millis(1500), err_task).await;
        let mut st = st_c.lock().unwrap();
        if let Some(jr) = st.background_jobs.get_mut(&job_id) {
            if jr.status == "running" {
                jr.status = format!("exited with code {}", exit_code.unwrap_or(1));
            }
            jr.end_time = Some(unix_ms());
        }
        let stopped = st
            .active_processes
            .get(&id_c)
            .map(|p| p.stopped_by_user)
            .unwrap_or(false);
        emit_cmd_exit(
            &mut st,
            &id_c,
            exit_code,
            None,
            if stopped { "stopped" } else { "exited" },
        );
    });

    Ok(format!(
        "Started background job #{job_id}: \"{cmd}\" (PID: {})",
        pid.map(|p| p.to_string()).unwrap_or_else(|| "unknown".to_string())
    ))
}
