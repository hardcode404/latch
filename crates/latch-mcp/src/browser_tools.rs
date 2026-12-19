use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex, Notify};
use url::Url;

use crate::mcp_oauth::random_bytes_vec;
use crate::sandbox::unix_ms;
use crate::tools::ToolOutput;

const MAX_CONSOLE_LOGS: usize = 100;
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 180;
static PROFILE_SEQ: AtomicU64 = AtomicU64::new(1);

fn parse_idle_timeout_secs(raw: Option<&str>) -> Duration {
    match raw.and_then(|s| s.trim().parse::<u64>().ok()) {
        Some(secs) => Duration::from_secs(secs),
        None => Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
    }
}

fn build_browser_args(
    w: u32,
    h: u32,
    user_data_dir: &Path,
    is_edge: bool,
    disable_gpu: bool,
) -> Vec<String> {
    let mut args = vec![
        "--headless=new".to_string(),
        "--remote-debugging-port=0".to_string(),
    ];
    if disable_gpu {
        args.push("--disable-gpu".to_string());
    }
    args.extend([
        "--disable-crash-reporter".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        format!("--window-size={w},{h}"),
        format!("--user-data-dir={}", user_data_dir.display()),
    ]);
    if is_edge {
        args.push("--edge-skip-compat-layer-relaunch".to_string());
    }
    args.push("about:blank".to_string());
    args
}

pub fn get_resolution_viewport(preset: &str) -> (u32, u32) {
    match preset {
        "480p" => (854, 480),
        "1080p" => (1920, 1080),
        _ => (1280, 720),
    }
}

pub fn find_system_browser() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
        let pf86 = std::env::var("ProgramFiles(x86)")
            .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string());
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        candidates.push(Path::new(&pf86).join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(Path::new(&pf).join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(Path::new(&pf).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(Path::new(&pf86).join(r"Google\Chrome\Application\chrome.exe"));
        if !local.is_empty() {
            candidates.push(Path::new(&local).join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(Path::new(&local).join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(
                Path::new(&local).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ));
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        for p in [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/microsoft-edge",
            "/snap/bin/chromium",
        ] {
            candidates.push(PathBuf::from(p));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

// ==========================================
// Lightweight RFC 6455 WebSocket Client (127.0.0.1 CDP)
// ==========================================

fn build_ws_masked_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask_vec = random_bytes_vec(4);
    let mask = [mask_vec[0], mask_vec[1], mask_vec[2], mask_vec[3]];
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    frame
}

async fn read_ws_message(
    reader: &mut tokio::io::ReadHalf<TcpStream>,
    pong_tx: &mpsc::UnboundedSender<Vec<u8>>,
) -> Result<Option<String>, String> {
    let mut assembled: Vec<u8> = Vec::new();
    let mut in_text = false;
    loop {
        let mut head = [0u8; 2];
        reader
            .read_exact(&mut head)
            .await
            .map_err(|e| format!("CDP WebSocket closed: {e}"))?;
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let mut payload_len = (head[1] & 0x7f) as u64;
        if payload_len == 126 {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| e.to_string())?;
            payload_len = u16::from_be_bytes(ext) as u64;
        } else if payload_len == 127 {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| e.to_string())?;
            payload_len = u64::from_be_bytes(ext);
        }
        if payload_len > 64 * 1024 * 1024 {
            return Err("CDP WebSocket frame exceeded 64 MB limit".to_string());
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            reader.read_exact(&mut m).await.map_err(|e| e.to_string())?;
            Some(m)
        } else {
            None
        };
        let mut data = vec![0u8; payload_len as usize];
        if payload_len > 0 {
            reader
                .read_exact(&mut data)
                .await
                .map_err(|e| e.to_string())?;
        }
        if let Some(m) = mask {
            for (i, b) in data.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        match opcode {
            0x8 => return Ok(None), // Close
            0x9 => {
                // Ping -> Pong
                let _ = pong_tx.send(build_ws_masked_frame(0xA, &data));
            }
            0xA => {} // Pong
            0x1 => {
                in_text = true;
                assembled.clear();
                assembled.extend_from_slice(&data);
                if fin {
                    return Ok(Some(String::from_utf8_lossy(&assembled).into_owned()));
                }
            }
            0x0 if in_text => {
                assembled.extend_from_slice(&data);
                if fin {
                    return Ok(Some(String::from_utf8_lossy(&assembled).into_owned()));
                }
            }
            _ => {}
        }
    }
}

type PendingCdpMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
type CdpConnection = (
    mpsc::UnboundedSender<Vec<u8>>,
    PendingCdpMap,
    Arc<Notify>,
    Arc<Notify>,
);

fn remove_dir_with_retries(dir: &Path) {
    if !dir.exists() {
        return;
    }
    for attempt in 0..20 {
        if fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(if attempt < 5 { 40 } else { 80 }));
    }
}

fn cleanup_cdp_browser(child: &mut Child, user_data_dir: &Path) {
    if let Some(pid) = child.id() {
        crate::jobs::kill_process_tree_pid(pid);
    }
    let _ = child.start_kill();
    let _ = child.try_wait();
    remove_dir_with_retries(user_data_dir);
}

struct CdpSession {
    child: Child,
    user_data_dir: PathBuf,
    ws_tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: PendingCdpMap,
    load_notify: Arc<Notify>,
    dom_notify: Arc<Notify>,
    next_id: u64,
    cleaned_up: bool,
}

impl CdpSession {
    async fn send_cmd(&mut self, method: &str, params: Value, timeout_ms: u64) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        let frame = build_ws_masked_frame(0x1, payload.as_bytes());
        if self.ws_tx.send(frame).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err("CDP browser session disconnected.".to_string());
        }
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("CDP browser session closed unexpectedly.".to_string()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(format!("CDP command {method} timed out after {}s.", timeout_ms / 1000))
            }
        }
    }

    fn is_alive(&mut self) -> bool {
        !self.ws_tx.is_closed() && matches!(self.child.try_wait(), Ok(None))
    }

    fn cleanup_now(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        cleanup_cdp_browser(&mut self.child, &self.user_data_dir);
    }

    async fn close_gracefully(mut self) {
        let _ = self.send_cmd("Browser.close", json!({}), 1500).await;
        let _ = tokio::time::timeout(Duration::from_millis(1200), self.child.wait()).await;
        self.cleanup_now();
    }
}

impl Drop for CdpSession {
    fn drop(&mut self) {
        self.cleanup_now();
    }
}

fn is_loopback_browser_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.eq_ignore_ascii_case("about:blank")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("chrome-error://")
    {
        return true;
    }
    if let Some(inner) = trimmed.strip_prefix("blob:") {
        if inner.starts_with("null/") {
            return true;
        }
        return is_loopback_browser_url(inner);
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return false;
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

async fn connect_cdp_websocket(
    ws_url: &str,
    console_logs: Arc<StdMutex<Vec<Value>>>,
    allow_external_flag: Arc<AtomicBool>,
) -> Result<CdpConnection, String> {
    let parsed = Url::parse(ws_url).map_err(|e| format!("Invalid CDP WebSocket URL: {e}"))?;
    let host = parsed.host_str().unwrap_or("127.0.0.1");
    let port = parsed.port().unwrap_or(9222);
    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };

    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| format!("Failed connecting to CDP WebSocket {host}:{port}: {e}"))?;

    let ws_key = base64::engine::general_purpose::STANDARD.encode(random_bytes_vec(16));
    let handshake = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(handshake.as_bytes())
        .await
        .map_err(|e| format!("CDP WebSocket handshake write failed: {e}"))?;

    // Read HTTP 101 response headers
    let mut resp_buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream
            .read_exact(&mut byte)
            .await
            .map_err(|e| format!("CDP WebSocket handshake read failed: {e}"))?;
        resp_buf.push(byte[0]);
        if resp_buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if resp_buf.len() > 16384 {
            return Err("CDP WebSocket handshake response too large.".to_string());
        }
    }
    let header_str = String::from_utf8_lossy(&resp_buf);
    if !header_str.starts_with("HTTP/1.1 101") {
        return Err(format!(
            "CDP WebSocket upgrade rejected: {}",
            header_str.lines().next().unwrap_or("")
        ));
    }

    let (mut reader, mut writer) = tokio::io::split(stream);
    let (ws_tx, mut ws_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let pending: PendingCdpMap = Arc::new(StdMutex::new(HashMap::new()));
    let load_notify = Arc::new(Notify::new());
    let dom_notify = Arc::new(Notify::new());

    tokio::spawn(async move {
        while let Some(frame) = ws_rx.recv().await {
            if writer.write_all(&frame).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let pending_c = pending.clone();
    let load_c = load_notify.clone();
    let dom_c = dom_notify.clone();
    let pong_tx = ws_tx.clone();
    let fetch_tx = ws_tx.clone();
    let fetch_cmd_id = Arc::new(AtomicU64::new(1_000_000_000));
    tokio::spawn(async move {
        while let Ok(Some(text)) = read_ws_message(&mut reader, &pong_tx).await {
            let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                if let Some(tx) = pending_c.lock().unwrap().remove(&id) {
                    if let Some(err) = msg.get("error") {
                        let emsg = err
                            .get("message")
                            .and_then(|v| v.as_str())
                            .map(String::from)
                            .unwrap_or_else(|| err.to_string());
                        let _ = tx.send(Err(emsg));
                    } else {
                        let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
                continue;
            }
            let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
            match method {
                "Fetch.requestPaused" => {
                    if let Some(params) = msg.get("params") {
                        if let Some(req_id) = params.get("requestId").and_then(|v| v.as_str()) {
                            let req_url = params
                                .pointer("/request/url")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let allowed = allow_external_flag.load(Ordering::Relaxed)
                                || is_loopback_browser_url(req_url);
                            let cid = fetch_cmd_id.fetch_add(1, Ordering::Relaxed);
                            let reply = if allowed {
                                json!({
                                    "id": cid,
                                    "method": "Fetch.continueRequest",
                                    "params": { "requestId": req_id }
                                })
                            } else {
                                json!({
                                    "id": cid,
                                    "method": "Fetch.failRequest",
                                    "params": { "requestId": req_id, "errorReason": "BlockedByClient" }
                                })
                            };
                            let _ = fetch_tx.send(build_ws_masked_frame(
                                0x1,
                                reply.to_string().as_bytes(),
                            ));
                        }
                    }
                }
                "Page.loadEventFired" => load_c.notify_waiters(),
                "Page.domContentEventFired" => dom_c.notify_waiters(),
                "Runtime.consoleAPICalled" => {
                    if let Some(params) = msg.get("params") {
                        let kind = params.get("type").and_then(|v| v.as_str()).unwrap_or("log");
                        let text = params
                            .get("args")
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .map(|a| {
                                        a.get("value")
                                            .map(|val| match val {
                                                Value::String(s) => s.clone(),
                                                other => other.to_string(),
                                            })
                                            .or_else(|| a.get("description").and_then(|d| d.as_str()).map(String::from))
                                            .unwrap_or_default()
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                        let mut logs = console_logs.lock().unwrap();
                        logs.push(json!({ "ts": unix_ms(), "type": kind, "text": text }));
                        while logs.len() > MAX_CONSOLE_LOGS {
                            logs.remove(0);
                        }
                    }
                }
                "Runtime.exceptionThrown" => {
                    if let Some(details) = msg.get("params").and_then(|p| p.get("exceptionDetails")) {
                        let text = details
                            .get("exception")
                            .and_then(|e| e.get("description"))
                            .and_then(|v| v.as_str())
                            .or_else(|| details.get("text").and_then(|v| v.as_str()))
                            .unwrap_or("Uncaught exception");
                        let mut logs = console_logs.lock().unwrap();
                        logs.push(json!({ "ts": unix_ms(), "type": "pageerror", "text": text }));
                        while logs.len() > MAX_CONSOLE_LOGS {
                            logs.remove(0);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut map = pending_c.lock().unwrap();
        for (_, tx) in map.drain() {
            let _ = tx.send(Err("CDP WebSocket closed.".to_string()));
        }
    });

    Ok((ws_tx, pending, load_notify, dom_notify))
}

struct BrowserControllerInner {
    enabled: bool,
    allow_external_urls: bool,
    allow_external_flag: Arc<AtomicBool>,
    resolution: String,
    disable_gpu: bool,
    idle_timeout: Duration,
    activity_gen: u64,
    idle_task: Option<tokio::task::JoinHandle<()>>,
    console_logs: Arc<StdMutex<Vec<Value>>>,
    session: Option<CdpSession>,
}

impl Drop for BrowserControllerInner {
    fn drop(&mut self) {
        if let Some(task) = self.idle_task.take() {
            task.abort();
        }
    }
}

fn cancel_idle_close(inner: &mut BrowserControllerInner) {
    inner.activity_gen = inner.activity_gen.wrapping_add(1);
    if let Some(task) = inner.idle_task.take() {
        task.abort();
    }
}

fn schedule_idle_close(
    handle: &Arc<AsyncMutex<BrowserControllerInner>>,
    inner: &mut BrowserControllerInner,
) {
    cancel_idle_close(inner);
    if inner.session.is_none() || inner.idle_timeout.is_zero() {
        return;
    }
    let expected_gen = inner.activity_gen;
    let timeout = inner.idle_timeout;
    let weak = Arc::downgrade(handle);
    inner.idle_task = Some(tokio::spawn(async move {
        tokio::time::sleep(timeout).await;
        let Some(arc) = weak.upgrade() else {
            return;
        };
        let mut inner = arc.lock().await;
        if inner.activity_gen != expected_gen {
            return;
        }
        inner.idle_task = None;
        if let Some(sess) = inner.session.take() {
            sess.close_gracefully().await;
        }
    }));
}

#[derive(Clone)]
pub struct BrowserControllerHandle {
    inner: Arc<AsyncMutex<BrowserControllerInner>>,
}

impl BrowserControllerHandle {
    pub fn from_env() -> Self {
        let enabled = std::env::var("LATCH_BROWSER_ENABLED")
            .map(|v| v != "0")
            .unwrap_or(true);
        let allow_external_urls = std::env::var("LATCH_BROWSER_ALLOW_EXTERNAL")
            .map(|v| v == "1")
            .unwrap_or(false);
        let res = std::env::var("LATCH_SCREENSHOT_RESOLUTION").unwrap_or_else(|_| "720p".to_string());
        let resolution = match res.as_str() {
            "480p" | "720p" | "1080p" => res,
            _ => "720p".to_string(),
        };
        let disable_gpu = std::env::var("LATCH_BROWSER_DISABLE_GPU")
            .map(|v| v == "1")
            .unwrap_or(false);
        let idle_timeout =
            parse_idle_timeout_secs(std::env::var("LATCH_BROWSER_IDLE_TIMEOUT_SECS").ok().as_deref());
        Self::with_config(enabled, allow_external_urls, resolution, disable_gpu, idle_timeout)
    }

    pub fn new(enabled: bool, allow_external_urls: bool, resolution: String) -> Self {
        Self::with_config(
            enabled,
            allow_external_urls,
            resolution,
            false,
            Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
        )
    }

    fn with_config(
        enabled: bool,
        allow_external_urls: bool,
        resolution: String,
        disable_gpu: bool,
        idle_timeout: Duration,
    ) -> Self {
        let res = match resolution.as_str() {
            "480p" | "720p" | "1080p" => resolution,
            _ => "720p".to_string(),
        };
        Self {
            inner: Arc::new(AsyncMutex::new(BrowserControllerInner {
                enabled,
                allow_external_urls,
                allow_external_flag: Arc::new(AtomicBool::new(allow_external_urls)),
                resolution: res,
                disable_gpu,
                idle_timeout,
                activity_gen: 0,
                idle_task: None,
                console_logs: Arc::new(StdMutex::new(Vec::new())),
                session: None,
            })),
        }
    }

    pub async fn update_settings(
        &self,
        enabled: Option<bool>,
        allow_external_urls: Option<bool>,
        resolution: Option<&str>,
    ) {
        let mut inner = self.inner.lock().await;
        if let Some(e) = enabled {
            inner.enabled = e;
        }
        if let Some(a) = allow_external_urls {
            inner.allow_external_urls = a;
            inner.allow_external_flag.store(a, Ordering::Relaxed);
            if let Some(ref mut sess) = inner.session {
                if a {
                    let _ = sess.send_cmd("Fetch.disable", json!({}), 5000).await;
                } else {
                    let _ = sess
                        .send_cmd(
                            "Fetch.enable",
                            json!({ "patterns": [{ "urlPattern": "*" }] }),
                            5000,
                        )
                        .await;
                }
            }
        }
        if let Some(r) = resolution {
            if matches!(r, "480p" | "720p" | "1080p") {
                inner.resolution = r.to_string();
                let (w, h) = get_resolution_viewport(r);
                if let Some(ref mut sess) = inner.session {
                    let _ = sess
                        .send_cmd(
                            "Emulation.setDeviceMetricsOverride",
                            json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }),
                            5000,
                        )
                        .await;
                }
            }
        }
        if !inner.enabled {
            cancel_idle_close(&mut inner);
            if let Some(sess) = inner.session.take() {
                sess.close_gracefully().await;
            }
        }
    }

    pub fn validate_url_with(raw_url: &str, allow_external: bool) -> Result<String, String> {
        let parsed = Url::parse(raw_url.trim()).map_err(|_| format!("Invalid URL: \"{raw_url}\""))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(format!(
                "Only http:// and https:// URLs are allowed (got {}:)",
                parsed.scheme()
            ));
        }
        if !allow_external {
            let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
            let is_local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]");
            if !is_local {
                return Err(format!(
                    "External URL \"{host}\" is blocked. Enable \"Allow external URLs\" in Latch Settings to browse outside localhost."
                ));
            }
        }
        Ok(parsed.to_string())
    }

    async fn ensure_session(inner: &mut BrowserControllerInner) -> Result<(), String> {
        if !inner.enabled {
            return Err("Headless browser tool is disabled in Latch Settings.".to_string());
        }
        if let Some(ref mut sess) = inner.session {
            if sess.is_alive() {
                return Ok(());
            }
        }
        if let Some(old) = inner.session.take() {
            cancel_idle_close(inner);
            old.close_gracefully().await;
        }

        let browser_exe = find_system_browser().ok_or_else(|| {
            "Could not find Microsoft Edge, Google Chrome, or Brave installed on this machine."
                .to_string()
        })?;
        let seq = PROFILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let user_data_dir = std::env::temp_dir().join(format!(
            "latch-cdp-profile-{}-{}-{}",
            std::process::id(),
            unix_ms(),
            seq
        ));
        let _ = fs::create_dir_all(&user_data_dir);
        let (w, h) = get_resolution_viewport(&inner.resolution);

        let is_edge = browser_exe
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase().contains("msedge"))
            .unwrap_or(false);

        let mut cmd = Command::new(&browser_exe);
        cmd.args(build_browser_args(w, h, &user_data_dir, is_edge, inner.disable_gpu))
            .env_clear()
            .envs(crate::jobs::clean_child_env())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&user_data_dir);
                format!("Failed launching headless browser: {e}")
            })?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| {
                cleanup_cdp_browser(&mut child, &user_data_dir);
                "Could not read browser stderr for CDP port.".to_string()
            })?;

        let (port_tx, port_rx) = oneshot::channel::<u16>();
        let port_tx_slot = Arc::new(StdMutex::new(Some(port_tx)));
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(idx) = line.find("ws://127.0.0.1:") {
                    let rest = &line[idx + "ws://127.0.0.1:".len()..];
                    if let Some(port_str) = rest.split('/').next() {
                        if let Ok(port) = port_str.parse::<u16>() {
                            if let Some(tx) = port_tx_slot.lock().unwrap().take() {
                                let _ = tx.send(port);
                            }
                        }
                    }
                }
            }
        });

        let cdp_port = match tokio::time::timeout(Duration::from_secs(12), port_rx).await {
            Ok(Ok(p)) => p,
            Ok(Err(_)) => {
                cleanup_cdp_browser(&mut child, &user_data_dir);
                return Err("Headless browser exited before reporting CDP port.".to_string());
            }
            Err(_) => {
                cleanup_cdp_browser(&mut child, &user_data_dir);
                return Err("Timed out waiting for headless browser CDP port.".to_string());
            }
        };

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| {
                cleanup_cdp_browser(&mut child, &user_data_dir);
                e.to_string()
            })?;
        let mut page_ws_url = String::new();
        for _ in 0..20 {
            if let Ok(resp) = http
                .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
                .send()
                .await
            {
                if let Ok(text) = resp.text().await {
                    if let Ok(Value::Array(targets)) = serde_json::from_str::<Value>(&text) {
                        if let Some(ws) = targets.iter().find_map(|t| {
                            if t.get("type").and_then(|v| v.as_str()) == Some("page") {
                                t.get("webSocketDebuggerUrl")
                                    .and_then(|v| v.as_str())
                                    .map(String::from)
                            } else {
                                None
                            }
                        }) {
                            page_ws_url = ws;
                            break;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        if page_ws_url.is_empty() {
            cleanup_cdp_browser(&mut child, &user_data_dir);
            return Err("Could not discover CDP page WebSocket target.".to_string());
        }

        let (ws_tx, pending, load_notify, dom_notify) = match connect_cdp_websocket(
            &page_ws_url,
            inner.console_logs.clone(),
            inner.allow_external_flag.clone(),
        )
        .await
        {
            Ok(conn) => conn,
            Err(e) => {
                cleanup_cdp_browser(&mut child, &user_data_dir);
                return Err(e);
            }
        };
        let mut sess = CdpSession {
            child,
            user_data_dir,
            ws_tx,
            pending,
            load_notify,
            dom_notify,
            next_id: 1,
            cleaned_up: false,
        };
        let _ = sess.send_cmd("Page.enable", json!({}), 5000).await;
        let _ = sess.send_cmd("Runtime.enable", json!({}), 5000).await;
        let _ = sess.send_cmd("DOM.enable", json!({}), 5000).await;
        if !inner.allow_external_urls {
            let _ = sess
                .send_cmd(
                    "Fetch.enable",
                    json!({ "patterns": [{ "urlPattern": "*" }] }),
                    5000,
                )
                .await;
        }
        let _ = sess
            .send_cmd(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }),
                5000,
            )
            .await;

        inner.session = Some(sess);
        Ok(())
    }

    async fn goto_internal(
        sess: &mut CdpSession,
        safe_url: &str,
        wait_until: &str,
    ) -> Result<(String, String), String> {
        let load_notify = sess.load_notify.clone();
        let dom_notify = sess.dom_notify.clone();
        let load_notified = load_notify.notified();
        let dom_notified = dom_notify.notified();
        tokio::pin!(load_notified);
        tokio::pin!(dom_notified);

        let nav = sess
            .send_cmd("Page.navigate", json!({ "url": safe_url }), 30_000)
            .await?;
        if let Some(err_text) = nav.get("errorText").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            return Err(format!("Navigation error: {err_text}"));
        }

        match wait_until {
            "domcontentloaded" => {
                let _ = tokio::time::timeout(Duration::from_secs(20), dom_notified).await;
            }
            "networkidle" => {
                let _ = tokio::time::timeout(Duration::from_secs(20), load_notified).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            _ => {
                let _ = tokio::time::timeout(Duration::from_secs(20), load_notified).await;
            }
        }

        let info = sess
            .send_cmd(
                "Runtime.evaluate",
                json!({
                    "expression": "JSON.stringify({ url: location.href, title: document.title || '' })",
                    "returnByValue": true
                }),
                5000,
            )
            .await
            .ok()
            .and_then(|r| r.pointer("/result/value").and_then(|v| v.as_str()).map(String::from))
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());

        let final_url = info
            .as_ref()
            .and_then(|v| v.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or(safe_url)
            .to_string();
        let title = info
            .as_ref()
            .and_then(|v| v.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok((final_url, title))
    }

    pub async fn navigate(&self, url: &str, wait_until: &str) -> Result<String, String> {
        let mut inner = self.inner.lock().await;
        let safe_url = Self::validate_url_with(url, inner.allow_external_urls)?;
        Self::ensure_session(&mut inner).await?;
        schedule_idle_close(&self.inner, &mut inner);
        let sess = inner.session.as_mut().unwrap();
        let res = Self::goto_internal(sess, &safe_url, wait_until).await;
        schedule_idle_close(&self.inner, &mut inner);
        let (final_url, title) = res?;
        Ok(format!(
            "Navigated to {final_url} (status: 200, title: \"{title}\")"
        ))
    }

    pub async fn screenshot<F>(
        &self,
        url: Option<&str>,
        full_page: bool,
        selector: Option<&str>,
        save_path: Option<&str>,
        resolve_save_path: F,
    ) -> Result<ToolOutput, String>
    where
        F: FnOnce(&str) -> Result<PathBuf, String>,
    {
        let mut inner = self.inner.lock().await;
        let allow_ext = inner.allow_external_urls;
        let res_name = inner.resolution.clone();
        let (w, h) = get_resolution_viewport(&res_name);
        let safe_url = match url.filter(|s| !s.trim().is_empty()) {
            Some(u) => Some(Self::validate_url_with(u, allow_ext)?),
            None => None,
        };
        Self::ensure_session(&mut inner).await?;
        schedule_idle_close(&self.inner, &mut inner);
        let res: Result<ToolOutput, String> = async {
            let sess = inner.session.as_mut().unwrap();
            let _ = sess
                .send_cmd(
                    "Emulation.setDeviceMetricsOverride",
                    json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }),
                    5000,
                )
                .await;

            if let Some(ref su) = safe_url {
                let _ = Self::goto_internal(sess, su, "load").await?;
            }

        let mut shot_params = json!({ "format": "png" });
        if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
            let sel_json = serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".to_string());
            let expr = format!(
                "(() => {{ const el = document.querySelector({sel_json}); if (!el) return null; el.scrollIntoView({{block:'center',inline:'center'}}); const r = el.getBoundingClientRect(); return {{ x: r.x + window.scrollX, y: r.y + window.scrollY, width: r.width, height: r.height }}; }})()"
            );
            let mut rect: Option<Value> = None;
            for _ in 0..40 {
                if let Ok(r) = sess
                    .send_cmd(
                        "Runtime.evaluate",
                        json!({ "expression": expr, "returnByValue": true }),
                        5000,
                    )
                    .await
                {
                    if let Some(v) = r.pointer("/result/value").filter(|v| v.is_object()) {
                        let rw = v.get("width").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        let rh = v.get("height").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        if rw > 0.0 && rh > 0.0 {
                            rect = Some(v.clone());
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let r = rect.ok_or_else(|| format!("Selector \"{sel}\" not visible within 10s."))?;
            shot_params["clip"] = json!({
                "x": r["x"].as_f64().unwrap_or(0.0),
                "y": r["y"].as_f64().unwrap_or(0.0),
                "width": r["width"].as_f64().unwrap_or(1.0),
                "height": r["height"].as_f64().unwrap_or(1.0),
                "scale": 1
            });
            shot_params["captureBeyondViewport"] = json!(true);
        } else if full_page {
            shot_params["captureBeyondViewport"] = json!(true);
            if let Ok(metrics) = sess.send_cmd("Page.getLayoutMetrics", json!({}), 5000).await {
                if let Some(cs) = metrics.get("cssContentSize").or_else(|| metrics.get("contentSize")) {
                    let cw = cs.get("width").and_then(|v| v.as_f64()).unwrap_or(w as f64);
                    let ch = cs.get("height").and_then(|v| v.as_f64()).unwrap_or(h as f64);
                    shot_params["clip"] = json!({
                        "x": 0,
                        "y": 0,
                        "width": cw.max(1.0),
                        "height": ch.max(1.0),
                        "scale": 1
                    });
                }
            }
        }

        let shot = sess
            .send_cmd("Page.captureScreenshot", shot_params, 20_000)
            .await?;
        let data_b64 = shot
            .get("data")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "CDP captureScreenshot returned empty data.".to_string())?
            .to_string();

        let mut saved_note = String::new();
        if let Some(sp) = save_path.filter(|s| !s.trim().is_empty()) {
            let target = resolve_save_path(sp)?;
            if let Ok(meta) = fs::symlink_metadata(&target) {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "Security Violation: Refusing to save screenshot through symlink \"{sp}\"."
                    ));
                }
            }
            let png_bytes = base64::engine::general_purpose::STANDARD
                .decode(&data_b64)
                .map_err(|e| format!("Failed decoding PNG base64: {e}"))?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&target, &png_bytes).map_err(|e| e.to_string())?;
            saved_note = format!(" Saved to {sp}.");
        }

        let info = sess
            .send_cmd(
                "Runtime.evaluate",
                json!({
                    "expression": "JSON.stringify({ url: location.href, title: document.title || '' })",
                    "returnByValue": true
                }),
                5000,
            )
            .await
            .ok()
            .and_then(|r| r.pointer("/result/value").and_then(|v| v.as_str()).map(String::from))
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let page_url = info
            .as_ref()
            .and_then(|v| v.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or("about:blank");
        let title = info
            .as_ref()
            .and_then(|v| v.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        Ok(ToolOutput::Blocks(vec![
            json!({ "type": "image", "data": data_b64, "mimeType": "image/png" }),
            json!({
                "type": "text",
                "text": format!(
                    "Captured {res_name} ({w}x{h}{}) screenshot of {page_url} (\"{title}\").{saved_note}",
                    if full_page { ", fullPage" } else { "" }
                )
            }),
        ]))
        }
        .await;
        schedule_idle_close(&self.inner, &mut inner);
        res
    }

    pub async fn interact(
        &self,
        action: &str,
        selector: Option<&str>,
        text: Option<&str>,
        key: Option<&str>,
        script: Option<&str>,
    ) -> Result<String, String> {
        let mut inner = self.inner.lock().await;
        if action == "console_logs" {
            let logs = inner.console_logs.lock().unwrap();
            let start = logs.len().saturating_sub(40);
            return Ok(serde_json::to_string_pretty(&logs[start..]).unwrap_or_else(|_| "[]".to_string()));
        }
        if action == "close" {
            return if Self::close_session_locked(&mut inner).await {
                Ok("Closed headless browser session.".to_string())
            } else {
                Ok("No active headless browser session.".to_string())
            };
        }
        Self::ensure_session(&mut inner).await?;
        schedule_idle_close(&self.inner, &mut inner);
        let res: Result<String, String> = async {
            let sess = inner.session.as_mut().unwrap();
            match action {
            "click" | "hover" => {
                let sel = selector
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| format!("selector is required for {action}"))?;
                let sel_json = serde_json::to_string(sel).unwrap();
                let expr = format!(
                    "(() => {{ const el = document.querySelector({sel_json}); if (!el) return null; el.scrollIntoView({{block:'center',inline:'center'}}); const r = el.getBoundingClientRect(); return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }}; }})()"
                );
                let pt = sess
                    .send_cmd("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), 10_000)
                    .await?
                    .pointer("/result/value")
                    .cloned()
                    .filter(|v| v.is_object())
                    .ok_or_else(|| format!("Selector \"{sel}\" not found."))?;
                let x = pt["x"].as_f64().unwrap_or(0.0);
                let y = pt["y"].as_f64().unwrap_or(0.0);
                let _ = sess
                    .send_cmd("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }), 5000)
                    .await?;
                if action == "click" {
                    let _ = sess
                        .send_cmd("Input.dispatchMouseEvent", json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }), 5000)
                        .await?;
                    let _ = sess
                        .send_cmd("Input.dispatchMouseEvent", json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }), 5000)
                        .await?;
                    Ok(format!("Clicked \"{sel}\""))
                } else {
                    Ok(format!("Hovered \"{sel}\""))
                }
            }
            "fill" => {
                let sel = selector
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "selector is required for fill".to_string())?;
                let val = text.unwrap_or("");
                let sel_json = serde_json::to_string(sel).unwrap();
                let val_json = serde_json::to_string(val).unwrap();
                let expr = format!(
                    "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; el.focus(); const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set; if (setter) setter.call(el, {val_json}); else el.value = {val_json}; el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }})); return true; }})()"
                );
                let ok = sess
                    .send_cmd("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), 10_000)
                    .await?
                    .pointer("/result/value")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !ok {
                    return Err(format!("Selector \"{sel}\" not found."));
                }
                Ok(format!("Filled \"{sel}\""))
            }
            "press" => {
                let k = key
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "key is required for press".to_string())?;
                if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
                    let sel_json = serde_json::to_string(sel).unwrap();
                    let _ = sess
                        .send_cmd(
                            "Runtime.evaluate",
                            json!({ "expression": format!("document.querySelector({sel_json})?.focus()"), "returnByValue": true }),
                            5000,
                        )
                        .await;
                }
                let (text_val, vk) = match k {
                    "Enter" => ("\r", 13),
                    "Escape" => ("", 27),
                    "Tab" => ("\t", 9),
                    "Backspace" => ("", 8),
                    "ArrowUp" => ("", 38),
                    "ArrowDown" => ("", 40),
                    "ArrowLeft" => ("", 37),
                    "ArrowRight" => ("", 39),
                    other if other.chars().count() == 1 => (other, other.as_bytes()[0] as i32),
                    _ => ("", 0),
                };
                let mut down = json!({ "type": "keyDown", "key": k });
                if !text_val.is_empty() {
                    down["text"] = json!(text_val);
                }
                if vk > 0 {
                    down["windowsVirtualKeyCode"] = json!(vk);
                }
                let _ = sess.send_cmd("Input.dispatchKeyEvent", down, 5000).await?;
                let _ = sess
                    .send_cmd("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": k }), 5000)
                    .await?;
                Ok(format!("Pressed \"{k}\""))
            }
            "wait_for_selector" => {
                let sel = selector
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "selector is required for wait_for_selector".to_string())?;
                let sel_json = serde_json::to_string(sel).unwrap();
                let expr = format!(
                    "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; const s = getComputedStyle(el); const r = el.getBoundingClientRect(); return s.visibility !== 'hidden' && s.display !== 'none' && (r.width > 0 || r.height > 0); }})()"
                );
                for _ in 0..60 {
                    if let Ok(r) = sess
                        .send_cmd("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), 5000)
                        .await
                    {
                        if r.pointer("/result/value").and_then(|v| v.as_bool()) == Some(true) {
                            return Ok(format!("Selector \"{sel}\" is visible"));
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(format!("Timed out waiting for selector \"{sel}\" to become visible (15s)."))
            }
            "eval" => {
                let code = script
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "script is required for eval".to_string())?;
                let res = sess
                    .send_cmd(
                        "Runtime.evaluate",
                        json!({
                            "expression": code,
                            "awaitPromise": true,
                            "returnByValue": true
                        }),
                        15_000,
                    )
                    .await?;
                if let Some(exc) = res.get("exceptionDetails") {
                    let msg = exc
                        .get("exception")
                        .and_then(|e| e.get("description"))
                        .and_then(|v| v.as_str())
                        .or_else(|| exc.get("text").and_then(|v| v.as_str()))
                        .unwrap_or("Script evaluation failed");
                    return Err(msg.to_string());
                }
                let val = res.pointer("/result/value").cloned().unwrap_or(Value::Null);
                Ok(serde_json::to_string_pretty(&val).unwrap_or_else(|_| "null".to_string()))
            }
            _ => Err(format!(
                "Unsupported browser action \"{action}\". Use: click, fill, press, hover, wait_for_selector, eval, console_logs, close."
            )),
            }
        }
        .await;
        schedule_idle_close(&self.inner, &mut inner);
        res
    }

    async fn close_session_locked(inner: &mut BrowserControllerInner) -> bool {
        cancel_idle_close(inner);
        if let Some(sess) = inner.session.take() {
            sess.close_gracefully().await;
            true
        } else {
            false
        }
    }

    pub async fn close(&self) {
        let mut inner = self.inner.lock().await;
        Self::close_session_locked(&mut inner).await;
    }

    #[cfg(test)]
    async fn active_profile_dir(&self) -> Option<PathBuf> {
        let inner = self.inner.lock().await;
        inner.session.as_ref().map(|s| s.user_data_dir.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::Html;
    use axum::routing::get;
    use axum::Router;
    use tokio::net::TcpListener;

    #[test]
    fn resolution_presets_and_url_validation() {
        assert_eq!(get_resolution_viewport("480p"), (854, 480));
        assert_eq!(get_resolution_viewport("720p"), (1280, 720));
        assert_eq!(get_resolution_viewport("1080p"), (1920, 1080));
        assert_eq!(get_resolution_viewport("unknown"), (1280, 720));

        assert_eq!(
            BrowserControllerHandle::validate_url_with("http://localhost:3000/app", false).unwrap(),
            "http://localhost:3000/app"
        );
        assert_eq!(
            BrowserControllerHandle::validate_url_with("http://127.0.0.1:8080", false).unwrap(),
            "http://127.0.0.1:8080/"
        );
        assert!(BrowserControllerHandle::validate_url_with("https://example.com", false)
            .unwrap_err()
            .contains("External URL"));
        assert_eq!(
            BrowserControllerHandle::validate_url_with("https://example.com", true).unwrap(),
            "https://example.com/"
        );

        let local_ip = "127.0.0.1";
        let meta_ip = "169.254.169.254";
        assert!(is_loopback_browser_url("http://localhost:3000/app"));
        assert!(is_loopback_browser_url(&format!("http://{local_ip}:8080/")));
        assert!(is_loopback_browser_url("about:blank"));
        assert!(is_loopback_browser_url("data:image/png;base64,AAAA"));
        assert!(is_loopback_browser_url("blob:http://localhost:3000/abc"));
        assert!(!is_loopback_browser_url("https://example.com/"));
        assert!(!is_loopback_browser_url(&format!("http://{meta_ip}/latest/meta-data")));
        assert!(!is_loopback_browser_url("file:///C:/Windows/win.ini"));
    }

    #[test]
    fn browser_launch_args_and_idle_timeout_parsing() {
        let profile = Path::new("/tmp/latch-cdp-test");
        let default_args = build_browser_args(1280, 720, profile, true, false);
        assert!(default_args.iter().any(|a| a == "--headless=new"));
        assert!(!default_args.iter().any(|a| a == "--disable-gpu"));
        assert!(default_args
            .iter()
            .any(|a| a == "--edge-skip-compat-layer-relaunch"));
        assert_eq!(default_args.last().map(String::as_str), Some("about:blank"));

        let sw_chrome_args = build_browser_args(854, 480, profile, false, true);
        assert!(sw_chrome_args.iter().any(|a| a == "--disable-gpu"));
        assert!(!sw_chrome_args
            .iter()
            .any(|a| a == "--edge-skip-compat-layer-relaunch"));

        assert_eq!(
            parse_idle_timeout_secs(None),
            Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS)
        );
        assert_eq!(parse_idle_timeout_secs(Some("0")), Duration::ZERO);
        assert_eq!(parse_idle_timeout_secs(Some(" 45 ")), Duration::from_secs(45));
        assert_eq!(
            parse_idle_timeout_secs(Some("not-a-number")),
            Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS)
        );
    }

    #[tokio::test]
    async fn cdp_live_navigate_interact_and_screenshot_when_browser_present() {
        if find_system_browser().is_none() {
            return;
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new().route(
            "/",
            get(|| async {
                Html(
                    r#"<!doctype html><html><head><title>CDP QA</title></head><body>
                    <h1 id="hdr">Hello CDP</h1>
                    <input id="inp" value="" />
                    <button id="btn" onclick="document.getElementById('hdr').textContent='Clicked:'+document.getElementById('inp').value; console.log('cdp-clicked');">Go</button>
                    </body></html>"#,
                )
            }),
        );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ctrl = BrowserControllerHandle::new(true, false, "480p".to_string());
        let nav = ctrl
            .navigate(&format!("http://127.0.0.1:{port}/"), "load")
            .await
            .unwrap();
        assert!(nav.contains("CDP QA"), "{nav}");

        ctrl.interact("fill", Some("#inp"), Some("RustCDP"), None, None)
            .await
            .unwrap();
        ctrl.interact("click", Some("#btn"), None, None, None)
            .await
            .unwrap();

        let eval_res = ctrl
            .interact("eval", None, None, None, Some("document.getElementById('hdr').textContent"))
            .await
            .unwrap();
        assert!(eval_res.contains("Clicked:RustCDP"), "{eval_res}");

        let logs = ctrl
            .interact("console_logs", None, None, None, None)
            .await
            .unwrap();
        assert!(logs.contains("cdp-clicked"), "{logs}");

        match ctrl
            .screenshot(None, false, None, None, |_| unreachable!())
            .await
            .unwrap()
        {
            ToolOutput::Blocks(blocks) => {
                assert_eq!(blocks[0]["type"], "image");
                assert_eq!(blocks[0]["mimeType"], "image/png");
                let b64 = blocks[0]["data"].as_str().unwrap();
                let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            }
            _ => panic!("expected image blocks"),
        }

        let profile_dir = ctrl
            .active_profile_dir()
            .await
            .expect("CDP session should have an active profile directory");
        assert!(profile_dir.is_dir(), "CDP profile dir should exist while open");

        let close_msg = ctrl
            .interact("close", None, None, None, None)
            .await
            .unwrap();
        assert_eq!(close_msg, "Closed headless browser session.");
        assert!(
            ctrl.active_profile_dir().await.is_none(),
            "interact(close) should clear the active CDP session"
        );
        assert!(
            !profile_dir.exists(),
            "interact(close) should terminate browser tree and remove temp profile {}",
            profile_dir.display()
        );
        let second_close = ctrl
            .interact("close", None, None, None, None)
            .await
            .unwrap();
        assert_eq!(second_close, "No active headless browser session.");
        ctrl.close().await;
        srv.abort();
    }

    #[tokio::test]
    async fn interact_close_without_session_is_noop() {
        let ctrl = BrowserControllerHandle::new(true, false, "480p".to_string());
        let msg = ctrl
            .interact("close", None, None, None, None)
            .await
            .unwrap();
        assert_eq!(msg, "No active headless browser session.");
        assert!(ctrl.active_profile_dir().await.is_none());

        let disabled = BrowserControllerHandle::new(false, false, "480p".to_string());
        let disabled_msg = disabled
            .interact("close", None, None, None, None)
            .await
            .unwrap();
        assert_eq!(disabled_msg, "No active headless browser session.");
    }

    #[tokio::test]
    async fn cdp_idle_auto_close_when_browser_present() {
        if find_system_browser().is_none() {
            return;
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new().route("/", get(|| async { Html("<h1>Idle Test</h1>") }));
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ctrl = BrowserControllerHandle::with_config(
            true,
            false,
            "480p".to_string(),
            false,
            Duration::from_millis(600),
        );
        ctrl.navigate(&format!("http://127.0.0.1:{port}/"), "load")
            .await
            .unwrap();
        let profile_dir = ctrl
            .active_profile_dir()
            .await
            .expect("CDP session should be active after navigate");

        // Activity before expiry must reset the idle timer.
        tokio::time::sleep(Duration::from_millis(350)).await;
        ctrl.interact("eval", None, None, None, Some("1 + 1"))
            .await
            .unwrap();
        assert_eq!(ctrl.active_profile_dir().await.as_deref(), Some(profile_dir.as_path()));

        // Once idle past the timeout, the session and temp profile are automatically cleaned up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while tokio::time::Instant::now() < deadline {
            if ctrl.active_profile_dir().await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            ctrl.active_profile_dir().await.is_none(),
            "CDP session should auto-close after idle timeout"
        );
        assert!(
            !profile_dir.exists(),
            "Idle auto-close should remove temp profile {}",
            profile_dir.display()
        );
        srv.abort();
    }
}
