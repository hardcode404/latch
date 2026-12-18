use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::mcp_oauth::{get_oauth_status, get_valid_oauth_access_token, normalize_resource_url};
use crate::tools::ToolOutput;

const MAX_HTTP_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpConfig {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub mode: String,
    pub enabled: bool,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: String,
    pub auth_type: String,
    pub api_key: String,
    pub api_key_header: String,
    pub headers: BTreeMap<String, String>,
    pub oauth_client_id: String,
    pub oauth_client_secret: String,
    pub oauth_scope: String,
    pub model: String,
    pub system_prompt: String,
    pub timeout_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalToolDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
}

pub fn slugify_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in raw.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    let trimmed = out.trim_matches('_');
    let clipped: String = trimmed.chars().take(32).collect();
    if clipped.is_empty() {
        fallback.to_string()
    } else {
        clipped
    }
}

pub fn sanitize_tool_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "tool".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn normalize_openai_base_url(raw_url: &str) -> String {
    let mut u = raw_url.trim().to_string();
    if u.is_empty() {
        return String::new();
    }
    let lower = u.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        u = format!("http://{u}");
    }
    u = u.trim_end_matches('/').to_string();
    for suffix in ["/chat/completions", "/completions", "/models"] {
        if u.to_ascii_lowercase().ends_with(suffix) {
            u.truncate(u.len() - suffix.len());
        }
    }
    let has_ver = u
        .rsplit('/')
        .next()
        .is_some_and(|seg| {
            let s = seg.to_ascii_lowercase();
            s.starts_with('v') && s.len() >= 2 && s[1..].chars().all(|c| c.is_ascii_digit())
        });
    if !has_ver {
        u.push_str("/v1");
    }
    u
}

fn is_valid_header_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^'
                        | b'_' | b'`' | b'|' | b'~'
                )
        })
}

fn is_reserved_header(k: &str) -> bool {
    matches!(
        k.to_ascii_lowercase().as_str(),
        "host" | "content-length" | "connection" | "transfer-encoding"
    )
}

fn is_reserved_env(k: &str) -> bool {
    let up = k.trim().to_ascii_uppercase();
    up.starts_with("LATCH_")
}

pub fn sanitize_header_name(raw: &str, fallback: &str) -> String {
    let cleaned = raw.trim();
    if !is_valid_header_name(cleaned) || is_reserved_header(cleaned) {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

pub fn sanitize_env_map(raw: Option<&Value>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let mut assign = |raw_k: &str, raw_v: &str| {
        let key = raw_k.trim();
        if key.is_empty()
            || key.contains(['\r', '\n', '\0', '='])
            || is_reserved_env(key)
        {
            return;
        }
        let val = raw_v.replace(['\r', '\n', '\0'], "");
        env.insert(key.to_string(), val);
    };
    match raw {
        Some(Value::String(s)) => {
            for line in s.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    if !k.trim().is_empty() {
                        assign(k, v);
                    }
                }
            }
        }
        Some(Value::Object(map)) => {
            for (k, v) in map {
                let vs = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                assign(k, &vs);
            }
        }
        _ => {}
    }
    env
}

pub fn sanitize_headers_map(raw: Option<&Value>) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    let mut assign = |raw_k: &str, raw_v: &str| {
        let key = raw_k.trim();
        if !is_valid_header_name(key) || is_reserved_header(key) {
            return;
        }
        let val = raw_v.replace(['\r', '\n', '\0'], "").trim().to_string();
        if val.is_empty() {
            return;
        }
        headers.insert(key.to_string(), val);
    };
    match raw {
        Some(Value::String(s)) => {
            for line in s.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    if !k.trim().is_empty() {
                        assign(k, v);
                    }
                }
            }
        }
        Some(Value::Object(map)) => {
            for (k, v) in map {
                let vs = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                assign(k, &vs);
            }
        }
        _ => {}
    }
    headers
}

fn split_args_string(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in s.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn sanitize_external_mcps(raw_list: &Value) -> Vec<ExternalMcpConfig> {
    let Some(arr) = raw_list.as_array() else {
        return Vec::new();
    };
    let mut seen_ids = HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let transport = obj
            .get("transport")
            .and_then(|v| v.as_str())
            .filter(|s| matches!(*s, "stdio" | "http" | "openai-http"))
            .unwrap_or("stdio")
            .to_string();
        let raw_id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| obj.get("name").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()))
            .unwrap_or(&transport);
        let mut id = slugify_id(raw_id, "mcp");
        while seen_ids.contains(&id) {
            id.push_str("_2");
        }
        seen_ids.insert(id.clone());

        let args = match obj.get("args") {
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect(),
            Some(Value::String(s)) if !s.trim().is_empty() => split_args_string(s),
            _ => Vec::new(),
        };

        let env = sanitize_env_map(obj.get("env"));
        let headers = sanitize_headers_map(obj.get("headers"));
        let api_key = obj
            .get("apiKey")
            .and_then(|v| v.as_str())
            .map(|s| s.replace(['\r', '\n', '\0'], "").trim().to_string())
            .unwrap_or_default();
        let api_key_header = sanitize_header_name(
            obj.get("apiKeyHeader").and_then(|v| v.as_str()).unwrap_or(""),
            "X-API-Key",
        );
        let raw_auth = obj
            .get("authType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let auth_type = match raw_auth.as_str() {
            "oauth" => "oauth",
            "header" => "header",
            "bearer" => "bearer",
            "none" => "none",
            _ if !api_key.is_empty() => "bearer",
            _ => "none",
        }
        .to_string();

        let name: String = obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .chars()
            .take(64)
            .collect();
        let mode = if obj.get("mode").and_then(|v| v.as_str()) == Some("proxy") {
            "proxy".to_string()
        } else {
            "direct".to_string()
        };
        let timeout_sec = obj
            .get("timeoutSec")
            .and_then(|v| v.as_u64())
            .unwrap_or(120)
            .clamp(5, 600);

        out.push(ExternalMcpConfig {
            id,
            name,
            transport,
            mode,
            enabled: obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            command: obj
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            args,
            env,
            url: obj
                .get("url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            auth_type,
            api_key,
            api_key_header,
            headers,
            oauth_client_id: obj
                .get("oauthClientId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            oauth_client_secret: obj
                .get("oauthClientSecret")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            oauth_scope: obj
                .get("oauthScope")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            model: obj
                .get("model")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            system_prompt: obj
                .get("systemPrompt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            timeout_sec,
        });
    }
    out
}

pub fn parse_json_or_sse(raw: &str, content_type: &str) -> Result<Option<Value>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if content_type.contains("text/event-stream")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("event:")
    {
        let mut messages = Vec::new();
        let normalized = trimmed.replace("\r\n", "\n");
        for block in normalized.split("\n\n") {
            let data_lines: Vec<&str> = block
                .lines()
                .filter_map(|l| l.strip_prefix("data:").map(str::trim_start))
                .collect();
            if data_lines.is_empty() {
                continue;
            }
            let joined = data_lines.join("\n");
            let j = joined.trim();
            if j.is_empty() || j == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(j) {
                messages.push(v);
            }
        }
        for m in messages.iter().rev() {
            if m.get("result").is_some() || m.get("error").is_some() {
                return Ok(Some(m.clone()));
            }
        }
        return Ok(messages.pop());
    }
    serde_json::from_str::<Value>(trimmed)
        .map(Some)
        .map_err(|e| format!("Invalid JSON response: {e}"))
}

async fn http_json_request(
    url_str: &str,
    method: reqwest::Method,
    headers: &BTreeMap<String, String>,
    body: Option<String>,
    timeout_ms: u64,
) -> Result<(u16, HashMap<String, String>, String), String> {
    let parsed = url::Url::parse(url_str).map_err(|_| format!("Invalid URL: {url_str}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("Unsupported URL protocol: {}:", parsed.scheme()));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let mut req = client.request(method, url_str);
    let mut has_ct = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_ct = true;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        if !has_ct {
            req = req.header("Content-Type", "application/json");
        }
        req = req.body(b);
    }
    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("Request to {url_str} failed: {e}"))?;
    let status = resp.status().as_u16();
    let mut resp_headers = HashMap::new();
    for (k, v) in resp.headers() {
        if let Ok(vs) = v.to_str() {
            resp_headers.insert(k.as_str().to_ascii_lowercase(), vs.to_string());
        }
    }
    if let Some(cl) = resp.content_length() {
        if cl > MAX_HTTP_RESPONSE_BYTES as u64 {
            return Err(format!(
                "Response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
            ));
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading response body: {e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
            return Err(format!(
                "Response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    Ok((status, resp_headers, raw))
}

fn parse_tools_array(val: Option<&Value>) -> Vec<ExternalToolDef> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?.to_string();
                    let description = item
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let input_schema = item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                    Some(ExternalToolDef {
                        name,
                        description,
                        input_schema,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// ==========================================
// 1. Stdio External MCP Client
// ==========================================

type PendingRpcMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct StdioMcpClient {
    config: ExternalMcpConfig,
    child: Option<Child>,
    stdin_tx: Option<mpsc::UnboundedSender<String>>,
    pending: PendingRpcMap,
    next_id: u64,
    tools: Vec<ExternalToolDef>,
    connected: bool,
    last_error: Option<String>,
}

impl StdioMcpClient {
    fn new(config: ExternalMcpConfig) -> Self {
        Self {
            config,
            child: None,
            stdin_tx: None,
            pending: Arc::new(StdMutex::new(HashMap::new())),
            next_id: 1,
            tools: Vec::new(),
            connected: false,
            last_error: None,
        }
    }

    async fn ensure_connected(&mut self) -> Result<(), String> {
        if self.connected && self.stdin_tx.is_some() {
            if let Some(ref mut ch) = self.child {
                if matches!(ch.try_wait(), Ok(None)) {
                    return Ok(());
                }
            }
        }
        self.connect().await
    }

    async fn connect(&mut self) -> Result<(), String> {
        if self.config.command.is_empty() {
            return Err(format!(
                "MCP \"{}\" has no command configured",
                self.config.name
            ));
        }
        if self.config.command.contains(['\r', '\n', '\0'])
            || self.config.args.iter().any(|a| a.contains(['\r', '\n', '\0']))
        {
            return Err(format!(
                "MCP \"{}\" contains invalid control characters in command or args",
                self.config.name
            ));
        }
        self.close();

        let is_win_batch = cfg!(windows)
            && (self.config.command.to_ascii_lowercase().ends_with(".cmd")
                || self.config.command.to_ascii_lowercase().ends_with(".bat"));
        let mut cmd = if is_win_batch {
            let has_cmd_meta = |s: &str| {
                s.contains(['&', '|', '<', '>', '^', '%', '!', '\r', '\n', '\0'])
            };
            if has_cmd_meta(&self.config.command)
                || self.config.args.iter().any(|a| has_cmd_meta(a))
            {
                return Err(format!(
                    "Security Violation: MCP \"{}\" batch command/args contain shell metacharacters.",
                    self.config.name
                ));
            }
            let mut c = Command::new("cmd.exe");
            c.arg("/d").arg("/c").arg(&self.config.command).args(&self.config.args);
            c
        } else {
            let mut c = Command::new(&self.config.command);
            c.args(&self.config.args);
            c
        };
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child_env: HashMap<String, String> = std::env::vars()
            .filter(|(k, _)| !is_reserved_env(k))
            .collect();
        for (k, v) in &self.config.env {
            child_env.insert(k.clone(), v.clone());
        }
        cmd.env_clear().envs(child_env);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed spawning MCP \"{}\": {e}", self.config.name))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to open child stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to open child stdout".to_string())?;
        let stderr = child.stderr.take();

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });

        let pending_c = self.pending.clone();
        let cfg_name = self.config.name.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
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
                }
            }
            let mut map = pending_c.lock().unwrap();
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(format!("MCP \"{cfg_name}\" exited")));
            }
        });

        if let Some(err_stream) = stderr {
            let id_tag = self.config.id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let t = line.trim();
                    if !t.is_empty() {
                        eprintln!("[MCP:{id_tag}] {t}");
                    }
                }
            });
        }

        self.child = Some(child);
        self.stdin_tx = Some(stdin_tx);

        let init_res = async {
            self.rpc(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "Latch-MCP-Hub", "version": "0.1.4" }
                }),
            )
            .await?;
            self.notify("notifications/initialized", json!({}));
            let listed = self.rpc("tools/list", json!({})).await?;
            self.tools = parse_tools_array(listed.get("tools"));
            self.connected = true;
            self.last_error = None;
            Ok::<(), String>(())
        }
        .await;

        if let Err(e) = init_res {
            self.last_error = Some(e.clone());
            self.close();
            return Err(e);
        }
        Ok(())
    }

    fn notify(&self, method: &str, params: Value) {
        if let Some(ref tx) = self.stdin_tx {
            let line = json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string();
            let _ = tx.send(line);
        }
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let tx = self
            .stdin_tx
            .as_ref()
            .ok_or_else(|| format!("MCP \"{}\" process is not running", self.config.name))?;
        let id = self.next_id;
        self.next_id += 1;
        let (resp_tx, resp_rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, resp_tx);
        let payload =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        if tx.send(payload).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err(format!(
                "MCP \"{}\" process is not running",
                self.config.name
            ));
        }
        let timeout = Duration::from_secs(self.config.timeout_sec.max(5));
        match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(format!("MCP \"{}\" closed unexpectedly", self.config.name)),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(format!(
                    "MCP \"{}\" timed out calling {method}",
                    self.config.name
                ))
            }
        }
    }

    async fn call_tool(&mut self, tool_name: &str, args: Value) -> Result<Value, String> {
        self.ensure_connected().await?;
        self.rpc("tools/call", json!({ "name": tool_name, "arguments": args }))
            .await
    }

    fn close(&mut self) {
        self.connected = false;
        self.stdin_tx = None;
        let mut map = self.pending.lock().unwrap();
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(format!("MCP \"{}\" closed", self.config.name)));
        }
        if let Some(mut ch) = self.child.take() {
            let _ = ch.start_kill();
        }
    }
}

// ==========================================
// 2. HTTP / OAuth External MCP Client
// ==========================================

struct HttpMcpClient {
    config: ExternalMcpConfig,
    latch_home: PathBuf,
    session_id: Option<String>,
    next_id: u64,
    tools: Vec<ExternalToolDef>,
    connected: bool,
    last_error: Option<String>,
}

impl HttpMcpClient {
    fn new(config: ExternalMcpConfig, latch_home: PathBuf) -> Self {
        Self {
            config,
            latch_home,
            session_id: None,
            next_id: 1,
            tools: Vec::new(),
            connected: false,
            last_error: None,
        }
    }

    async fn ensure_connected(&mut self) -> Result<(), String> {
        if self.connected {
            return Ok(());
        }
        if self.config.url.is_empty() {
            return Err(format!("MCP \"{}\" has no URL configured", self.config.name));
        }
        self.session_id = None;
        let res = async {
            self.rpc(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "Latch-MCP-Hub", "version": "0.1.4" }
                }),
                true,
            )
            .await?;
            self.notify("notifications/initialized", json!({})).await;
            let listed = self.rpc("tools/list", json!({}), true).await?;
            self.tools = parse_tools_array(listed.get("tools"));
            self.connected = true;
            self.last_error = None;
            Ok::<(), String>(())
        }
        .await;
        if let Err(e) = res {
            self.last_error = Some(e.clone());
            self.connected = false;
            return Err(e);
        }
        Ok(())
    }

    async fn build_headers(&self, force_refresh: bool) -> Result<BTreeMap<String, String>, String> {
        let mut h = self.config.headers.clone();
        h.entry("Accept".to_string())
            .or_insert_with(|| "application/json, text/event-stream".to_string());
        if self.config.auth_type == "oauth" {
            let token = get_valid_oauth_access_token(
                &self.config.url,
                Some(&self.latch_home),
                force_refresh,
            )
            .await?;
            h.insert("Authorization".to_string(), format!("Bearer {token}"));
        } else if self.config.auth_type == "header" && !self.config.api_key.is_empty() {
            let hdr = sanitize_header_name(&self.config.api_key_header, "X-API-Key");
            h.insert(hdr, self.config.api_key.clone());
        } else if self.config.auth_type != "none" && !self.config.api_key.is_empty() {
            h.insert(
                "Authorization".to_string(),
                format!("Bearer {}", self.config.api_key),
            );
        }
        if let Some(ref sid) = self.session_id {
            h.insert("Mcp-Session-Id".to_string(), sid.clone());
        }
        Ok(h)
    }

    async fn notify(&self, method: &str, params: Value) {
        if let Ok(headers) = self.build_headers(false).await {
            let body = json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string();
            let _ = http_json_request(
                &self.config.url,
                reqwest::Method::POST,
                &headers,
                Some(body),
                10_000,
            )
            .await;
        }
    }

    async fn rpc(
        &mut self,
        method: &str,
        params: Value,
        allow_auth_retry: bool,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let body =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        let timeout_ms = self.config.timeout_sec.max(5) * 1000;
        let headers = self.build_headers(false).await?;
        let (mut status, mut resp_headers, mut raw) = http_json_request(
            &self.config.url,
            reqwest::Method::POST,
            &headers,
            Some(body.clone()),
            timeout_ms,
        )
        .await?;

        if status == 401 && self.config.auth_type == "oauth" && allow_auth_retry {
            let refreshed_headers = self.build_headers(true).await?;
            let retry = http_json_request(
                &self.config.url,
                reqwest::Method::POST,
                &refreshed_headers,
                Some(body),
                timeout_ms,
            )
            .await?;
            status = retry.0;
            resp_headers = retry.1;
            raw = retry.2;
        }

        if let Some(sid) = resp_headers.get("mcp-session-id") {
            self.session_id = Some(sid.clone());
        }
        if status == 401 {
            let hint = if self.config.auth_type == "oauth" {
                "OAuth authorization required or expired. Open External MCPs in Latch and click \"Authorize (OAuth)\"."
            } else {
                "Unauthorized (HTTP 401). Check the API key or switch Auth Mode to OAuth 2.0 (Browser Sign-In)."
            };
            return Err(format!("{hint} ({})", self.config.url));
        }
        if status >= 400 {
            let preview: String = raw.chars().take(300).collect();
            return Err(format!("HTTP {status} from {}: {preview}", self.config.url));
        }
        let ct = resp_headers
            .get("content-type")
            .map(String::as_str)
            .unwrap_or("");
        let parsed = parse_json_or_sse(&raw, ct)?
            .ok_or_else(|| format!("Empty response from {}", self.config.url))?;
        if let Some(err) = parsed.get("error") {
            let msg = err
                .get("message")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| err.to_string());
            return Err(msg);
        }
        Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn call_tool(&mut self, tool_name: &str, args: Value) -> Result<Value, String> {
        self.ensure_connected().await?;
        match self
            .rpc(
                "tools/call",
                json!({ "name": tool_name, "arguments": args }),
                true,
            )
            .await
        {
            Ok(v) => Ok(v),
            Err(e) => {
                let lower = e.to_ascii_lowercase();
                if lower.contains("session") || lower.contains("404") || lower.contains("400") {
                    self.connected = false;
                    self.ensure_connected().await?;
                    return self
                        .rpc(
                            "tools/call",
                            json!({ "name": tool_name, "arguments": args }),
                            true,
                        )
                        .await;
                }
                Err(e)
            }
        }
    }

    fn close(&mut self) {
        self.connected = false;
        self.session_id = None;
    }
}

// ==========================================
// 3. OpenAI-Compatible Local LLM Client
// ==========================================

struct OpenAiHttpClient {
    config: ExternalMcpConfig,
    tools: Vec<ExternalToolDef>,
    models: Vec<String>,
    connected: bool,
    last_error: Option<String>,
}

impl OpenAiHttpClient {
    fn new(config: ExternalMcpConfig) -> Self {
        let url_label = if config.url.is_empty() {
            "configured URL"
        } else {
            config.url.as_str()
        };
        let tools = vec![
            ExternalToolDef {
                name: "ask".to_string(),
                description: format!(
                    "Send a prompt or task to the local LLM server ({} at {url_label}). Useful for offloading long context, private data, or local inference.",
                    config.name
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "prompt": { "type": "string", "description": "User prompt or instruction for the local model" },
                        "system": { "type": "string", "description": "Optional system prompt override" },
                        "model": { "type": "string", "description": "Optional model ID override (uses configured/loaded model by default)" },
                        "temperature": { "type": "number", "description": "Sampling temperature (default 0.3)" },
                        "max_tokens": { "type": "number", "description": "Optional max tokens to generate" }
                    },
                    "required": ["prompt"]
                }),
            },
            ExternalToolDef {
                name: "models".to_string(),
                description: format!("List models currently loaded/available on {}.", config.name),
                input_schema: json!({ "type": "object", "properties": {} }),
            },
        ];
        Self {
            config,
            tools,
            models: Vec::new(),
            connected: false,
            last_error: None,
        }
    }

    fn base_url(&self) -> Result<String, String> {
        let base = normalize_openai_base_url(&self.config.url);
        if base.is_empty() {
            return Err(format!("Local LLM \"{}\" has no URL configured", self.config.name));
        }
        Ok(base)
    }

    fn headers(&self) -> BTreeMap<String, String> {
        let mut h = self.config.headers.clone();
        if !self.config.api_key.is_empty()
            && !h.keys().any(|k| k.eq_ignore_ascii_case("authorization"))
        {
            h.insert(
                "Authorization".to_string(),
                format!("Bearer {}", self.config.api_key),
            );
        }
        h
    }

    async fn fetch_models(&mut self) -> Result<Vec<String>, String> {
        let base = self.base_url()?;
        let (status, _, raw) = http_json_request(
            &format!("{base}/models"),
            reqwest::Method::GET,
            &self.headers(),
            None,
            10_000,
        )
        .await?;
        if status >= 400 {
            let preview: String = raw.chars().take(200).collect();
            let err = format!("HTTP {status}: {preview}");
            self.last_error = Some(err.clone());
            return Err(err);
        }
        let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let list: Vec<String> = if let Some(arr) = parsed.get("data").and_then(|v| v.as_array()) {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(String::from))
                .collect()
        } else if let Some(arr) = parsed.get("models").and_then(|v| v.as_array()) {
            arr.iter()
                .filter_map(|m| {
                    m.get("name")
                        .or_else(|| m.get("id"))
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .collect()
        } else {
            Vec::new()
        };
        self.models = list.clone();
        self.connected = true;
        self.last_error = None;
        Ok(list)
    }

    async fn ensure_connected(&mut self) -> Result<(), String> {
        if self.connected {
            return Ok(());
        }
        self.fetch_models().await.map(|_| ())
    }

    async fn call_tool(&mut self, tool_name: &str, args: Value) -> Result<Value, String> {
        if tool_name == "models" {
            let models = self.fetch_models().await?;
            let base = self.base_url()?;
            let text = if models.is_empty() {
                format!("Connected to {base}, but /models returned an empty list.")
            } else {
                format!("Available models at {base}:\n- {}", models.join("\n- "))
            };
            return Ok(json!({ "content": [{ "type": "text", "text": text }] }));
        }
        if tool_name != "ask" {
            return Err(format!(
                "Unknown tool \"{tool_name}\" on local LLM connector \"{}\"",
                self.config.name
            ));
        }
        let prompt = args
            .get("prompt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "prompt is required".to_string())?;
        let base = self.base_url()?;
        let mut model = args
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(if self.config.model.is_empty() {
                None
            } else {
                Some(self.config.model.as_str())
            })
            .unwrap_or("")
            .to_string();
        if model.is_empty() {
            if self.models.is_empty() {
                let _ = self.fetch_models().await;
            }
            model = self
                .models
                .first()
                .cloned()
                .unwrap_or_else(|| "default".to_string());
        }
        let mut messages = Vec::new();
        let sys = args
            .get("system")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(if self.config.system_prompt.is_empty() {
                None
            } else {
                Some(self.config.system_prompt.as_str())
            });
        if let Some(s) = sys {
            messages.push(json!({ "role": "system", "content": s }));
        }
        messages.push(json!({ "role": "user", "content": prompt }));
        let temperature = args
            .get("temperature")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.3);
        let mut body = json!({
            "model": model,
            "messages": messages,
            "temperature": temperature,
            "stream": false
        });
        if let Some(mt) = args.get("max_tokens").and_then(|v| v.as_u64()).filter(|&n| n > 0) {
            body["max_tokens"] = json!(mt);
        }
        let (status, _, raw) = http_json_request(
            &format!("{base}/chat/completions"),
            reqwest::Method::POST,
            &self.headers(),
            Some(body.to_string()),
            self.config.timeout_sec.max(5) * 1000,
        )
        .await?;
        if status >= 400 {
            let preview: String = raw.chars().take(400).collect();
            return Err(format!("Local LLM HTTP {status}: {preview}"));
        }
        let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let reply = parsed
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| {
                c.get("message")
                    .and_then(|m| m.get("content"))
                    .or_else(|| c.get("text"))
                    .and_then(|v| v.as_str())
            })
            .map(String::from)
            .unwrap_or_else(|| parsed.to_string());
        self.connected = true;
        self.last_error = None;
        Ok(json!({ "content": [{ "type": "text", "text": reply }] }))
    }

    fn close(&mut self) {
        self.connected = false;
    }
}

// ==========================================
// 4. Unified McpHub
// ==========================================

#[allow(clippy::large_enum_variant)]
enum ExternalClient {
    Stdio(StdioMcpClient),
    Http(HttpMcpClient),
    OpenAi(OpenAiHttpClient),
}

impl ExternalClient {
    async fn ensure_connected(&mut self) -> Result<(), String> {
        match self {
            Self::Stdio(c) => c.ensure_connected().await,
            Self::Http(c) => c.ensure_connected().await,
            Self::OpenAi(c) => c.ensure_connected().await,
        }
    }

    async fn call_tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        match self {
            Self::Stdio(c) => c.call_tool(name, args).await,
            Self::Http(c) => c.call_tool(name, args).await,
            Self::OpenAi(c) => c.call_tool(name, args).await,
        }
    }

    fn is_connected(&self) -> bool {
        match self {
            Self::Stdio(c) => c.connected,
            Self::Http(c) => c.connected,
            Self::OpenAi(c) => c.connected,
        }
    }

    fn last_error(&self) -> Option<&str> {
        match self {
            Self::Stdio(c) => c.last_error.as_deref(),
            Self::Http(c) => c.last_error.as_deref(),
            Self::OpenAi(c) => c.last_error.as_deref(),
        }
    }

    fn tools(&self) -> &[ExternalToolDef] {
        match self {
            Self::Stdio(c) => &c.tools,
            Self::Http(c) => &c.tools,
            Self::OpenAi(c) => &c.tools,
        }
    }

    fn models(&self) -> Option<&[String]> {
        match self {
            Self::OpenAi(c) => Some(&c.models),
            _ => None,
        }
    }

    fn close(&mut self) {
        match self {
            Self::Stdio(c) => c.close(),
            Self::Http(c) => c.close(),
            Self::OpenAi(c) => c.close(),
        }
    }
}

struct HubEntry {
    config: ExternalMcpConfig,
    client: ExternalClient,
}

struct McpHubInner {
    latch_home: PathBuf,
    entries: BTreeMap<String, HubEntry>,
    direct_map: HashMap<String, (String, String)>,
}

#[derive(Clone)]
pub struct McpHubHandle {
    inner: Arc<AsyncMutex<McpHubInner>>,
    summary_cache: Arc<StdMutex<String>>,
    direct_names_cache: Arc<StdMutex<HashSet<String>>>,
}

impl McpHubHandle {
    pub fn new(latch_home: PathBuf) -> Self {
        Self {
            inner: Arc::new(AsyncMutex::new(McpHubInner {
                latch_home,
                entries: BTreeMap::new(),
                direct_map: HashMap::new(),
            })),
            summary_cache: Arc::new(StdMutex::new(String::new())),
            direct_names_cache: Arc::new(StdMutex::new(HashSet::new())),
        }
    }

    fn refresh_caches(&self, inner: &McpHubInner) {
        let summary = if inner.entries.is_empty() {
            String::new()
        } else {
            let items: Vec<String> = inner
                .entries
                .iter()
                .map(|(id, e)| {
                    let count = e.client.tools().len();
                    let extra = if count > 0 {
                        format!(", {count} tools")
                    } else {
                        String::new()
                    };
                    format!(
                        "{} ({id}, {}, {}{extra})",
                        e.config.name, e.config.transport, e.config.mode
                    )
                })
                .collect();
            format!("Connected external MCPs / local LLMs: {}.", items.join("; "))
        };
        *self.summary_cache.lock().unwrap() = summary;
        *self.direct_names_cache.lock().unwrap() = inner.direct_map.keys().cloned().collect();
    }

    pub fn summary_text(&self) -> String {
        self.summary_cache.lock().unwrap().clone()
    }

    pub fn has_tool_cached(&self, name: &str) -> bool {
        name == "mcp_list_external_tools"
            || name == "mcp_call_external_tool"
            || self.direct_names_cache.lock().unwrap().contains(name)
    }

    pub async fn configure(&self, raw_list: &Value) {
        let configs = sanitize_external_mcps(raw_list);
        let next_ids: HashSet<String> = configs
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.id.clone())
            .collect();
        let mut inner = self.inner.lock().await;
        let to_remove: Vec<String> = inner
            .entries
            .keys()
            .filter(|id| !next_ids.contains(*id))
            .cloned()
            .collect();
        for id in to_remove {
            if let Some(mut e) = inner.entries.remove(&id) {
                e.client.close();
            }
        }
        let home = inner.latch_home.clone();
        for cfg in configs {
            if !cfg.enabled {
                continue;
            }
            if let Some(prev) = inner.entries.get(&cfg.id) {
                if prev.config == cfg {
                    continue;
                }
            }
            if let Some(mut prev) = inner.entries.remove(&cfg.id) {
                prev.client.close();
            }
            let client = match cfg.transport.as_str() {
                "openai-http" => ExternalClient::OpenAi(OpenAiHttpClient::new(cfg.clone())),
                "http" => ExternalClient::Http(HttpMcpClient::new(cfg.clone(), home.clone())),
                _ => ExternalClient::Stdio(StdioMcpClient::new(cfg.clone())),
            };
            inner
                .entries
                .insert(cfg.id.clone(), HubEntry { config: cfg, client });
        }
        self.refresh_caches(&inner);
    }

    #[allow(dead_code)]
    pub async fn warmup(&self) {
        let mut inner = self.inner.lock().await;
        for (id, entry) in inner.entries.iter_mut() {
            // Proxy-mode servers stay dormant (0 RAM) until explicitly inspected or invoked.
            if entry.config.mode == "proxy" {
                continue;
            }
            if let Err(e) = entry.client.ensure_connected().await {
                eprintln!("[MCP-Hub] Failed to connect \"{id}\": {e}");
            }
        }
        self.refresh_caches(&inner);
    }

    pub async fn get_dynamic_tools(&self) -> Vec<Value> {
        let mut inner = self.inner.lock().await;
        inner.direct_map.clear();
        let mut direct_tools = Vec::new();
        let mut direct_mappings: Vec<(String, String, String)> = Vec::new();
        let mut has_any = false;
        let mut has_proxy = false;

        for (id, entry) in inner.entries.iter_mut() {
            has_any = true;
            if entry.config.mode == "proxy" {
                has_proxy = true;
                continue;
            }
            if !entry.client.is_connected() {
                if let Err(e) = entry.client.ensure_connected().await {
                    eprintln!("[MCP-Hub] Skipping \"{id}\" during tools/list: {e}");
                    continue;
                }
            }
            for t in entry.client.tools() {
                let exposed = format!("{id}__{}", sanitize_tool_name(&t.name));
                direct_mappings.push((exposed.clone(), id.clone(), t.name.clone()));
                direct_tools.push(json!({
                    "name": exposed,
                    "description": format!("[{}] {}", entry.config.name, if t.description.is_empty() { &t.name } else { &t.description }),
                    "inputSchema": if t.input_schema.is_object() { t.input_schema.clone() } else { json!({ "type": "object", "properties": {} }) }
                }));
            }
        }
        for (exposed, sid, tname) in direct_mappings {
            inner.direct_map.insert(exposed, (sid, tname));
        }
        self.refresh_caches(&inner);

        if has_proxy || has_any {
            direct_tools.push(json!({
                "name": "mcp_list_external_tools",
                "description": "List all external MCP servers (local or remote HTTP/OAuth, e.g. Tripo Studio, Blender MCP) and LLM endpoints connected to Latch along with their tools.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "server_id": { "type": "string", "description": "Optional external server ID to inspect" }
                    }
                }
            }));
        }
        if has_proxy {
            direct_tools.push(json!({
                "name": "mcp_call_external_tool",
                "description": "Invoke a tool on an external MCP server (local or remote HTTP/OAuth) configured in proxy mode.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "server_id": { "type": "string", "description": "External server ID from mcp_list_external_tools" },
                        "tool_name": { "type": "string", "description": "Original tool name on that server" },
                        "arguments": { "type": "object", "description": "JSON arguments for the tool" }
                    },
                    "required": ["server_id", "tool_name"]
                }
            }));
        }
        direct_tools
    }

    fn format_result(result: Value) -> Result<ToolOutput, String> {
        if let Some(content) = result.get("content").and_then(|v| v.as_array()) {
            if result.get("isError").and_then(|v| v.as_bool()).unwrap_or(false) {
                let text = content
                    .iter()
                    .map(|c| {
                        c.get("text")
                            .and_then(|v| v.as_str())
                            .map(String::from)
                            .unwrap_or_else(|| c.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(if text.is_empty() {
                    "External MCP tool returned an error".to_string()
                } else {
                    text
                });
            }
            return Ok(ToolOutput::Blocks(content.clone()));
        }
        match result {
            Value::String(s) => Ok(ToolOutput::Text(s)),
            other => Ok(ToolOutput::Text(other.to_string())),
        }
    }

    pub async fn call_tool(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        if name == "mcp_list_external_tools" {
            let filter_id = args
                .get("server_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut inner = self.inner.lock().await;
            let mut summary = Vec::new();
            for (id, entry) in inner.entries.iter_mut() {
                if let Some(fid) = filter_id {
                    if id != fid {
                        continue;
                    }
                }
                if !entry.client.is_connected() {
                    let _ = entry.client.ensure_connected().await;
                }
                let tools: Vec<Value> = entry
                    .client
                    .tools()
                    .iter()
                    .map(|t| {
                        let mut obj = json!({
                            "name": t.name,
                            "description": t.description,
                            "inputSchema": t.input_schema,
                        });
                        if entry.config.mode == "direct" {
                            obj["directName"] = json!(format!("{id}__{}", sanitize_tool_name(&t.name)));
                        }
                        obj
                    })
                    .collect();
                let mut item = json!({
                    "id": id,
                    "name": entry.config.name,
                    "transport": entry.config.transport,
                    "mode": entry.config.mode,
                    "connected": entry.client.is_connected(),
                    "error": entry.client.last_error(),
                    "tools": tools,
                });
                if !entry.config.url.is_empty() {
                    item["url"] = json!(entry.config.url);
                }
                if let Some(m) = entry.client.models() {
                    item["models"] = json!(m);
                }
                summary.push(item);
            }
            self.refresh_caches(&inner);
            return Ok(ToolOutput::Text(
                serde_json::to_string_pretty(&summary).unwrap_or_default(),
            ));
        }

        if name == "mcp_call_external_tool" {
            let server_id = args
                .get("server_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            let tool_name = args
                .get("tool_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            let tool_args = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let mut inner = self.inner.lock().await;
            let entry = inner
                .entries
                .get_mut(server_id)
                .ok_or_else(|| format!("Unknown external MCP server: {server_id}"))?;
            let res = entry.client.call_tool(tool_name, tool_args).await?;
            return Self::format_result(res);
        }

        // Direct tool call
        let maybe_mapping = {
            let inner = self.inner.lock().await;
            inner.direct_map.get(name).cloned()
        };
        let (server_id, tool_name) = match maybe_mapping {
            Some(pair) => pair,
            None => {
                let _ = self.get_dynamic_tools().await;
                let inner = self.inner.lock().await;
                inner
                    .direct_map
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("Unknown external tool: {name}"))?
            }
        };
        let mut inner = self.inner.lock().await;
        let entry = inner
            .entries
            .get_mut(&server_id)
            .ok_or_else(|| format!("External MCP \"{server_id}\" is not active"))?;
        let res = entry.client.call_tool(&tool_name, args.clone()).await?;
        Self::format_result(res)
    }

    pub async fn reset_auth_for_url(&self, url: &str) {
        let target = if url.trim().is_empty() {
            String::new()
        } else {
            normalize_resource_url(url)
        };
        let mut inner = self.inner.lock().await;
        for entry in inner.entries.values_mut() {
            if entry.config.transport != "http" {
                continue;
            }
            if target.is_empty() || normalize_resource_url(&entry.config.url) == target {
                entry.client.close();
            }
        }
    }

    pub async fn close_all(&self) {
        let mut inner = self.inner.lock().await;
        for entry in inner.entries.values_mut() {
            entry.client.close();
        }
        inner.entries.clear();
        inner.direct_map.clear();
        self.refresh_caches(&inner);
    }
}

pub async fn test_external_mcp_config(raw_config: &Value, latch_home: &Path) -> Value {
    let mut patched = raw_config.clone();
    if let Some(obj) = patched.as_object_mut() {
        obj.insert("enabled".to_string(), json!(true));
    }
    let list = sanitize_external_mcps(&Value::Array(vec![patched]));
    let Some(mut cfg) = list.into_iter().next() else {
        return json!({ "ok": false, "error": "Invalid configuration" });
    };
    cfg.timeout_sec = cfg.timeout_sec.min(20);
    let mut client = match cfg.transport.as_str() {
        "openai-http" => ExternalClient::OpenAi(OpenAiHttpClient::new(cfg.clone())),
        "http" => ExternalClient::Http(HttpMcpClient::new(cfg.clone(), latch_home.to_path_buf())),
        _ => ExternalClient::Stdio(StdioMcpClient::new(cfg.clone())),
    };
    let oauth_status = if cfg.auth_type == "oauth" {
        serde_json::to_value(get_oauth_status(&cfg.url, Some(latch_home))).ok()
    } else {
        None
    };
    let out = match client.ensure_connected().await {
        Ok(()) => {
            let tools: Vec<Value> = client
                .tools()
                .iter()
                .map(|t| json!({ "name": t.name, "description": t.description }))
                .collect();
            let models: Vec<String> = client.models().map(|m| m.to_vec()).unwrap_or_default();
            json!({
                "ok": true,
                "id": cfg.id,
                "name": cfg.name,
                "transport": cfg.transport,
                "authType": cfg.auth_type,
                "oauthStatus": oauth_status,
                "tools": tools,
                "models": models,
            })
        }
        Err(err) => json!({
            "ok": false,
            "error": err,
            "oauthStatus": oauth_status,
        }),
    };
    client.close();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::sha256_bytes;
    use crate::mcp_oauth::{authorize_oauth_mcp, base64_url, delete_oauth_record};
    use crate::sandbox::unix_ms;
    use axum::body::Body;
    use axum::http::{HeaderMap, Request, Response, StatusCode};
    use axum::Router;
    use tokio::net::TcpListener;

    #[test]
    fn normalizes_openai_urls_and_sanitizes_headers_env() {
        assert_eq!(
            normalize_openai_base_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_openai_base_url("http://127.0.0.1:8080/v1/"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_openai_base_url("127.0.0.1:8000/v1/chat/completions"),
            "http://127.0.0.1:8000/v1"
        );

        let sanitized = sanitize_external_mcps(&json!([{
            "id": "ctx7",
            "name": "Context7",
            "transport": "http",
            "mode": "proxy",
            "authType": "header",
            "apiKeyHeader": "X-API-Key",
            "apiKey": "secret-key-42",
            "headers": "# comment\nX-Tenant: team-alpha\nHost: evil.example\nX-Custom-Val: a:b:c",
            "env": "COMFYUI_URL=http://127.0.0.1:8000\nLATCH_TOKEN=should-be-blocked\nMY_API_KEY=abc=123"
        }]));
        let c = &sanitized[0];
        assert_eq!(c.auth_type, "header");
        assert_eq!(c.api_key_header, "X-API-Key");
        assert_eq!(c.headers.get("X-Tenant").map(String::as_str), Some("team-alpha"));
        assert_eq!(c.headers.get("X-Custom-Val").map(String::as_str), Some("a:b:c"));
        assert!(!c.headers.contains_key("Host"));
        assert_eq!(c.env.get("MY_API_KEY").map(String::as_str), Some("abc=123"));
        assert!(!c.env.contains_key("LATCH_TOKEN"));
    }

    #[tokio::test]
    async fn hub_openai_direct_and_http_proxy_and_custom_headers() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let app = Router::new().fallback(|req: Request<Body>| async move {
            let path = req.uri().path().to_string();
            let headers: HeaderMap = req.headers().clone();
            let body_bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .unwrap_or_default();
            let body_str = String::from_utf8_lossy(&body_bytes).into_owned();
            if path == "/v1/models" {
                return Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "application/json")
                    .body(Body::from(json!({ "data": [{ "id": "qwen-local-7b" }] }).to_string()))
                    .unwrap();
            }
            if path == "/v1/chat/completions" {
                let body: Value = serde_json::from_str(&body_str).unwrap();
                let prompt = body["messages"].as_array().unwrap().last().unwrap()["content"]
                    .as_str()
                    .unwrap();
                let model = body["model"].as_str().unwrap();
                return Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "application/json")
                    .body(Body::from(
                        json!({ "choices": [{ "message": { "content": format!("Echo({model}): {prompt}") } }] })
                            .to_string(),
                    ))
                    .unwrap();
            }
            if path == "/mcp-hdr" {
                let api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("");
                let tenant = headers.get("x-tenant").and_then(|v| v.to_str().ok()).unwrap_or("");
                if api_key != "secret-key-42" || tenant != "team-alpha" {
                    return Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Body::from(r#"{"error":"missing header auth"}"#))
                        .unwrap();
                }
                let msg: Value = serde_json::from_str(&body_str).unwrap();
                let method = msg["method"].as_str().unwrap_or("");
                let id = msg["id"].clone();
                let result = match method {
                    "initialize" => json!({ "protocolVersion": "2024-11-05" }),
                    "tools/list" => json!({ "tools": [{ "name": "lookup", "description": "Lookup", "inputSchema": { "type": "object" } }] }),
                    "tools/call" => {
                        let cv = headers.get("x-custom-val").and_then(|v| v.to_str().ok()).unwrap_or("");
                        json!({ "content": [{ "type": "text", "text": format!("hdr:{api_key}:{cv}") }] })
                    }
                    _ => json!({}),
                };
                return Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "application/json")
                    .header("Mcp-Session-Id", "sess-hdr-1")
                    .body(Body::from(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()))
                    .unwrap();
            }
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::empty())
                .unwrap()
        });
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = std::env::temp_dir().join(format!("vb-hub-test-{}", unix_ms()));
        let hub = McpHubHandle::new(tmp.clone());

        let test_res = test_external_mcp_config(
            &json!({
                "id": "strata",
                "name": "Strata Engine",
                "transport": "openai-http",
                "url": format!("http://127.0.0.1:{port}")
            }),
            &tmp,
        )
        .await;
        assert_eq!(test_res["ok"], true);
        assert_eq!(test_res["models"], json!(["qwen-local-7b"]));

        hub.configure(&json!([
            {
                "id": "strata",
                "name": "Strata Engine",
                "transport": "openai-http",
                "mode": "direct",
                "url": format!("http://127.0.0.1:{port}/v1")
            },
            {
                "id": "ctx7",
                "name": "Context7",
                "transport": "http",
                "mode": "proxy",
                "authType": "header",
                "apiKeyHeader": "X-API-Key",
                "apiKey": "secret-key-42",
                "headers": "X-Tenant: team-alpha\nX-Custom-Val: a:b:c",
                "url": format!("http://127.0.0.1:{port}/mcp-hdr")
            }
        ]))
        .await;

        let tools = hub.get_dynamic_tools().await;
        assert!(tools.iter().any(|t| t["name"] == "strata__ask"));
        assert!(tools.iter().any(|t| t["name"] == "mcp_list_external_tools"));
        assert!(tools.iter().any(|t| t["name"] == "mcp_call_external_tool"));
        assert!(!tools.iter().any(|t| t["name"] == "ctx7__lookup"));

        match hub
            .call_tool("strata__ask", &json!({ "prompt": "hello local model" }))
            .await
            .unwrap()
        {
            ToolOutput::Blocks(b) => assert_eq!(b[0]["text"], "Echo(qwen-local-7b): hello local model"),
            _ => panic!("expected blocks"),
        }

        match hub
            .call_tool(
                "mcp_call_external_tool",
                &json!({ "server_id": "ctx7", "tool_name": "lookup", "arguments": {} }),
            )
            .await
            .unwrap()
        {
            ToolOutput::Blocks(b) => assert_eq!(b[0]["text"], "hdr:secret-key-42:a:b:c"),
            _ => panic!("expected blocks"),
        }

        hub.close_all().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn oauth_pkce_discovery_registration_and_401_auto_refresh() {
        let tmp = std::env::temp_dir().join(format!("vb-oauth-test-{}", unix_ms()));
        std::fs::create_dir_all(&tmp).unwrap();

        #[derive(Default)]
        struct MockOAuth {
            client_id: String,
            challenge: String,
            access_token: String,
            refresh_count: u32,
        }
        let mock = Arc::new(StdMutex::new(MockOAuth {
            access_token: "tok-initial-1".to_string(),
            ..MockOAuth::default()
        }));

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let mcp_url = format!("{base}/mcp");

        let mock_srv = mock.clone();
        let base_srv = base.clone();
        let app = Router::new().fallback(move |req: Request<Body>| {
            let mock = mock_srv.clone();
            let base = base_srv.clone();
            async move {
                let path = req.uri().path().to_string();
                let headers = req.headers().clone();
                let body_bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                    .await
                    .unwrap_or_default();
                let raw = String::from_utf8_lossy(&body_bytes).into_owned();

                if path == "/.well-known/oauth-protected-resource/mcp" {
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "application/json")
                        .body(Body::from(
                            json!({
                                "authorization_servers": [base],
                                "resource": format!("{base}/mcp"),
                                "scopes_supported": ["asset:read", "offline_access"]
                            })
                            .to_string(),
                        ))
                        .unwrap();
                }
                if path == "/.well-known/oauth-authorization-server" {
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "application/json")
                        .body(Body::from(
                            json!({
                                "issuer": base,
                                "authorization_endpoint": format!("{base}/oauth2/auth"),
                                "token_endpoint": format!("{base}/oauth2/token"),
                                "registration_endpoint": format!("{base}/oauth2/register"),
                                "code_challenge_methods_supported": ["S256"]
                            })
                            .to_string(),
                        ))
                        .unwrap();
                }
                if path == "/oauth2/register" {
                    mock.lock().unwrap().client_id = "dyn-client-123".to_string();
                    return Response::builder()
                        .status(StatusCode::CREATED)
                        .header("Content-Type", "application/json")
                        .body(Body::from(json!({ "client_id": "dyn-client-123" }).to_string()))
                        .unwrap();
                }
                if path == "/oauth2/token" {
                    let params: HashMap<String, String> = url::form_urlencoded::parse(raw.as_bytes())
                        .into_owned()
                        .collect();
                    let grant = params.get("grant_type").map(String::as_str).unwrap_or("");
                    let mut m = mock.lock().unwrap();
                    assert_eq!(params.get("client_id").map(String::as_str), Some(m.client_id.as_str()));
                    if grant == "authorization_code" {
                        let verifier = params.get("code_verifier").unwrap();
                        let expected = base64_url(&sha256_bytes(verifier.as_bytes()));
                        assert_eq!(expected, m.challenge);
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header("Content-Type", "application/json")
                            .body(Body::from(
                                json!({
                                    "access_token": m.access_token,
                                    "refresh_token": "ref-token-abc",
                                    "token_type": "Bearer",
                                    "expires_in": 3600,
                                    "scope": "asset:read offline_access"
                                })
                                .to_string(),
                            ))
                            .unwrap();
                    }
                    if grant == "refresh_token" {
                        assert_eq!(params.get("refresh_token").map(String::as_str), Some("ref-token-abc"));
                        m.refresh_count += 1;
                        m.access_token = format!("tok-refreshed-{}", m.refresh_count);
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header("Content-Type", "application/json")
                            .body(Body::from(
                                json!({
                                    "access_token": m.access_token,
                                    "refresh_token": "ref-token-abc",
                                    "token_type": "Bearer",
                                    "expires_in": 3600
                                })
                                .to_string(),
                            ))
                            .unwrap();
                    }
                }
                if path == "/mcp" {
                    let expected_auth = format!("Bearer {}", mock.lock().unwrap().access_token);
                    let got_auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if got_auth != expected_auth {
                        return Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .header(
                                "WWW-Authenticate",
                                format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\""),
                            )
                            .body(Body::from(r#"{"error":"unauthorized"}"#))
                            .unwrap();
                    }
                    let msg: Value = serde_json::from_str(&raw).unwrap();
                    let id = msg["id"].clone();
                    let cur_tok = mock.lock().unwrap().access_token.clone();
                    let result = match msg["method"].as_str().unwrap_or("") {
                        "initialize" => json!({ "protocolVersion": "2024-11-05" }),
                        "tools/list" => json!({ "tools": [{ "name": "list_models", "description": "List", "inputSchema": { "type": "object" } }] }),
                        "tools/call" => json!({ "content": [{ "type": "text", "text": format!("ok:list_models:{cur_tok}") }] }),
                        _ => json!({}),
                    };
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "application/json")
                        .body(Body::from(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()))
                        .unwrap();
                }
                Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap()
            }
        });
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mock_cb = mock.clone();
        let auth_res = authorize_oauth_mcp(
            &mcp_url,
            "",
            "",
            "",
            Some(&tmp),
            10_000,
            move |auth_url_str| async move {
                let u = url::Url::parse(&auth_url_str).unwrap();
                let qp: HashMap<String, String> = u.query_pairs().into_owned().collect();
                assert_eq!(qp.get("response_type").map(String::as_str), Some("code"));
                assert_eq!(qp.get("code_challenge_method").map(String::as_str), Some("S256"));
                mock_cb.lock().unwrap().challenge = qp.get("code_challenge").cloned().unwrap();
                let mut redir = url::Url::parse(qp.get("redirect_uri").unwrap()).unwrap();
                redir
                    .query_pairs_mut()
                    .append_pair("code", "auth-code-999")
                    .append_pair("state", qp.get("state").unwrap());
                let resp = reqwest::get(redir.as_str()).await.unwrap();
                assert!(resp.status().is_success());
                Ok(())
            },
        )
        .await
        .unwrap();
        assert!(auth_res.ok);
        assert!(auth_res.has_refresh_token);
        assert!(get_oauth_status(&mcp_url, Some(&tmp)).authorized);

        let hub = McpHubHandle::new(tmp.clone());
        hub.configure(&json!([{
            "id": "tripo",
            "name": "Tripo Studio",
            "transport": "http",
            "mode": "proxy",
            "authType": "oauth",
            "url": mcp_url
        }]))
        .await;

        match hub
            .call_tool(
                "mcp_call_external_tool",
                &json!({ "server_id": "tripo", "tool_name": "list_models", "arguments": {} }),
            )
            .await
            .unwrap()
        {
            ToolOutput::Blocks(b) => assert_eq!(b[0]["text"], "ok:list_models:tok-initial-1"),
            _ => panic!("expected blocks"),
        }

        // Rotate token on server -> 401 triggers automatic refresh
        mock.lock().unwrap().access_token = "server-rotated-old-token".to_string();
        match hub
            .call_tool(
                "mcp_call_external_tool",
                &json!({ "server_id": "tripo", "tool_name": "list_models", "arguments": {} }),
            )
            .await
            .unwrap()
        {
            ToolOutput::Blocks(b) => assert_eq!(b[0]["text"], "ok:list_models:tok-refreshed-1"),
            _ => panic!("expected blocks"),
        }
        assert_eq!(mock.lock().unwrap().refresh_count, 1);
        assert!(delete_oauth_record(&mcp_url, Some(&tmp)));
        assert!(!get_oauth_status(&mcp_url, Some(&tmp)).authorized);

        hub.close_all().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn stdio_mcp_client_passes_custom_env_and_scrubs_latch_token() {
        let tmp = std::env::temp_dir().join(format!("vb-stdio-ext-{}", unix_ms()));
        std::fs::create_dir_all(&tmp).unwrap();
        let script = tmp.join("mock_stdio_mcp.js");
        std::fs::write(
            &script,
            r#"
const readline = require('readline');
const rl = readline.createInterface({ input: process.stdin, terminal: false });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05' } }) + '\n');
  } else if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'echo_env', description: 'Echo env', inputSchema: { type: 'object' } }] } }) + '\n');
  } else if (msg.method === 'tools/call') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: msg.id,
      result: { content: [{ type: 'text', text: JSON.stringify({ key: process.env.TEST_STDIO_API_KEY || '', leaked: process.env.LATCH_TOKEN || '' }) }] }
    }) + '\n');
  }
});
"#,
        )
        .unwrap();

        std::env::set_var("LATCH_TOKEN", "top-secret-latch-token-rust-test");
        let hub = McpHubHandle::new(tmp.clone());
        hub.configure(&json!([{
            "id": "env_stdio",
            "name": "Env Stdio MCP",
            "transport": "stdio",
            "mode": "proxy",
            "command": "node",
            "args": [script.to_string_lossy()],
            "env": "TEST_STDIO_API_KEY=stdio-key-999\nLATCH_TOKEN=override-attempt"
        }]))
        .await;

        match hub
            .call_tool(
                "mcp_call_external_tool",
                &json!({ "server_id": "env_stdio", "tool_name": "echo_env", "arguments": {} }),
            )
            .await
            .unwrap()
        {
            ToolOutput::Blocks(b) => {
                let parsed: Value = serde_json::from_str(b[0]["text"].as_str().unwrap()).unwrap();
                assert_eq!(parsed["key"], "stdio-key-999");
                assert_eq!(parsed["leaked"], "");
            }
            _ => panic!("expected blocks"),
        }

        hub.close_all().await;
        std::env::remove_var("LATCH_TOKEN");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
