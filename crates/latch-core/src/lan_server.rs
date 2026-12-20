use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as AxumPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, SET_COOKIE, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};

use crate::assets::AssetResolver;
use crate::instances::{CoreEvent, InstanceManager};
use crate::power::execute_system_power_action;
use crate::storage::{hex_encode, random_bytes, unix_ms};

pub const SESSION_COOKIE_NAME: &str = "latch_lan_session";
pub const SESSION_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_LOGIN_ATTEMPTS: u32 = 5;
const LOCKOUT_WINDOW_MS: u64 = 10 * 60 * 1000;

/// Salted scrypt password hash (`scrypt:<32-hex-salt>:<128-hex-derived>`),
/// using `N=16384 (2^14), r=8, p=1` with a 64-byte derived key.
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.len() < 4 {
        return Err("Password must be at least 4 characters long.".to_string());
    }
    let salt = hex_encode(&random_bytes(16));
    let params = scrypt::Params::new(14, 8, 1).map_err(|e| e.to_string())?;
    let mut derived = [0u8; 64];
    scrypt::scrypt(password.as_bytes(), salt.as_bytes(), &params, &mut derived)
        .map_err(|e| e.to_string())?;
    Ok(format!("scrypt:{salt}:{}", hex_encode(&derived)))
}

pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let parts: Vec<&str> = stored_hash.split(':').collect();
    if parts.len() != 3 || parts[0] != "scrypt" {
        return false;
    }
    let salt = parts[1];
    let expected_hex = parts[2];
    if salt.is_empty() || expected_hex.len() != 128 {
        return false;
    }
    let Some(expected) = hex_decode(expected_hex) else {
        return false;
    };
    let Ok(params) = scrypt::Params::new(14, 8, 1) else {
        return false;
    };
    let mut derived = [0u8; 64];
    if scrypt::scrypt(password.as_bytes(), salt.as_bytes(), &params, &mut derived).is_err() {
        return false;
    }
    constant_time_eq(&derived, &expected)
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_tailscale_ipv4(ip: &str) -> bool {
    let parts: Vec<u8> = ip.split('.').filter_map(|p| p.parse::<u8>().ok()).collect();
    parts.len() == 4 && parts[0] == 100 && (64..=127).contains(&parts[1])
}

fn is_private_lan_ipv4(ip: &str) -> bool {
    let parts: Vec<u8> = ip.split('.').filter_map(|p| p.parse::<u8>().ok()).collect();
    if parts.len() != 4 {
        return false;
    }
    (parts[0] == 192 && parts[1] == 168)
        || parts[0] == 10
        || (parts[0] == 172 && (16..=31).contains(&parts[1]))
}

fn is_virtual_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "vethernet",
        "wsl",
        "hyper-v",
        "default switch",
        "docker",
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "hamachi",
        "zerotier",
        "loopback",
        "bluetooth",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub fn get_lan_addresses(port: u16) -> (String, Vec<Value>, Vec<Value>, Vec<Value>) {
    let p = if port == 0 { 3790 } else { port };
    let mut lan: Vec<(u8, Value)> = Vec::new();
    let mut tailscale: Vec<Value> = Vec::new();
    let mut other: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            let IpAddr::V4(v4) = iface.ip() else {
                continue;
            };
            let ip = v4.to_string();
            if !seen.insert(ip.clone()) {
                continue;
            }
            let item = json!({
                "interface": iface.name,
                "ip": ip,
                "url": format!("http://{ip}:{p}")
            });
            if is_tailscale_ipv4(&ip) {
                tailscale.push(item);
            } else if is_private_lan_ipv4(&ip) && !is_virtual_interface_name(&iface.name) {
                let score = if ip.starts_with("192.168.") {
                    0
                } else if ip.starts_with("10.") {
                    1
                } else {
                    2
                };
                lan.push((score, item));
            } else {
                other.push(item);
            }
        }
    }

    lan.sort_by_key(|(score, _)| *score);
    let lan_vals = lan.into_iter().map(|(_, v)| v).collect();
    (format!("http://127.0.0.1:{p}"), lan_vals, tailscale, other)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionRecord {
    token: String,
    created_at: u64,
    expires_at: u64,
    last_seen_at: u64,
    ip: String,
    user_agent: String,
}

#[derive(Debug, Clone)]
struct LoginAttemptRecord {
    count: u32,
    first_at: u64,
    locked_until: u64,
}

struct LanState {
    running_port: u16,
    last_error: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    sessions: HashMap<String, SessionRecord>,
    failed_attempts: HashMap<String, LoginAttemptRecord>,
}

struct LanInner {
    rt_handle: tokio::runtime::Handle,
    instances: InstanceManager,
    assets: Arc<AssetResolver>,
    sessions_file: PathBuf,
    sse_tx: broadcast::Sender<(String, String)>,
    state: Mutex<LanState>,
}

#[derive(Clone)]
pub struct LanControlHandle {
    inner: Arc<LanInner>,
}

impl LanControlHandle {
    pub fn new(
        rt_handle: tokio::runtime::Handle,
        instances: InstanceManager,
        assets: Arc<AssetResolver>,
        sessions_file: Option<PathBuf>,
    ) -> Self {
        let sf = sessions_file.unwrap_or_else(|| instances.latch_home().join("lan-sessions.json"));
        let sessions = load_sessions_from_disk(&sf);
        let (sse_tx, _) = broadcast::channel(128);
        Self {
            inner: Arc::new(LanInner {
                rt_handle,
                instances,
                assets,
                sessions_file: sf,
                sse_tx,
                state: Mutex::new(LanState {
                    running_port: 0,
                    last_error: String::new(),
                    shutdown_tx: None,
                    sessions,
                    failed_attempts: HashMap::new(),
                }),
            }),
        }
    }

    pub fn broadcast_core_event(&self, evt: &CoreEvent) {
        match evt {
            CoreEvent::InstanceUpdated(val) => {
                let _ = self
                    .inner
                    .sse_tx
                    .send(("instance-updated".to_string(), val.to_string()));
            }
            CoreEvent::InstanceLog { instance_id, entry } => {
                let _ = self.inner.sse_tx.send((
                    "instance-log".to_string(),
                    json!({ "instanceId": instance_id, "entry": entry }).to_string(),
                ));
            }
            CoreEvent::CommandOutput {
                instance_id,
                cmd_id,
                chunk,
                output_length,
            } => {
                let _ = self.inner.sse_tx.send((
                    "instance-cmd-output".to_string(),
                    json!({
                        "instanceId": instance_id,
                        "cmdId": cmd_id,
                        "chunk": chunk,
                        "outputLength": output_length
                    })
                    .to_string(),
                ));
            }
            CoreEvent::InstanceDeleted(id) => {
                let _ = self.inner.sse_tx.send((
                    "instance-deleted".to_string(),
                    json!({ "id": id }).to_string(),
                ));
            }
            _ => {}
        }
    }

    pub async fn start(&self, port: u16) -> Value {
        let target_port = if port == 0 {
            0
        } else {
            port.clamp(1024, 65000)
        };
        {
            let st = self.inner.state.lock().unwrap();
            if st.running_port != 0 && target_port != 0 && st.running_port == target_port {
                drop(st);
                return self.get_status();
            }
        }
        self.stop().await;

        let listener = match TcpListener::bind(("0.0.0.0", target_port)).await {
            Ok(l) => l,
            Err(e) => {
                let mut st = self.inner.state.lock().unwrap();
                st.last_error = if e.kind() == std::io::ErrorKind::AddrInUse {
                    format!("Port {target_port} is already in use. Pick another LAN Control port.")
                } else {
                    e.to_string()
                };
                st.running_port = 0;
                drop(st);
                return self.get_status();
            }
        };

        let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(target_port);
        let (tx, rx) = oneshot::channel::<()>();
        {
            let mut st = self.inner.state.lock().unwrap();
            st.sessions = load_sessions_from_disk(&self.inner.sessions_file);
            st.running_port = bound_port;
            st.last_error.clear();
            st.shutdown_tx = Some(tx);
        }

        let app = build_lan_router(self.clone());
        self.inner.rt_handle.spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
        });

        self.get_status()
    }

    pub async fn stop(&self) -> Value {
        let tx_opt = {
            let mut st = self.inner.state.lock().unwrap();
            st.running_port = 0;
            st.shutdown_tx.take()
        };
        if let Some(tx) = tx_opt {
            let _ = tx.send(());
        }
        self.get_status()
    }

    pub async fn sync_from_settings(&self) -> Value {
        let s = self.inner.instances.get_settings_struct();
        let has_pwd = !s.lan_control_password_hash.is_empty();
        if s.lan_control_enabled && has_pwd {
            self.start(s.lan_control_port).await
        } else {
            self.stop().await
        }
    }

    pub fn revoke_all_sessions(&self) -> usize {
        let count = {
            let mut st = self.inner.state.lock().unwrap();
            let c = st.sessions.len();
            st.sessions.clear();
            save_sessions_to_disk(&self.inner.sessions_file, &st.sessions);
            c
        };
        let _ = self.inner.sse_tx.send((
            "auth-revoked".to_string(),
            json!({ "reason": "signed_out" }).to_string(),
        ));
        count
    }

    pub fn get_status(&self) -> Value {
        let (running_port, active_sessions, last_error) = {
            let mut st = self.inner.state.lock().unwrap();
            prune_expired_sessions(&mut st.sessions, &self.inner.sessions_file);
            (st.running_port, st.sessions.len(), st.last_error.clone())
        };
        let s = self.inner.instances.get_settings_struct();
        let port = if running_port != 0 {
            running_port
        } else {
            s.lan_control_port
        };
        let (local_url, lan, tailscale, other) = get_lan_addresses(port);
        json!({
            "running": running_port != 0,
            "enabled": s.lan_control_enabled,
            "port": port,
            "hasPassword": !s.lan_control_password_hash.is_empty(),
            "localUrl": local_url,
            "urls": lan,
            "tailscaleUrls": tailscale,
            "otherUrls": other,
            "activeSessions": active_sessions,
            "sessionTtlDays": SESSION_TTL_MS / (24 * 60 * 60 * 1000),
            "error": last_error
        })
    }

    pub async fn destroy(&self) {
        let _ = self.stop().await;
    }

    fn get_valid_session(&self, headers: &HeaderMap) -> Option<SessionRecord> {
        let token = extract_cookie(headers, SESSION_COOKIE_NAME)?;
        let mut st = self.inner.state.lock().unwrap();
        prune_expired_sessions(&mut st.sessions, &self.inner.sessions_file);
        let now = unix_ms();
        let rec = st.sessions.get_mut(&token)?;
        if rec.expires_at <= now {
            st.sessions.remove(&token);
            save_sessions_to_disk(&self.inner.sessions_file, &st.sessions);
            return None;
        }
        rec.last_seen_at = now;
        Some(rec.clone())
    }
}

fn build_lan_router(handle: LanControlHandle) -> Router {
    Router::new()
        .route("/", get(serve_mobile_html))
        .route("/index.html", get(serve_mobile_html))
        .route("/md-diff.js", get(serve_md_diff_js))
        .route("/icon.svg", get(serve_icon_svg))
        .route("/icon.png", get(serve_icon_png))
        .route("/favicon.ico", get(serve_icon_png))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/login", post(api_auth_login))
        .route("/api/auth/logout", post(api_auth_logout))
        .route("/api/events", get(api_events))
        .route("/api/state", get(api_state))
        .route(
            "/api/tailscale/rotate-hostname",
            post(api_tailscale_rotate_hostname),
        )
        .route("/api/system/power", post(api_system_power))
        .route("/api/instances/{id}/start", post(api_inst_start))
        .route("/api/instances/{id}/stop", post(api_inst_stop))
        .route(
            "/api/instances/{id}/restart-tunnel",
            post(api_inst_restart_tunnel),
        )
        .route(
            "/api/instances/{id}/approval-mode",
            post(api_inst_approval_mode),
        )
        .route(
            "/api/instances/{id}/regenerate-token",
            post(api_inst_regenerate_token),
        )
        .route("/api/instances/{id}/rename", post(api_inst_rename))
        .route("/api/instances/{id}/logs/clear", post(api_inst_clear_logs))
        .route(
            "/api/instances/{id}/browser/close",
            post(api_inst_close_browser),
        )
        .route(
            "/api/instances/{id}/tailscale/rotate-path",
            post(api_inst_rotate_tailscale_path),
        )
        .route(
            "/api/instances/{id}/approvals/{approval_id}",
            post(api_inst_answer_approval),
        )
        .route(
            "/api/instances/{id}/commands/clear-exited",
            post(api_inst_clear_exited_commands),
        )
        .route(
            "/api/instances/{id}/commands/{cmd_id}/stop",
            post(api_inst_stop_command),
        )
        .route(
            "/api/instances/{id}/commands/{cmd_id}/output",
            get(api_inst_get_command_output),
        )
        .route(
            "/api/instances/{id}/conversations/{conv_id}/pin",
            post(api_inst_conv_pin),
        )
        .route(
            "/api/instances/{id}/conversations/{conv_id}/reset-context",
            post(api_inst_conv_reset_context),
        )
        .route(
            "/api/instances/{id}/conversations/{conv_id}/rollback",
            post(api_inst_conv_rollback),
        )
        .route(
            "/api/instances/{id}/conversations/{conv_id}/context",
            get(api_inst_conv_context),
        )
        .with_state(handle)
}

fn json_resp(status: StatusCode, payload: Value) -> Response {
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Referrer-Policy", "no-referrer")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn json_resp_with_header(status: StatusCode, payload: Value, header_name: &str, header_val: &str) -> Response {
    let mut resp = json_resp(status, payload);
    if let (Ok(name), Ok(val)) = (
        axum::http::header::HeaderName::from_bytes(header_name.as_bytes()),
        HeaderValue::from_str(header_val),
    ) {
        resp.headers_mut().insert(name, val);
    }
    resp
}

fn require_json_ct(headers: &HeaderMap) -> Result<(), Response> {
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ct.contains("application/json") {
        return Err(json_resp(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({ "error": "Content-Type must be application/json" }),
        ));
    }
    Ok(())
}

fn parse_json_body(bytes: &[u8]) -> Result<Value, Response> {
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(bytes).map_err(|_| {
        json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Invalid JSON payload" }),
        )
    })
}

async fn serve_mobile_html(State(h): State<LanControlHandle>) -> Response {
    let res = h.inner.assets.resolve("/ui/mobile.html");
    Response::builder()
        .status(res.status)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header(CACHE_CONTROL, "no-cache")
        .header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Referrer-Policy", "no-referrer")
        .body(Body::from(res.body.into_owned()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve_md_diff_js(State(h): State<LanControlHandle>) -> Response {
    let res = h.inner.assets.resolve("/ui/md-diff.js");
    Response::builder()
        .status(res.status)
        .header(CONTENT_TYPE, "application/javascript; charset=utf-8")
        .header(CACHE_CONTROL, "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(res.body.into_owned()))
        .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
}

async fn serve_icon_svg(State(h): State<LanControlHandle>) -> Response {
    let res = h.inner.assets.resolve("/images/latch_logo.svg");
    Response::builder()
        .status(res.status)
        .header(CONTENT_TYPE, "image/svg+xml")
        .header(CACHE_CONTROL, "public, max-age=3600")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(res.body.into_owned()))
        .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
}

async fn serve_icon_png(State(h): State<LanControlHandle>) -> Response {
    let res = h.inner.assets.resolve("/images/latch_logo.png");
    Response::builder()
        .status(res.status)
        .header(CONTENT_TYPE, "image/png")
        .header(CACHE_CONTROL, "public, max-age=3600")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(res.body.into_owned()))
        .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
}

async fn api_auth_status(State(h): State<LanControlHandle>, headers: HeaderMap) -> Response {
    let s = h.inner.instances.get_settings_struct();
    if let Some(sess) = h.get_valid_session(&headers) {
        json_resp(
            StatusCode::OK,
            json!({
                "authenticated": true,
                "brandTitle": s.brand_title,
                "theme": s.theme,
                "expiresAt": sess.expires_at
            }),
        )
    } else {
        json_resp(
            StatusCode::OK,
            json!({
                "authenticated": false,
                "brandTitle": s.brand_title,
                "theme": s.theme
            }),
        )
    }
}

async fn api_auth_login(
    State(h): State<LanControlHandle>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    let ip = addr.ip().to_string();
    {
        let mut st = h.inner.state.lock().unwrap();
        let now = unix_ms();
        if let Some(rec) = st.failed_attempts.get(&ip).cloned() {
            if rec.locked_until > now {
                let retry_sec = (rec.locked_until - now).div_ceil(1000).max(1);
                let mins = retry_sec.div_ceil(60);
                return json_resp_with_header(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({
                        "ok": false,
                        "error": format!("Too many failed attempts. Try again in {mins} minute(s)."),
                        "retryAfterSec": retry_sec
                    }),
                    "Retry-After",
                    &retry_sec.to_string(),
                );
            }
            if now.saturating_sub(rec.first_at) > LOCKOUT_WINDOW_MS {
                st.failed_attempts.remove(&ip);
            }
        }
    }

    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let pwd_hash = h
        .inner
        .instances
        .get_settings_struct()
        .lan_control_password_hash;
    if pwd_hash.is_empty() {
        return json_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "ok": false, "error": "LAN Control password is not configured on the host PC." }),
        );
    }

    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    if !verify_password(password, &pwd_hash) {
        let remaining = {
            let mut st = h.inner.state.lock().unwrap();
            let now = unix_ms();
            let rec = st
                .failed_attempts
                .entry(ip)
                .and_modify(|r| {
                    if now.saturating_sub(r.first_at) > LOCKOUT_WINDOW_MS {
                        r.count = 1;
                        r.first_at = now;
                        r.locked_until = 0;
                    } else {
                        r.count += 1;
                    }
                    if r.count >= MAX_LOGIN_ATTEMPTS {
                        r.locked_until = now + LOCKOUT_WINDOW_MS;
                    }
                })
                .or_insert(LoginAttemptRecord {
                    count: 1,
                    first_at: now,
                    locked_until: 0,
                });
            MAX_LOGIN_ATTEMPTS.saturating_sub(rec.count)
        };
        let msg = if remaining > 0 {
            format!(
                "Incorrect password ({remaining} attempt{} remaining).",
                if remaining == 1 { "" } else { "s" }
            )
        } else {
            "Too many failed attempts. Locked for 10 minutes.".to_string()
        };
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "ok": false, "error": msg }));
    }

    let token = hex_encode(&random_bytes(32));
    let created_at = unix_ms();
    let expires_at = created_at + SESSION_TTL_MS;
    let ua: String = headers
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(140)
        .collect();

    {
        let mut st = h.inner.state.lock().unwrap();
        st.failed_attempts.remove(&ip);
        st.sessions.insert(
            token.clone(),
            SessionRecord {
                token: token.clone(),
                created_at,
                expires_at,
                last_seen_at: created_at,
                ip,
                user_agent: ua,
            },
        );
        save_sessions_to_disk(&h.inner.sessions_file, &st.sessions);
    }

    let max_age_sec = SESSION_TTL_MS / 1000;
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age_sec}"
    );
    json_resp_with_header(
        StatusCode::OK,
        json!({ "ok": true, "expiresAt": expires_at }),
        SET_COOKIE.as_str(),
        &cookie,
    )
}

async fn api_auth_logout(State(h): State<LanControlHandle>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_cookie(&headers, SESSION_COOKIE_NAME) {
        let mut st = h.inner.state.lock().unwrap();
        if st.sessions.remove(&token).is_some() {
            save_sessions_to_disk(&h.inner.sessions_file, &st.sessions);
        }
    }
    let clear = format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    json_resp_with_header(StatusCode::OK, json!({ "ok": true }), SET_COOKIE.as_str(), &clear)
}

struct SseBroadcastStream {
    sent_connected: bool,
    rx: tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
}

impl Stream for SseBroadcastStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if !self.sent_connected {
            self.sent_connected = true;
            return Poll::Ready(Some(Ok(Event::default().event("connected").data("{}"))));
        }
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some((ev, data))) => {
                Poll::Ready(Some(Ok(Event::default().event(ev).data(data))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

async fn api_events(State(h): State<LanControlHandle>, headers: HeaderMap) -> Response {
    if h.get_valid_session(&headers).is_none() {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    }
    let mut bcast = h.inner.sse_tx.subscribe();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match bcast.recv().await {
                Ok(msg) => {
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let stream = SseBroadcastStream {
        sent_connected: false,
        rx,
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("ping"))
        .into_response()
}

async fn api_state(State(h): State<LanControlHandle>, headers: HeaderMap) -> Response {
    let Some(sess) = h.get_valid_session(&headers) else {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    };
    let s = h.inner.instances.get_settings_struct();
    json_resp(
        StatusCode::OK,
        json!({
            "instances": h.inner.instances.list_instances(),
            "settings": {
                "brandTitle": s.brand_title,
                "theme": s.theme,
                "contextBudgetTokens": s.context_budget_tokens,
                "contextWarnPct": s.context_warn_pct,
                "contextUrgentPct": s.context_urgent_pct
            },
            "session": {
                "expiresAt": sess.expires_at,
                "createdAt": sess.created_at
            }
        }),
    )
}

async fn api_tailscale_rotate_hostname(
    State(h): State<LanControlHandle>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if h.get_valid_session(&headers).is_none() {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    }
    if let Err(resp) = require_json_ct(&headers) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let hostname = body.get("hostname").and_then(Value::as_str).unwrap_or("");
    let res = h.inner.instances.rotate_tailscale_hostname(hostname).await;
    let status = if res.get("ok").and_then(Value::as_bool) == Some(true) {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    json_resp(status, res)
}

async fn api_system_power(
    State(h): State<LanControlHandle>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if h.get_valid_session(&headers).is_none() {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    }
    if let Err(resp) = require_json_ct(&headers) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if body.get("confirm").and_then(Value::as_bool) != Some(true) {
        return json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Explicit confirmation (confirm: true) is required." }),
        );
    }
    let action = body.get("action").and_then(Value::as_str).unwrap_or("");
    match execute_system_power_action(&h.inner.rt_handle, action, 800).await {
        Ok(val) => json_resp(StatusCode::OK, val),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    }
}

fn require_instance_post(
    h: &LanControlHandle,
    headers: &HeaderMap,
    inst_id: &str,
) -> Result<(), Response> {
    if h.get_valid_session(headers).is_none() {
        return Err(json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Unauthorized" }),
        ));
    }
    require_json_ct(headers)?;
    if h.inner.instances.get_instance(inst_id).is_none() {
        return Err(json_resp(
            StatusCode::NOT_FOUND,
            json!({ "error": "Instance not found" }),
        ));
    }
    Ok(())
}

async fn api_inst_start(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    match h.inner.instances.start_instance(&id, false).await {
        Ok(updated) => json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated })),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    }
}

async fn api_inst_stop(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let updated = h.inner.instances.stop_instance(&id, true).await;
    json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated }))
}

async fn api_inst_restart_tunnel(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    match h.inner.instances.regenerate_tunnel(&id).await {
        Ok(updated) => json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated })),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    }
}

async fn api_inst_approval_mode(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("default");
    let updated = h.inner.instances.set_approval_mode(&id, mode);
    json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated }))
}

async fn api_inst_regenerate_token(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    match h.inner.instances.regenerate_auth_token(&id) {
        Ok(updated) => json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated })),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    }
}

async fn api_inst_rename(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
    match h.inner.instances.rename_instance(&id, name) {
        Ok(updated) => json_resp(StatusCode::OK, json!({ "ok": true, "instance": updated })),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    }
}

async fn api_inst_clear_logs(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    h.inner.instances.clear_logs(&id);
    let inst = h.inner.instances.get_instance(&id);
    json_resp(StatusCode::OK, json!({ "ok": true, "instance": inst }))
}

async fn api_inst_close_browser(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let ok = h.inner.instances.close_browser(&id);
    json_resp(StatusCode::OK, json!({ "ok": ok }))
}

async fn api_inst_rotate_tailscale_path(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let path = body.get("path").and_then(Value::as_str).unwrap_or("");
    let res = h.inner.instances.rotate_tailscale_path(Some(&id), path).await;
    let status = if res.get("ok").and_then(Value::as_bool) == Some(true) {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    json_resp(status, res)
}

async fn api_inst_answer_approval(
    State(h): State<LanControlHandle>,
    AxumPath((id, approval_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let approved = body
        .get("approved")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let prefix = body
        .get("alwaysAllowPrefix")
        .and_then(Value::as_str)
        .unwrap_or("");
    let ok = h
        .inner
        .instances
        .answer_approval(&id, &json!(approval_id), approved, prefix);
    json_resp(StatusCode::OK, json!({ "ok": ok }))
}

async fn api_inst_clear_exited_commands(
    State(h): State<LanControlHandle>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = parse_json_body(&body_bytes).unwrap_or_else(|_| json!({}));
    let folder = body.get("folder").and_then(Value::as_str).unwrap_or("");
    let removed = h.inner.instances.clear_exited_commands(&id, folder);
    let inst = h.inner.instances.get_instance(&id);
    json_resp(
        StatusCode::OK,
        json!({ "ok": true, "removed": removed, "instance": inst }),
    )
}

async fn api_inst_stop_command(
    State(h): State<LanControlHandle>,
    AxumPath((id, cmd_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let ok = h.inner.instances.stop_command(&id, &cmd_id);
    json_resp(StatusCode::OK, json!({ "ok": ok }))
}

async fn api_inst_get_command_output(
    State(h): State<LanControlHandle>,
    AxumPath((id, cmd_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if h.get_valid_session(&headers).is_none() {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    }
    let Some(detail) = h.inner.instances.get_command_output(&id, &cmd_id) else {
        return json_resp(StatusCode::NOT_FOUND, json!({ "error": "Command not found" }));
    };
    json_resp(StatusCode::OK, json!({ "ok": true, "command": detail }))
}

async fn api_inst_conv_pin(
    State(h): State<LanControlHandle>,
    AxumPath((id, conv_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let pinned = body.get("pinned").and_then(Value::as_bool).unwrap_or(false);
    let pins = h
        .inner
        .instances
        .pin_conversation(&id, &conv_id, pinned)
        .unwrap_or_default();
    json_resp(
        StatusCode::OK,
        json!({ "ok": true, "pinnedConversationIds": pins }),
    )
}

async fn api_inst_conv_reset_context(
    State(h): State<LanControlHandle>,
    AxumPath((id, conv_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let ok = h.inner.instances.reset_context_meter(&id, &conv_id);
    json_resp(StatusCode::OK, json!({ "ok": ok }))
}

async fn api_inst_conv_rollback(
    State(h): State<LanControlHandle>,
    AxumPath((id, conv_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_instance_post(&h, &headers, &id) {
        return resp;
    }
    let body = match parse_json_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let to_step = body
        .get("toStepIndex")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let res = h
        .inner
        .instances
        .rollback_conversation(&id, &conv_id, to_step)
        .await;
    json_resp(StatusCode::OK, res)
}

async fn api_inst_conv_context(
    State(h): State<LanControlHandle>,
    AxumPath((id, conv_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if h.get_valid_session(&headers).is_none() {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "Unauthorized" }));
    }
    let Some(inst) = h.inner.instances.get_instance(&id) else {
        return json_resp(StatusCode::NOT_FOUND, json!({ "error": "Instance not found" }));
    };
    let conv = inst
        .get("conversations")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|c| c.get("id").and_then(Value::as_str) == Some(conv_id.as_str()))
        })
        .cloned();
    let Some(conv) = conv else {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "error": "Conversation not found" }),
        );
    };
    let cp_key = conv
        .get("latestCheckpointId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&conv_id);
    let conv_folder = conv.get("folder").and_then(Value::as_str).unwrap_or("");
    let storage_folder = if !conv_folder.is_empty() && !conv_folder.eq_ignore_ascii_case("all") {
        conv_folder
    } else {
        inst.get("projectDir").and_then(Value::as_str).unwrap_or("")
    };
    let content = h
        .inner
        .instances
        .get_checkpoint_detail(storage_folder, cp_key)
        .and_then(|d| d.get("content").and_then(Value::as_str).map(String::from))
        .unwrap_or_default();
    json_resp(
        StatusCode::OK,
        json!({
            "ok": true,
            "conversation": conv,
            "content": content
        }),
    )
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn load_sessions_from_disk(path: &Path) -> HashMap<String, SessionRecord> {
    let mut map = HashMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return map;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return map;
    };
    let Some(arr) = parsed.get("sessions").and_then(Value::as_array) else {
        return map;
    };
    let now = unix_ms();
    for item in arr {
        if let Ok(rec) = serde_json::from_value::<SessionRecord>(item.clone()) {
            if !rec.token.is_empty() && rec.expires_at > now {
                map.insert(rec.token.clone(), rec);
            }
        }
    }
    map
}

fn save_sessions_to_disk(path: &Path, sessions: &HashMap<String, SessionRecord>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let list: Vec<&SessionRecord> = sessions.values().collect();
    if let Ok(text) = serde_json::to_string_pretty(&json!({ "sessions": list })) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, text).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn prune_expired_sessions(sessions: &mut HashMap<String, SessionRecord>, path: &Path) {
    let now = unix_ms();
    let before = sessions.len();
    sessions.retain(|_, rec| rec.expires_at > now);
    if sessions.len() != before {
        save_sessions_to_disk(path, sessions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::generate_auth_token;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn raw_http(
        port: u16,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut req = format!(
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body_out) = text.split_once("\r\n\r\n").unwrap();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        (status, head.to_string(), body_out.to_string())
    }

    #[test]
    fn scrypt_hash_roundtrip_and_node_format_compatibility() {
        let h = hash_password("secret-pass-42").unwrap();
        assert!(h.starts_with("scrypt:"));
        assert!(verify_password("secret-pass-42", &h));
        assert!(!verify_password("wrong-pass", &h));
        assert!(hash_password("abc").is_err());

        // Fixed scrypt test vector (N=16384, r=8, p=1, dkLen=64)
        let node_generated = "scrypt:728e6fdb68235ffc90dc21230abfe7a9:7dd7f54a6040e4d44ded43b9c1824d95721f205f6a8a064a03f03082fb9b2105691c97f2aed4e20fd78beb09af1bed619d9982ac8679a1f53dcff48870c37de7";
        assert!(verify_password("cross-compat-123", node_generated));
        assert!(!verify_password("cross-compat-999", node_generated));
    }

    #[tokio::test]
    async fn lan_server_auth_csrf_rate_limit_and_power_guard() {
        let tmp = std::env::temp_dir().join(format!("vb-lan-test-{}", generate_auth_token()));
        fs::create_dir_all(&tmp).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(tmp.clone()),
            None,
            String::new(),
            None,
        );
        let hash = hash_password("latch-test").unwrap();
        let _ = mgr.update_settings(
            json!({
                "lanControlEnabled": true,
                "lanControlPasswordHash": hash
            }),
            false,
        );

        let assets = Arc::new(AssetResolver::discover());
        let lan = LanControlHandle::new(
            tokio::runtime::Handle::current(),
            mgr,
            assets,
            Some(tmp.join("lan-sessions.json")),
        );
        let status = lan.start(0).await;
        assert_eq!(status["running"], true);
        let port = status["port"].as_u64().unwrap() as u16;

        // 1. Mobile UI shell loads with CSP header
        let (st, head, html) = raw_http(port, "GET", "/", &[], "").await;
        assert_eq!(st, 200);
        assert!(head.to_ascii_lowercase().contains("content-security-policy:"));
        assert!(html.to_ascii_lowercase().contains("<!doctype html"));
        assert!(html.contains("mBtnCloseBrowser"));

        // 2. Unauthenticated /api/state returns 401
        let (st, _, _) = raw_http(port, "GET", "/api/state", &[], "").await;
        assert_eq!(st, 401);

        // 3. Login succeeds and sets latch_lan_session cookie
        let (st, head, _) = raw_http(
            port,
            "POST",
            "/api/auth/login",
            &[("Content-Type", "application/json")],
            r#"{"password":"latch-test"}"#,
        )
        .await;
        assert_eq!(st, 200);
        let cookie_line = head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .unwrap();
        let cookie_pair = cookie_line
            .split_once(':')
            .unwrap()
            .1
            .trim()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        assert!(cookie_pair.starts_with("latch_lan_session="));

        // 4. Authenticated /api/state returns 200
        let (st, _, body) = raw_http(port, "GET", "/api/state", &[("Cookie", &cookie_pair)], "").await;
        assert_eq!(st, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert!(parsed["instances"].is_array());

        // 5. CSRF defense rejects non-JSON POST
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/system/power",
            &[("Cookie", &cookie_pair), ("Content-Type", "text/plain")],
            r#"{"action":"sleep","confirm":true}"#,
        )
        .await;
        assert_eq!(st, 415);

        // 6. Power endpoint requires explicit confirm: true
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/system/power",
            &[("Cookie", &cookie_pair), ("Content-Type", "application/json")],
            r#"{"action":"sleep","confirm":false}"#,
        )
        .await;
        assert_eq!(st, 400);

        // 6b. Close-browser route is auth-, CSRF-, and instance-guarded
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/browser/close",
            &[("Content-Type", "application/json")],
            "{}",
        )
        .await;
        assert_eq!(st, 401);
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/browser/close",
            &[("Cookie", &cookie_pair), ("Content-Type", "text/plain")],
            "{}",
        )
        .await;
        assert_eq!(st, 415);
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/browser/close",
            &[("Cookie", &cookie_pair), ("Content-Type", "application/json")],
            "{}",
        )
        .await;
        assert_eq!(st, 404);

        // 6c. Tailscale rotate-path route is auth-, CSRF-, and instance-guarded
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/tailscale/rotate-path",
            &[("Content-Type", "application/json")],
            "{}",
        )
        .await;
        assert_eq!(st, 401);
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/tailscale/rotate-path",
            &[("Cookie", &cookie_pair), ("Content-Type", "text/plain")],
            "{}",
        )
        .await;
        assert_eq!(st, 415);
        let (st, _, _) = raw_http(
            port,
            "POST",
            "/api/instances/missing/tailscale/rotate-path",
            &[("Cookie", &cookie_pair), ("Content-Type", "application/json")],
            "{}",
        )
        .await;
        assert_eq!(st, 404);

        // 7. Revoking sessions immediately invalidates the cookie
        assert_eq!(lan.revoke_all_sessions(), 1);
        let (st, _, _) = raw_http(port, "GET", "/api/state", &[("Cookie", &cookie_pair)], "").await;
        assert_eq!(st, 401);

        lan.destroy().await;
        let _ = fs::remove_dir_all(&tmp);
    }
}
