use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE,
    WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Uri};
use axum::Router;
use futures_core::Stream;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

use crate::context::generate_uuid_v4;
use crate::jobs::{reconcile_running_processes, stop_all_jobs};
use crate::sandbox::{
    format_iso_utc, get_forbidden_sandbox_reason, path_key_lower, realpath_clean, unix_ms,
};
use crate::state::{RequestContext, SharedState, MAX_BODY_BYTES};
use crate::tools::{
    build_tool_definitions, handle_control_message, handle_tool_call, process_json_rpc_message,
    ToolOutput, LATCH_VERSION,
};

struct ChannelByteStream {
    rx: mpsc::UnboundedReceiver<String>,
}

impl Stream for ChannelByteStream {
    type Item = Result<axum::body::Bytes, std::convert::Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(s)) => Poll::Ready(Some(Ok(axum::body::Bytes::from(s)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(uri: &Uri) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = uri.query() else {
        return map;
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((a, b)) => (percent_decode(a), percent_decode(b)),
            None => (percent_decode(pair), String::new()),
        };
        map.insert(k, v);
    }
    map
}

fn extract_auth_token(headers: &HeaderMap, query: &HashMap<String, String>) -> Option<String> {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        let trimmed = auth.trim();
        let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
        if parts.len() == 2 && parts[0].eq_ignore_ascii_case("bearer") {
            return Some(parts[1].trim().to_string());
        }
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(tok) = headers
        .get("x-latch-token")
        .and_then(|v| v.to_str().ok())
    {
        let t = tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(tok) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let t = tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    for key in ["token", "apiKey", "auth"] {
        if let Some(v) = query.get(key) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn verify_auth(expected: Option<&str>, headers: &HeaderMap, query: &HashMap<String, String>) -> bool {
    let Some(expected_tok) = expected.filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(provided) = extract_auth_token(headers, query) else {
        return false;
    };
    constant_time_eq(provided.as_bytes(), expected_tok.as_bytes())
}

fn with_cors_headers_opt(mut resp: Response<Body>, allow_wildcard: bool) -> Response<Body> {
    if allow_wildcard {
        let h = resp.headers_mut();
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        h.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, HEAD, POST, DELETE, OPTIONS"),
        );
        h.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
        h.insert(
            ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("Mcp-Session-Id"),
        );
    }
    resp
}

fn json_response(status: StatusCode, body: Value, allow_cors: bool) -> Response<Body> {
    let s = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    let resp = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(s))
        .unwrap();
    with_cors_headers_opt(resp, allow_cors)
}

fn is_valid_host_header(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && host.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
        })
}

fn is_local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    let bare = if let Some(rest) = lower.strip_prefix("[::1]") {
        rest.is_empty() || rest.starts_with(':')
    } else {
        let h = lower.split(':').next().unwrap_or("");
        h == "localhost" || h == "127.0.0.1"
    };
    bare
}

fn redact_uri_for_log(uri: &Uri) -> String {
    let path = uri.path();
    let Some(query) = uri.query() else {
        return path.to_string();
    };
    let redacted_pairs: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => {
                let k_dec = percent_decode(k).to_ascii_lowercase();
                if matches!(k_dec.as_str(), "token" | "apikey" | "auth") {
                    format!("{k}=[REDACTED]")
                } else {
                    format!("{k}={v}")
                }
            }
            None => pair.to_string(),
        })
        .collect();
    if redacted_pairs.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", redacted_pairs.join("&"))
    }
}

fn used_query_auth(headers: &HeaderMap, query: &HashMap<String, String>) -> bool {
    let has_header = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| !s.trim().is_empty())
        || headers
            .get("x-latch-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| !s.trim().is_empty())
        || headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| !s.trim().is_empty());
    if has_header {
        return false;
    }
    ["token", "apiKey", "auth"].iter().any(|k| {
        query
            .get(*k)
            .is_some_and(|v| !v.trim().is_empty())
    })
}

fn compute_origin(headers: &HeaderMap) -> (String, String, String) {
    let trust_proxy = std::env::var("LATCH_TRUST_PROXY_HEADERS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let raw_host = if trust_proxy {
        headers
            .get("x-forwarded-host")
            .or_else(|| headers.get("host"))
    } else {
        headers.get("host")
    }
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .rsplit(',')
    .next()
    .unwrap_or("")
    .trim();
    let host = if is_valid_host_header(raw_host) {
        raw_host.to_string()
    } else {
        "127.0.0.1".to_string()
    };
    let raw_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.rsplit(',').next())
        .map(str::trim)
        .unwrap_or("");
    let proto = if raw_proto.eq_ignore_ascii_case("https") {
        "https".to_string()
    } else if raw_proto.eq_ignore_ascii_case("http") {
        "http".to_string()
    } else if !host.is_empty() && !is_local_host(&host) {
        "https".to_string()
    } else {
        "http".to_string()
    };
    let origin = format!("{proto}://{host}");
    (proto, host, origin)
}

fn resolve_effective_base_path(configured: &str, host: &str) -> String {
    if configured.is_empty() || is_local_host(host) {
        String::new()
    } else {
        configured.to_string()
    }
}

fn effective_base_path(state: &SharedState, host: &str) -> String {
    let configured = state.lock().unwrap().public_base_path.clone();
    resolve_effective_base_path(&configured, host)
}

fn sanitize_log_field(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

fn sanitize_referer_for_log(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let no_query = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed);
    sanitize_log_field(no_query, 160)
}

fn extract_caller_summary(peer_addr: SocketAddr, headers: &HeaderMap) -> String {
    let peer_ip = peer_addr.ip();
    let mut parts = Vec::with_capacity(6);

    let forwarded_ip = if peer_ip.is_loopback() {
        headers
            .get("cf-connecting-ip")
            .or_else(|| headers.get("true-client-ip"))
            .and_then(|v| v.to_str().ok())
            .map(|s| sanitize_log_field(s, 64))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                headers
                    .get("x-forwarded-for")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.split(',').next())
                    .map(|s| sanitize_log_field(s, 64))
                    .filter(|s| !s.is_empty())
            })
    } else {
        None
    };

    if let Some(ref client) = forwarded_ip {
        if client != &peer_ip.to_string() {
            parts.push(format!("client={client}"));
        }
        parts.push(format!("peer={peer_ip}"));
    } else {
        parts.push(format!("ip={peer_ip}"));
    }

    if peer_ip.is_loopback() {
        if let Some(ts_user) = headers
            .get("tailscale-user-login")
            .and_then(|v| v.to_str().ok())
            .map(|s| sanitize_log_field(s, 80))
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("ts-user={ts_user}"));
        }
    }

    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|s| sanitize_log_field(s, 120))
        .unwrap_or_default();
    if !host.is_empty() {
        parts.push(format!("host={host}"));
    }

    if let Some(origin) = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(|s| sanitize_log_field(s, 120))
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("origin={origin}"));
    } else if let Some(referer) = headers
        .get("referer")
        .and_then(|v| v.to_str().ok())
        .map(sanitize_referer_for_log)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("referer={referer}"));
    }

    if let Some(ua) = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| sanitize_log_field(s, 100))
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("ua=\"{ua}\""));
    }

    parts.join(" ")
}

async fn handle_http_request(
    State(state): State<SharedState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    req: Request<Body>,
) -> Response<Body> {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let path = uri.path().to_string();
    let headers = req.headers().clone();
    let query = parse_query_params(&uri);
    let caller = extract_caller_summary(peer_addr, &headers);

    let expected_token = state.lock().unwrap().auth_token.clone();
    let allow_cors = expected_token.as_deref().is_some_and(|t| !t.is_empty());
    let authed = verify_auth(expected_token.as_deref(), &headers, &query);

    let is_silent_probe = method == Method::GET
        && path == "/api/status"
        && headers
            .get("x-latch-health-probe")
            .and_then(|v| v.to_str().ok())
            == Some("1")
        && authed;

    if !is_silent_probe {
        let accept = headers
            .get("accept")
            .and_then(|v| v.to_str().ok())
            .map(|s| sanitize_log_field(s, 80))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "*/*".to_string());
        let safe_uri = redact_uri_for_log(&uri);
        let log_line = format!(
            "[HTTP] {} {} {} {caller} accept={accept}\n",
            format_iso_utc(unix_ms()),
            method,
            safe_uri
        );
        state.lock().unwrap().append_request_log(&log_line);
    }

    if method == Method::OPTIONS {
        return with_cors_headers_opt(
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(Body::empty())
                .unwrap(),
            allow_cors,
        );
    }

    // Unauthenticated icon endpoints
    if (method == Method::GET || method == Method::HEAD)
        && matches!(
            path.as_str(),
            "/favicon.ico" | "/apple-touch-icon.png" | "/icon" | "/icon.svg" | "/icon.png"
        )
    {
        let (mime, bytes) = {
            let st = state.lock().unwrap();
            if path == "/icon.svg" {
                st.get_svg_brand_icon()
            } else {
                st.get_raster_brand_icon()
            }
        };
        let len = bytes.len();
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(bytes)
        };
        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, &mime)
            .header(CONTENT_LENGTH, len.to_string())
            .header(CACHE_CONTROL, "public, max-age=300")
            .header("X-Content-Type-Options", "nosniff")
            .header("Cross-Origin-Resource-Policy", "cross-origin");
        if mime == "image/svg+xml" {
            builder = builder.header(
                "Content-Security-Policy",
                "sandbox; default-src 'none'; style-src 'unsafe-inline'",
            );
        }
        let resp = builder.body(body).unwrap();
        return with_cors_headers_opt(resp, true);
    }

    if !authed {
        let safe_path = sanitize_log_field(&path, 160);
        let line = format!(
            "[401-UNAUTHORIZED] {} {} {} {caller}\n",
            format_iso_utc(unix_ms()),
            method,
            safe_path
        );
        state.lock().unwrap().append_request_log(&line);
        let mut resp = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Unauthorized", "status": 401 }),
            allow_cors,
        );
        resp.headers_mut()
            .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return resp;
    }

    // GET /mcp, /, /sse
    if method == Method::GET && matches!(path.as_str(), "/mcp" | "/" | "/sse") {
        let accept = headers
            .get("accept")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if accept.contains("text/event-stream") {
            let (proto, host, _origin) = compute_origin(&headers);
            let base_path = effective_base_path(&state, &host);
            let session_id = generate_uuid_v4();
            let include_query_token = used_query_auth(&headers, &query);
            let token_param = match expected_token.as_deref() {
                Some(t) if include_query_token && !t.is_empty() => format!("&token={t}"),
                _ => String::new(),
            };
            let endpoint_uri =
                format!("{proto}://{host}{base_path}/mcp?sessionId={session_id}{token_param}");
            let (tx, rx) = mpsc::unbounded_channel::<String>();
            let _ = tx.send(format!(": {}\n\n", " ".repeat(2048)));
            let _ = tx.send(format!("event: endpoint\ndata: {endpoint_uri}\n\n"));

            {
                let mut st = state.lock().unwrap();
                st.sse_sessions.insert(session_id.clone(), tx.clone());
            }

            let state_c = state.clone();
            let sid_c = session_id.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(15));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    if tx.send(": ping\n\nevent: ping\ndata: {}\n\n".to_string()).is_err() {
                        break;
                    }
                }
                state_c.lock().unwrap().sse_sessions.remove(&sid_c);
            });

            let resp = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "text/event-stream")
                .header(CACHE_CONTROL, "no-cache, no-transform")
                .header(CONNECTION, "keep-alive")
                .header("X-Accel-Buffering", "no")
                .body(Body::from_stream(ChannelByteStream { rx }))
                .unwrap();
            return with_cors_headers_opt(resp, allow_cors);
        }

        let (brand_title, root_str, relaxed) = {
            let st = state.lock().unwrap();
            (
                st.brand_title.clone(),
                st.root_dir.to_string_lossy().into_owned(),
                st.relaxed_tool_hints,
            )
        };
        let tools = build_tool_definitions(relaxed);
        let names: Vec<Value> = tools
            .iter()
            .filter_map(|t| t.get("name").cloned())
            .collect();
        return json_response(
            StatusCode::OK,
            json!({
                "status": "online",
                "service": format!("{brand_title} Universal MCP Suite"),
                "brandTitle": brand_title,
                "protocolVersion": "2024-11-05",
                "activeProject": root_str,
                "toolsCount": names.len(),
                "tools": names,
            }),
            allow_cors,
        );
    }

    // GET /api/status
    if method == Method::GET && path == "/api/status" {
        let st = state.lock().unwrap();
        let tools_count = build_tool_definitions(st.relaxed_tool_hints).len();
        return json_response(
            StatusCode::OK,
            json!({
                "status": "online",
                "activeProject": st.root_dir.to_string_lossy(),
                "toolsCount": tools_count,
                "activeSseSessions": st.sse_sessions.len(),
                "isReadOnly": st.is_read_only,
                "uptime": st.started_at.elapsed().as_secs_f64(),
            }),
            allow_cors,
        );
    }

    // GET /openapi.json
    if method == Method::GET && path == "/openapi.json" {
        let (_, host, _) = compute_origin(&headers);
        let base_path = effective_base_path(&state, &host);
        let relaxed = state.lock().unwrap().relaxed_tool_hints;
        let names: Vec<Value> = build_tool_definitions(relaxed)
            .into_iter()
            .filter_map(|t| t.get("name").cloned())
            .collect();
        return json_response(
            StatusCode::OK,
            json!({
                "openapi": "3.1.0",
                "info": {
                    "title": "Latch MCP API",
                    "description": "Full software engineering harness: execution, background jobs, git, dependency analysis, atomic undo, and filesystem.",
                    "version": LATCH_VERSION
                },
                "servers": [{ "url": format!("https://{host}{base_path}") }],
                "paths": {
                    "/call": {
                        "post": {
                            "summary": "Execute a Latch tool",
                            "operationId": "executeTool",
                            "requestBody": {
                                "required": true,
                                "content": {
                                    "application/json": {
                                        "schema": {
                                            "type": "object",
                                            "properties": {
                                                "name": { "type": "string", "enum": names },
                                                "arguments": { "type": "object" }
                                            },
                                            "required": ["name", "arguments"]
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }),
            allow_cors,
        );
    }

    // DELETE /mcp or /
    if method == Method::DELETE && matches!(path.as_str(), "/mcp" | "/") {
        let del_sid = headers
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .or_else(|| query.get("sessionId").cloned())
            .unwrap_or_default()
            .trim()
            .to_string();
        if !del_sid.is_empty() {
            let mut st = state.lock().unwrap();
            st.session_to_folder.remove(&del_sid);
            st.session_to_conv_id.remove(&del_sid);
            st.session_to_plan.remove(&del_sid);
        }
        return with_cors_headers_opt(
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(Body::empty())
                .unwrap(),
            allow_cors,
        );
    }

    // Read body for POST endpoints
    if method == Method::POST {
        let body_bytes = match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32600, "message": "Request body too large (limit 20 MB)." }
                    }),
                    allow_cors,
                );
            }
        };

        if path == "/api/set-directory" {
            let is_direct_loopback = peer_addr.ip().is_loopback()
                && headers.get("origin").is_none()
                && headers.get("x-forwarded-for").is_none()
                && headers.get("cf-connecting-ip").is_none()
                && headers.get("forwarded").is_none()
                && headers.get("x-forwarded-host").is_none();
            if !is_direct_loopback {
                return json_response(
                    StatusCode::FORBIDDEN,
                    json!({
                        "success": false,
                        "error": "Forbidden: /api/set-directory is restricted to direct local CLI requests."
                    }),
                    false,
                );
            }
            let res: Result<String, String> = (|| {
                let payload: Value =
                    serde_json::from_slice(&body_bytes).map_err(|e| format!("Invalid JSON: {e}"))?;
                let target_path = payload
                    .get("path")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Missing path parameter.".to_string())?;
                let p = Path::new(target_path);
                if !p.is_dir() {
                    return Err(format!("Directory \"{target_path}\" does not exist."));
                }
                let real = realpath_clean(p).map_err(|e| e.to_string())?;
                if let Some(reason) = get_forbidden_sandbox_reason(&real) {
                    return Err(format!(
                        "Security Violation: \"{}\" cannot be used as a project folder ({reason}).",
                        real.display()
                    ));
                }
                let mut st = state.lock().unwrap();
                st.root_dir = real.clone();
                st.approved_sandbox_folders.insert(path_key_lower(&real));
                st.current_plan.clear();
                st.undo_history.clear();
                st.session_file_changes.clear();
                st.session_change_bytes = 0;
                let root_str = real.to_string_lossy().into_owned();
                let mut m = serde_json::Map::new();
                m.insert("kind".to_string(), json!("project-changed"));
                m.insert("root".to_string(), json!(root_str));
                st.emit_activity(m);
                st.log_info(&format!("Switched project directory via CLI to: {root_str}"));
                Ok(root_str)
            })();
            return match res {
                Ok(active) => json_response(
                    StatusCode::OK,
                    json!({ "success": true, "activeProject": active }),
                    false,
                ),
                Err(e) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "success": false, "error": e }),
                    false,
                ),
            };
        }

        if path == "/call" {
            let payload: Value = match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(e) => {
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        json!({ "success": false, "error": format!("Invalid JSON: {e}") }),
                        allow_cors,
                    );
                }
            };
            let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = payload.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (_, host, origin) = compute_origin(&headers);
            let base_path = effective_base_path(&state, &host);
            let public_origin = format!("{origin}{base_path}");
            let ctx = RequestContext {
                session_id: "default".to_string(),
                public_origin,
            };
            return match handle_tool_call(&state, &ctx, name, &args).await {
                Ok(ToolOutput::Text(text)) => {
                    json_response(StatusCode::OK, json!({ "success": true, "result": text }), allow_cors)
                }
                Ok(ToolOutput::Blocks(blocks)) => {
                    json_response(StatusCode::OK, json!({ "success": true, "result": blocks }), allow_cors)
                }
                Err(e) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "success": false, "error": e }),
                    allow_cors,
                ),
            };
        }

        if matches!(path.as_str(), "/mcp" | "/" | "/messages" | "/message") {
            let msg: Value = match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(_) => {
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": "Parse error: invalid JSON" }
                        }),
                        allow_cors,
                    );
                }
            };

            let mut session_id = query
                .get("sessionId")
                .cloned()
                .or_else(|| {
                    headers
                        .get("mcp-session-id")
                        .and_then(|v| v.to_str().ok())
                        .map(String::from)
                })
                .unwrap_or_default()
                .trim()
                .to_string();

            let is_sse_session = !session_id.is_empty()
                && state.lock().unwrap().sse_sessions.contains_key(&session_id);
            let method_str = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
            if session_id.is_empty() && !is_sse_session && method_str == "initialize" {
                session_id = generate_uuid_v4();
            }

            let (_, host, origin) = compute_origin(&headers);
            let base_path = effective_base_path(&state, &host);
            let public_origin = format!("{origin}{base_path}");
            let ctx = RequestContext {
                session_id: if session_id.is_empty() {
                    "default".to_string()
                } else {
                    session_id.clone()
                },
                public_origin,
            };

            let accepts_sse = headers
                .get("accept")
                .and_then(|v| v.to_str().ok())
                .map(|a| a.contains("text/event-stream"))
                .unwrap_or(false);
            let stream_reply = accepts_sse
                && !is_sse_session
                && method_str == "tools/call"
                && msg.get("id").is_some();

            if stream_reply {
                let (tx, rx) = mpsc::unbounded_channel::<String>();
                let _ = tx.send(format!(": {}\n\n", " ".repeat(2048)));
                let state_c = state.clone();
                let ctx_c = ctx.clone();
                let msg_c = msg.clone();
                tokio::spawn(async move {
                    let tx_keep = tx.clone();
                    let keep_task = tokio::spawn(async move {
                        let mut interval = tokio::time::interval(Duration::from_secs(15));
                        interval.tick().await;
                        loop {
                            interval.tick().await;
                            if tx_keep.send(": keepalive\n\n".to_string()).is_err() {
                                break;
                            }
                        }
                    });
                    let resp = process_json_rpc_message(&state_c, &ctx_c, &msg_c).await;
                    keep_task.abort();
                    if let Some(r) = resp {
                        let data = serde_json::to_string(&r).unwrap_or_else(|_| "{}".to_string());
                        let _ = tx.send(format!("event: message\ndata: {data}\n\n"));
                    }
                });
                let mut builder = Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "text/event-stream")
                    .header(CACHE_CONTROL, "no-cache, no-transform")
                    .header(CONNECTION, "keep-alive")
                    .header("X-Accel-Buffering", "no");
                if !is_sse_session && !session_id.is_empty() {
                    if let Ok(hv) = HeaderValue::from_str(&session_id) {
                        builder = builder.header("Mcp-Session-Id", hv);
                    }
                }
                return with_cors_headers_opt(
                    builder
                        .body(Body::from_stream(ChannelByteStream { rx }))
                        .unwrap(),
                    allow_cors,
                );
            }

            let response = process_json_rpc_message(&state, &ctx, &msg).await;
            if let Some(resp_val) = response {
                if is_sse_session {
                    let payload = format!(
                        "event: message\ndata: {}\n\n",
                        serde_json::to_string(&resp_val).unwrap_or_default()
                    );
                    let mut st = state.lock().unwrap();
                    if let Some(tx) = st.sse_sessions.get(&session_id) {
                        if tx.send(payload).is_err() {
                            st.sse_sessions.remove(&session_id);
                        }
                    }
                }
                let mut http_resp = json_response(StatusCode::OK, resp_val, allow_cors);
                if !is_sse_session && !session_id.is_empty() {
                    if let Ok(hv) = HeaderValue::from_str(&session_id) {
                        http_resp.headers_mut().insert("Mcp-Session-Id", hv);
                    }
                }
                return http_resp;
            } else {
                let mut builder = Response::builder().status(StatusCode::NO_CONTENT);
                if !is_sse_session && !session_id.is_empty() {
                    if let Ok(hv) = HeaderValue::from_str(&session_id) {
                        builder = builder.header("Mcp-Session-Id", hv);
                    }
                }
                return with_cors_headers_opt(builder.body(Body::empty()).unwrap(), allow_cors);
            }
        }
    }

    let safe_path = sanitize_log_field(&path, 160);
    let nf_line = format!(
        "[404-NOT-FOUND] {} {} {} {caller}\n",
        format_iso_utc(unix_ms()),
        method,
        safe_path
    );
    state.lock().unwrap().append_request_log(&nf_line);
    json_response(StatusCode::NOT_FOUND, json!({ "error": "Not found" }), allow_cors)
}

pub async fn run_http_server(state: SharedState, port: u16, control_stdio: bool) -> i32 {
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    {
        let mut st = state.lock().unwrap();
        st.shutdown_tx = Some(shutdown_tx);
    }

    if control_stdio {
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Value>();
        state.lock().unwrap().control_tx = Some(ctrl_tx);

        // NDJSON outbound writer -> stdout
        tokio::spawn(async move {
            let mut stdout = std::io::stdout();
            while let Some(msg) = ctrl_rx.recv().await {
                if let Ok(line) = serde_json::to_string(&msg) {
                    if writeln!(stdout, "{line}").is_err() || stdout.flush().is_err() {
                        break;
                    }
                }
            }
        });

        // NDJSON inbound reader <- stdin
        let state_ctrl = state.clone();
        tokio::spawn(async move {
            let stdin = tokio::io::stdin();
            let mut lines = BufReader::new(stdin).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(msg) => handle_control_message(&state_ctrl, &msg),
                    Err(e) => {
                        state_ctrl
                            .lock()
                            .unwrap()
                            .log_info(&format!("Control stdio JSON parse error: {e}"));
                    }
                }
            }
        });
    }

    // Background liveness watchdog (15s)
    {
        let state_wd = state.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(15));
            interval.tick().await;
            loop {
                interval.tick().await;
                let mut st = state_wd.lock().unwrap();
                let has_running = st.active_processes.values().any(|p| p.status == "running")
                    || st.background_jobs.values().any(|j| j.status == "running");
                if has_running {
                    reconcile_running_processes(&mut st);
                }
            }
        });
    }

    let listen_host = std::env::var("LATCH_HOST")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());

    {
        let st = state.lock().unwrap();
        st.log_info(&format!("Starting Latch MCP Server on port {port}..."));
        st.log_info(&format!(
            "Current Sandboxed Folder: {}",
            st.root_dir.display()
        ));
    }

    let bind_addr = format!("{listen_host}:{port}");
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(l) => l,
        Err(e) => {
            state
                .lock()
                .unwrap()
                .log_info(&format!("Failed to bind {bind_addr}: {e}"));
            return 1;
        }
    };

    state
        .lock()
        .unwrap()
        .log_info(&format!("Latch MCP listening on {listen_host}:{port}"));

    let app = Router::new()
        .fallback(handle_http_request)
        .with_state(state.clone());

    let serve_fut = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    );
    tokio::select! {
        serve_res = serve_fut => {
            let (hub, browser) = {
                let mut st = state.lock().unwrap();
                stop_all_jobs(&mut st);
                (st.mcp_hub.clone(), st.browser.clone())
            };
            hub.close_all().await;
            browser.close().await;
            if let Err(e) = serve_res {
                state
                    .lock()
                    .unwrap()
                    .log_info(&format!("HTTP server error: {e}"));
                return 1;
            }
            0
        }
        _ = shutdown_rx => {
            let (hub, browser) = {
                let mut st = state.lock().unwrap();
                stop_all_jobs(&mut st);
                (st.mcp_hub.clone(), st.browser.clone())
            };
            hub.close_all().await;
            browser.close().await;
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(0);
        }
    }
}

pub async fn run_stdio_server(state: SharedState) -> i32 {
    {
        let st = state.lock().unwrap();
        st.log_info("Starting Stdio Latch Server...");
        st.log_info(&format!(
            "Current Sandboxed Folder: {}",
            st.root_dir.display()
        ));
    }

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer_task = tokio::spawn(async move {
        let mut stdout = std::io::stdout();
        while let Some(line) = out_rx.recv().await {
            if writeln!(stdout, "{line}").is_err() || stdout.flush().is_err() {
                break;
            }
        }
    });

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let ctx = RequestContext::default();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => {
                if let Some(resp) = process_json_rpc_message(&state, &ctx, &msg).await {
                    if let Ok(serialized) = serde_json::to_string(&resp) {
                        let _ = out_tx.send(serialized);
                    }
                }
            }
            Err(_) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Parse error" }
                });
                if let Ok(serialized) = serde_json::to_string(&err_resp) {
                    let _ = out_tx.send(serialized);
                }
            }
        }
    }

    drop(out_tx);
    let _ = writer_task.await;
    let (hub, browser) = {
        let mut st = state.lock().unwrap();
        stop_all_jobs(&mut st);
        (st.mcp_hub.clone(), st.browser.clone())
    };
    hub.close_all().await;
    browser.close().await;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_in_logs_and_ignores_untrusted_forwarded_host() {
        let uri: Uri = "/mcp?sessionId=abc&token=supersecret123&apiKey=k99&ok=1"
            .parse()
            .unwrap();
        let redacted = redact_uri_for_log(&uri);
        assert!(!redacted.contains("supersecret123"));
        assert!(!redacted.contains("k99"));
        assert!(redacted.contains("sessionId=abc"));
        assert!(redacted.contains("token=[REDACTED]"));
        assert!(redacted.contains("apiKey=[REDACTED]"));
        assert!(redacted.contains("ok=1"));

        let mut hdrs = HeaderMap::new();
        hdrs.insert("host", HeaderValue::from_static("127.0.0.1:3737"));
        hdrs.insert("x-forwarded-host", HeaderValue::from_static("evil.example"));
        let (_proto, host, origin) = compute_origin(&hdrs);
        assert_eq!(host, "127.0.0.1:3737");
        assert_eq!(origin, "http://127.0.0.1:3737");

        let mut q = HashMap::new();
        q.insert("token".to_string(), "sec".to_string());
        assert!(used_query_auth(&HeaderMap::new(), &q));
        let mut auth_hdr = HeaderMap::new();
        auth_hdr.insert("authorization", HeaderValue::from_static("Bearer sec"));
        assert!(!used_query_auth(&auth_hdr, &q));
    }

    #[test]
    fn caller_summary_respects_loopback_forwarding_and_sanitizes_headers() {
        let loop_peer: SocketAddr = "127.0.0.1:54321".parse().unwrap();
        let mut cf_hdrs = HeaderMap::new();
        cf_hdrs.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.42"));
        cf_hdrs.insert("host", HeaderValue::from_static("demo.trycloudflare.com"));
        cf_hdrs.insert("origin", HeaderValue::from_static("https://claude.ai"));
        cf_hdrs.insert(
            "referer",
            HeaderValue::from_static("https://gemini.google.com/app?token=leakme"),
        );
        cf_hdrs.insert("user-agent", HeaderValue::from_static("TestAgent/1.0"));
        let summary = extract_caller_summary(loop_peer, &cf_hdrs);
        assert!(summary.contains("client=203.0.113.42"), "{summary}");
        assert!(summary.contains("peer=127.0.0.1"), "{summary}");
        assert!(summary.contains("host=demo.trycloudflare.com"), "{summary}");
        assert!(summary.contains("origin=https://claude.ai"), "{summary}");
        assert!(summary.contains("ua=\"TestAgent/1.0\""), "{summary}");

        // Non-loopback clients must not spoof forwarded IPs.
        let lan_peer: SocketAddr = "192.168.1.50:55555".parse().unwrap();
        let lan_summary = extract_caller_summary(lan_peer, &cf_hdrs);
        assert!(lan_summary.contains("ip=192.168.1.50"), "{lan_summary}");
        assert!(!lan_summary.contains("client=203.0.113.42"), "{lan_summary}");

        // Control chars and query tokens in referer must be stripped.
        assert!(!sanitize_log_field("bad\r\nforged\tline", 100).contains('\n'));
        let safe_ref = sanitize_referer_for_log("https://example.com/path?token=secret#frag");
        assert_eq!(safe_ref, "https://example.com/path");

        assert_eq!(crate::state::sanitize_public_base_path("/AbC-12/"), "/abc-12");
        assert_eq!(crate::state::sanitize_public_base_path("/"), "");
        assert_eq!(
            resolve_effective_base_path("/a1b2c3d4", "reytr-pc.tailnet.ts.net"),
            "/a1b2c3d4"
        );
        assert_eq!(
            resolve_effective_base_path("/a1b2c3d4", "127.0.0.1:3742"),
            ""
        );
    }
}
