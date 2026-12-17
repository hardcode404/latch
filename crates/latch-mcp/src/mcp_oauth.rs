use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{StatusCode, Uri};
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

use crate::context::sha256_bytes;
use crate::sandbox::unix_ms;
use crate::state::resolve_latch_home_dir;

pub const OAUTH_STORE_FILENAME: &str = "mcp-oauth-tokens.json";
pub const TOKEN_REFRESH_SKEW_MS: u64 = 60_000;
const MAX_OAUTH_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuthTokenRecord {
    #[serde(default)]
    pub resource_url: String,
    #[serde(default)]
    pub resource: String,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub authorization_endpoint: String,
    #[serde(default)]
    pub token_endpoint: String,
    #[serde(default)]
    pub registration_endpoint: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct OAuthTokenStore {
    #[serde(default)]
    tokens: HashMap<String, OAuthTokenRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStatus {
    pub authorized: bool,
    pub expired: bool,
    pub has_refresh_token: bool,
    pub expires_at: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone)]
pub struct OAuthDiscovery {
    pub resource: String,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
    pub scopes_supported: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthAuthorizeResult {
    pub ok: bool,
    pub resource_url: String,
    pub expires_at: u64,
    pub has_refresh_token: bool,
    pub scope: String,
}

pub fn oauth_store_path(latch_home: Option<&Path>) -> PathBuf {
    let home = latch_home
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_latch_home_dir);
    home.join(OAUTH_STORE_FILENAME)
}

pub fn normalize_resource_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    match Url::parse(s) {
        Ok(mut u) => {
            u.set_fragment(None);
            let mut out = u.to_string();
            if u.path() != "/" && out.ends_with('/') {
                out.pop();
            }
            out
        }
        Err(_) => s.trim_end_matches('/').to_string(),
    }
}

pub fn base64_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn random_bytes_vec(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).expect("OS cryptographic RNG (getrandom) unavailable");
    buf
}

fn constant_time_str_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    matches!(clean.as_str(), "localhost" | "127.0.0.1" | "::1")
}

fn is_private_or_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 10
                || a == 127
                || a == 0
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
                || a >= 224
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_or_local_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn validate_oauth_browser_url(raw_url: &str, allow_loopback: bool) -> Result<Url, String> {
    let parsed = Url::parse(raw_url.trim())
        .map_err(|e| format!("Invalid OAuth authorization URL: {e}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "OAuth authorization URL is missing a host.".to_string())?;
    match parsed.scheme() {
        "https" => {}
        "http" if allow_loopback && is_loopback_host(host) => {}
        other => {
            return Err(format!(
                "Security Violation: OAuth authorization URL must use https:// (got {other}://)."
            ));
        }
    }
    Ok(parsed)
}

async fn validate_oauth_endpoint_url(
    raw_url: &str,
    allow_loopback: bool,
) -> Result<(Url, String, Vec<SocketAddr>), String> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| format!("Invalid OAuth URL: {e}"))?;
    let host_raw = parsed
        .host_str()
        .ok_or_else(|| "OAuth URL is missing a host.".to_string())?;
    let host = host_raw.trim_start_matches('[').trim_end_matches(']').to_string();
    let lower = host.to_ascii_lowercase();
    let host_is_loopback = is_loopback_host(&host);

    match parsed.scheme() {
        "https" => {}
        "http" if allow_loopback && host_is_loopback => {}
        other => {
            return Err(format!(
                "Security Violation: OAuth endpoint must use https:// (got {other}://)."
            ));
        }
    }

    if !allow_loopback
        && (host_is_loopback
            || lower.ends_with(".localhost")
            || lower.ends_with(".local")
            || lower.ends_with(".internal"))
    {
        return Err(format!(
            "Security Violation: Refusing OAuth request to local/internal host \"{host}\"."
        ));
    }

    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "OAuth URL is missing a valid port.".to_string())?;
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("DNS lookup failed for OAuth host \"{host}\": {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("DNS lookup returned no addresses for OAuth host \"{host}\"."));
    }
    for addr in &addrs {
        let ip = addr.ip();
        if allow_loopback && host_is_loopback && ip.is_loopback() {
            continue;
        }
        if is_private_or_local_ip(ip) {
            return Err(format!(
                "Security Violation: Refusing OAuth request to \"{host}\": resolves to private/local IP ({ip})."
            ));
        }
    }
    Ok((parsed, host, addrs))
}

async fn read_response_limited(mut resp: reqwest::Response, max_bytes: usize) -> Result<String, String> {
    if let Some(cl) = resp.content_length() {
        if cl > max_bytes as u64 {
            return Err(format!("OAuth response exceeded {max_bytes} byte limit."));
        }
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading OAuth response: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("OAuth response exceeded {max_bytes} byte limit."));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn generate_pkce_pair() -> (String, String) {
    let verifier = base64_url(&random_bytes_vec(32));
    let digest = sha256_bytes(verifier.as_bytes());
    let challenge = base64_url(&digest);
    (verifier, challenge)
}

fn read_token_store(latch_home: Option<&Path>) -> OAuthTokenStore {
    let p = oauth_store_path(latch_home);
    let Ok(raw) = fs::read_to_string(&p) else {
        return OAuthTokenStore::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_token_store(latch_home: Option<&Path>, store: &OAuthTokenStore) -> Result<(), String> {
    let p = oauth_store_path(latch_home);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let tmp = PathBuf::from(format!("{}.{}.{}.tmp", p.display(), std::process::id(), unix_ms()));
    if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, &p).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&tmp);
    fs::write(&p, &json).map_err(|e| e.to_string())
}

pub fn load_oauth_record(url: &str, latch_home: Option<&Path>) -> Option<OAuthTokenRecord> {
    let key = normalize_resource_url(url);
    if key.is_empty() {
        return None;
    }
    read_token_store(latch_home).tokens.remove(&key)
}

pub fn save_oauth_record(
    url: &str,
    mut record: OAuthTokenRecord,
    latch_home: Option<&Path>,
) -> Result<OAuthTokenRecord, String> {
    let key = normalize_resource_url(url);
    if key.is_empty() {
        return Err("Invalid MCP URL for OAuth token storage.".to_string());
    }
    let mut store = read_token_store(latch_home);
    record.resource_url = key.clone();
    record.updated_at = unix_ms();
    store.tokens.insert(key, record.clone());
    write_token_store(latch_home, &store)?;
    Ok(record)
}

pub fn delete_oauth_record(url: &str, latch_home: Option<&Path>) -> bool {
    let key = normalize_resource_url(url);
    if key.is_empty() {
        return false;
    }
    let mut store = read_token_store(latch_home);
    if store.tokens.remove(&key).is_none() {
        return false;
    }
    let _ = write_token_store(latch_home, &store);
    true
}

pub fn get_oauth_status(url: &str, latch_home: Option<&Path>) -> OAuthStatus {
    let Some(rec) = load_oauth_record(url, latch_home) else {
        return OAuthStatus {
            authorized: false,
            expired: false,
            has_refresh_token: false,
            expires_at: 0,
            updated_at: 0,
        };
    };
    if rec.access_token.is_empty() {
        return OAuthStatus {
            authorized: false,
            expired: false,
            has_refresh_token: false,
            expires_at: 0,
            updated_at: 0,
        };
    }
    let expired = rec.expires_at > 0 && unix_ms() >= rec.expires_at.saturating_sub(TOKEN_REFRESH_SKEW_MS);
    let has_refresh = !rec.refresh_token.is_empty();
    OAuthStatus {
        authorized: !expired || has_refresh,
        expired,
        has_refresh_token: has_refresh,
        expires_at: rec.expires_at,
        updated_at: rec.updated_at,
    }
}

pub fn get_oauth_statuses(urls: &[String], latch_home: Option<&Path>) -> HashMap<String, OAuthStatus> {
    let mut out = HashMap::new();
    for raw in urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.insert(trimmed.to_string(), get_oauth_status(trimmed, latch_home));
    }
    out
}

fn build_pinned_http_client(
    host: &str,
    addrs: &[SocketAddr],
    timeout_ms: u64,
) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

async fn fetch_json_optional(url_str: &str, allow_loopback: bool, timeout_ms: u64) -> Option<Value> {
    let (parsed, host, addrs) = validate_oauth_endpoint_url(url_str, allow_loopback).await.ok()?;
    let client = build_pinned_http_client(&host, &addrs, timeout_ms).ok()?;
    let resp = client
        .get(parsed)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = read_response_limited(resp, MAX_OAUTH_RESPONSE_BYTES).await.ok()?;
    serde_json::from_str(&text).ok()
}

fn extract_resource_metadata_url(www_auth: &str) -> String {
    if www_auth.is_empty() {
        return String::new();
    }
    if let Ok(re) = Regex::new(r#"(?i)resource_metadata\s*=\s*"([^"]+)""#) {
        if let Some(c) = re.captures(www_auth).and_then(|c| c.get(1)) {
            return c.as_str().trim().to_string();
        }
    }
    if let Ok(re) = Regex::new(r"(?i)resource_metadata\s*=\s*([^\s,]+)") {
        if let Some(c) = re.captures(www_auth).and_then(|c| c.get(1)) {
            return c.as_str().trim().to_string();
        }
    }
    String::new()
}

fn origin_string(u: &Url) -> String {
    u.origin().ascii_serialization()
}

pub async fn discover_oauth_metadata(
    mcp_url: &str,
    www_authenticate: &str,
    timeout_ms: u64,
) -> Result<OAuthDiscovery, String> {
    let normalized = normalize_resource_url(mcp_url);
    let parsed = Url::parse(&normalized).map_err(|e| format!("Invalid URL: {e}"))?;
    let allow_loopback = parsed.host_str().is_some_and(is_loopback_host);
    let origin = origin_string(&parsed);
    let pathname = if parsed.path() != "/" {
        parsed.path().trim_end_matches('/')
    } else {
        ""
    };

    let mut prm_candidates = Vec::new();
    let header_url = extract_resource_metadata_url(www_authenticate);
    if !header_url.is_empty() {
        prm_candidates.push(header_url);
    }
    if !pathname.is_empty() {
        prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource{pathname}"));
    }
    prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    let mut prm: Option<Value> = None;
    for cand in prm_candidates {
        if let Some(v) = fetch_json_optional(&cand, allow_loopback, timeout_ms).await {
            if v.get("authorization_servers").and_then(|x| x.as_array()).is_some()
                || v.get("resource").is_some()
            {
                prm = Some(v);
                break;
            }
        }
    }

    let auth_server_raw = prm
        .as_ref()
        .and_then(|p| p.get("authorization_servers"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| origin.clone());

    let auth_parsed = Url::parse(&auth_server_raw).map_err(|e| format!("Invalid auth server URL: {e}"))?;
    let auth_origin = origin_string(&auth_parsed);
    let auth_path = if auth_parsed.path() != "/" {
        auth_parsed.path().trim_end_matches('/')
    } else {
        ""
    };

    let mut as_candidates = Vec::new();
    if !auth_path.is_empty() {
        as_candidates.push(format!(
            "{auth_origin}/.well-known/oauth-authorization-server{auth_path}"
        ));
        as_candidates.push(format!(
            "{auth_origin}/.well-known/openid-configuration{auth_path}"
        ));
        as_candidates.push(format!(
            "{auth_origin}{auth_path}/.well-known/openid-configuration"
        ));
    } else {
        as_candidates.push(format!("{auth_origin}/.well-known/oauth-authorization-server"));
        as_candidates.push(format!("{auth_origin}/.well-known/openid-configuration"));
    }

    let mut as_meta: Option<Value> = None;
    for cand in as_candidates {
        if let Some(v) = fetch_json_optional(&cand, allow_loopback, timeout_ms).await {
            if v.get("authorization_endpoint").and_then(|x| x.as_str()).is_some()
                && v.get("token_endpoint").and_then(|x| x.as_str()).is_some()
            {
                as_meta = Some(v);
                break;
            }
        }
    }

    let meta = as_meta.ok_or_else(|| {
        format!(
            "Could not discover OAuth 2.0 endpoints for {normalized}. Verify the MCP URL supports MCP OAuth discovery."
        )
    })?;

    let scopes_supported = prm
        .as_ref()
        .and_then(|p| p.get("scopes_supported"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Ok(OAuthDiscovery {
        resource: prm
            .as_ref()
            .and_then(|p| p.get("resource"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or(normalized),
        issuer: meta
            .get("issuer")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or(auth_server_raw),
        authorization_endpoint: meta
            .get("authorization_endpoint")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        token_endpoint: meta
            .get("token_endpoint")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        registration_endpoint: meta
            .get("registration_endpoint")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        scopes_supported,
    })
}

pub async fn register_oauth_client(
    registration_endpoint: &str,
    redirect_uri: &str,
    client_name: &str,
    allow_loopback: bool,
    timeout_ms: u64,
) -> Result<(String, String), String> {
    let (parsed, host, addrs) =
        validate_oauth_endpoint_url(registration_endpoint, allow_loopback).await?;
    let client = build_pinned_http_client(&host, &addrs, timeout_ms)?;
    let body = json!({
        "client_name": client_name,
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    let resp = client
        .post(parsed)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| format!("OAuth registration request failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = read_response_limited(resp, MAX_OAUTH_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    if !(200..300).contains(&status) {
        let preview: String = raw.chars().take(300).collect();
        return Err(format!(
            "OAuth dynamic client registration failed (HTTP {status}): {preview}"
        ));
    }
    let data: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let client_id = data
        .get("client_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "OAuth registration succeeded but returned no client_id.".to_string())?
        .to_string();
    let client_secret = data
        .get("client_secret")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Ok((client_id, client_secret))
}

async fn post_token_form(
    token_endpoint: &str,
    params: &[(&str, &str)],
    allow_loopback: bool,
    timeout_ms: u64,
) -> Result<Value, String> {
    let (parsed, host, addrs) =
        validate_oauth_endpoint_url(token_endpoint, allow_loopback).await?;
    let client = build_pinned_http_client(&host, &addrs, timeout_ms)?;
    let encoded = {
        let mut form_ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in params {
            if !v.is_empty() {
                form_ser.append_pair(k, v);
            }
        }
        form_ser.finish()
    };
    let resp = client
        .post(parsed)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encoded)
        .send()
        .await
        .map_err(|e| format!("OAuth token request failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = read_response_limited(resp, MAX_OAUTH_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    let parsed: Option<Value> = serde_json::from_str(&raw).ok();
    let has_err = parsed
        .as_ref()
        .and_then(|v| v.get("error"))
        .is_some_and(|e| !e.is_null() && e.as_str().map(|s| !s.is_empty()).unwrap_or(true));
    if !(200..300).contains(&status) || parsed.is_none() || has_err {
        let detail = if let Some(ref p) = parsed {
            let err = p.get("error").and_then(|v| v.as_str()).unwrap_or("oauth_error");
            let desc = p.get("error_description").and_then(|v| v.as_str()).unwrap_or("");
            if desc.is_empty() {
                err.to_string()
            } else {
                format!("{err}: {desc}")
            }
        } else {
            raw.chars().take(300).collect()
        };
        return Err(format!("OAuth token exchange failed (HTTP {status}): {detail}"));
    }
    let data = parsed.unwrap();
    if data
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return Err("OAuth token endpoint did not return an access_token.".to_string());
    }
    Ok(data)
}

fn callback_html(ok: bool, title: &str, message: &str) -> String {
    let accent = if ok { "#22c55e" } else { "#ef4444" };
    let clean = |s: &str| {
        s.replace(['<', '>', '&', '"'], "")
    };
    let safe_title = clean(title);
    let safe_msg = clean(message);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/><title>{safe_title} — Latch</title><style>body{{margin:0;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;background:#0b0d12;color:#eef2f7;display:flex;align-items:center;justify-content:center;min-height:100vh}}.card{{max-width:440px;padding:28px 30px;border-radius:14px;background:#141821;border:1px solid #262c3a;box-shadow:0 16px 40px rgba(0,0,0,0.45);text-align:center}}.dot{{width:14px;height:14px;border-radius:999px;background:{accent};display:inline-block;margin-bottom:14px}}h1{{margin:0 0 10px;font-size:20px}}p{{margin:0;color:#9aa4b2;font-size:14px;line-height:1.5}}</style></head><body><div class=\"card\"><span class=\"dot\"></span><h1>{safe_title}</h1><p>{safe_msg}</p></div></body></html>"
    )
}

pub async fn authorize_oauth_mcp<F, Fut>(
    url: &str,
    client_id: &str,
    client_secret: &str,
    scope: &str,
    latch_home: Option<&Path>,
    timeout_ms: u64,
    open_external: F,
) -> Result<OAuthAuthorizeResult, String>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let normalized_url = normalize_resource_url(url);
    if normalized_url.is_empty() {
        return Err("MCP server URL is required for OAuth sign-in.".to_string());
    }
    let allow_loopback = Url::parse(&normalized_url)
        .ok()
        .and_then(|u| u.host_str().map(is_loopback_host))
        .unwrap_or(false);

    // Probe MCP endpoint for WWW-Authenticate resource_metadata hint
    let mut www_auth = String::new();
    if let Ok((probe_url, probe_host, probe_addrs)) =
        validate_oauth_endpoint_url(&normalized_url, allow_loopback).await
    {
        if let Ok(probe_client) = build_pinned_http_client(&probe_host, &probe_addrs, 10_000) {
            let probe_body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "Latch", "version": env!("CARGO_PKG_VERSION") }
                }
            });
            if let Ok(resp) = probe_client
                .post(probe_url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .body(probe_body.to_string())
                .send()
                .await
            {
                if let Some(h) = resp.headers().get("www-authenticate").and_then(|v| v.to_str().ok()) {
                    www_auth = h.to_string();
                }
            }
        }
    }

    let discovery = discover_oauth_metadata(&normalized_url, &www_auth, 15_000).await?;

    let expected_state = base64_url(&random_bytes_vec(24));
    let (code_verifier, code_challenge) = generate_pkce_pair();

    let (cb_tx, cb_rx) = oneshot::channel::<Result<String, String>>();
    let cb_slot = Arc::new(Mutex::new(Some(cb_tx)));
    let expected_state_c = expected_state.clone();

    let app = Router::new().route(
        "/oauth/callback",
        get(move |uri: Uri| {
            let slot = cb_slot.clone();
            let exp_state = expected_state_c.clone();
            async move {
                let params: HashMap<String, String> = uri
                    .query()
                    .map(|q| url::form_urlencoded::parse(q.as_bytes()).into_owned().collect())
                    .unwrap_or_default();
                let state = params.get("state").cloned().unwrap_or_default();
                let state_ok = constant_time_str_eq(&state, &exp_state);
                if let Some(err_code) = params.get("error").filter(|s| !s.is_empty()) {
                    let err_desc = params.get("error_description").cloned().unwrap_or_default();
                    let msg = if err_desc.is_empty() {
                        err_code.clone()
                    } else {
                        format!("{err_code} — {err_desc}")
                    };
                    if state_ok {
                        if let Some(tx) = slot.lock().unwrap().take() {
                            let _ = tx.send(Err(format!("OAuth authorization failed: {msg}")));
                        }
                    }
                    return (
                        StatusCode::OK,
                        Html(callback_html(false, "Authorization Cancelled", &msg)),
                    )
                        .into_response();
                }
                let code = params.get("code").cloned().unwrap_or_default();
                if code.is_empty() || !state_ok {
                    // Reject stray/spoofed callbacks without aborting an active user sign-in.
                    return (
                        StatusCode::BAD_REQUEST,
                        Html(callback_html(
                            false,
                            "Invalid OAuth Callback",
                            "Missing authorization code or state mismatch. Please retry from Latch.",
                        )),
                    )
                        .into_response();
                }
                if let Some(tx) = slot.lock().unwrap().take() {
                    let _ = tx.send(Ok(code));
                }
                (
                    StatusCode::OK,
                    Html(callback_html(
                        true,
                        "Connected to Latch",
                        "Authorization complete. You can close this browser tab and return to Latch.",
                    )),
                )
                    .into_response()
            }
        }),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("Failed to bind OAuth callback server: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth/callback");

    let (srv_stop_tx, srv_stop_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = srv_stop_rx.await;
            })
            .await;
    });

    let flow_res: Result<OAuthAuthorizeResult, String> = async {
        let mut eff_client_id = client_id.trim().to_string();
        let mut eff_client_secret = client_secret.trim().to_string();
        if eff_client_id.is_empty() {
            if discovery.registration_endpoint.is_empty() {
                return Err(
                    "OAuth server does not advertise dynamic client registration. Provide a Client ID in the connector settings."
                        .to_string(),
                );
            }
            let (reg_id, reg_secret) = register_oauth_client(
                &discovery.registration_endpoint,
                &redirect_uri,
                "Latch",
                allow_loopback,
                15_000,
            )
            .await?;
            eff_client_id = reg_id;
            if !reg_secret.is_empty() {
                eff_client_secret = reg_secret;
            }
        }

        let eff_scope = if !scope.trim().is_empty() {
            scope.trim().to_string()
        } else {
            discovery.scopes_supported.join(" ")
        };

        let mut auth_url =
            validate_oauth_browser_url(&discovery.authorization_endpoint, allow_loopback)?;
        {
            let mut qp = auth_url.query_pairs_mut();
            qp.append_pair("response_type", "code");
            qp.append_pair("client_id", &eff_client_id);
            qp.append_pair("redirect_uri", &redirect_uri);
            qp.append_pair("code_challenge", &code_challenge);
            qp.append_pair("code_challenge_method", "S256");
            qp.append_pair("state", &expected_state);
            qp.append_pair("resource", &discovery.resource);
            if !eff_scope.is_empty() {
                qp.append_pair("scope", &eff_scope);
            }
        }

        open_external(auth_url.to_string()).await?;

        let code = match tokio::time::timeout(Duration::from_millis(timeout_ms), cb_rx).await {
            Ok(Ok(Ok(c))) => c,
            Ok(Ok(Err(e))) => return Err(e),
            Ok(Err(_)) => return Err("OAuth callback channel closed unexpectedly.".to_string()),
            Err(_) => {
                return Err(format!(
                    "OAuth sign-in timed out after {}s.",
                    timeout_ms / 1000
                ))
            }
        };

        let token_data = post_token_form(
            &discovery.token_endpoint,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &redirect_uri),
                ("client_id", &eff_client_id),
                ("client_secret", &eff_client_secret),
                ("code_verifier", &code_verifier),
                ("resource", &discovery.resource),
            ],
            allow_loopback,
            20_000,
        )
        .await?;

        let expires_in_sec = token_data
            .get("expires_in")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let expires_at = if expires_in_sec > 0 {
            unix_ms().saturating_add(expires_in_sec * 1000)
        } else {
            0
        };
        let saved = save_oauth_record(
            &normalized_url,
            OAuthTokenRecord {
                resource_url: normalized_url.clone(),
                resource: discovery.resource,
                issuer: discovery.issuer,
                authorization_endpoint: discovery.authorization_endpoint,
                token_endpoint: discovery.token_endpoint,
                registration_endpoint: discovery.registration_endpoint,
                client_id: eff_client_id,
                client_secret: eff_client_secret,
                scope: token_data
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .unwrap_or(eff_scope),
                token_type: token_data
                    .get("token_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Bearer")
                    .to_string(),
                access_token: token_data
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                refresh_token: token_data
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                expires_at,
                updated_at: unix_ms(),
            },
            latch_home,
        )?;

        Ok(OAuthAuthorizeResult {
            ok: true,
            resource_url: saved.resource_url,
            expires_at: saved.expires_at,
            has_refresh_token: !saved.refresh_token.is_empty(),
            scope: saved.scope,
        })
    }
    .await;

    let _ = srv_stop_tx.send(());
    let _ = tokio::time::timeout(Duration::from_millis(500), srv_handle).await;
    flow_res
}

pub async fn get_valid_oauth_access_token(
    url: &str,
    latch_home: Option<&Path>,
    force_refresh: bool,
) -> Result<String, String> {
    let normalized = normalize_resource_url(url);
    let rec = load_oauth_record(&normalized, latch_home).ok_or_else(|| {
        format!(
            "OAuth sign-in required for {normalized}. Open External MCPs in Latch and click \"Authorize (OAuth)\"."
        )
    })?;
    if rec.access_token.is_empty() {
        return Err(format!(
            "OAuth sign-in required for {normalized}. Open External MCPs in Latch and click \"Authorize (OAuth)\"."
        ));
    }

    let needs_refresh = force_refresh
        || (rec.expires_at > 0 && unix_ms() >= rec.expires_at.saturating_sub(TOKEN_REFRESH_SKEW_MS));
    if !needs_refresh {
        return Ok(rec.access_token);
    }

    if rec.refresh_token.is_empty() || rec.token_endpoint.is_empty() {
        return Err(format!(
            "OAuth session expired for {normalized}. Open External MCPs in Latch and click \"Authorize (OAuth)\" to sign in again."
        ));
    }

    let resource_param = if rec.resource.is_empty() {
        normalized.as_str()
    } else {
        rec.resource.as_str()
    };
    let allow_loopback = Url::parse(&normalized)
        .ok()
        .and_then(|u| u.host_str().map(is_loopback_host))
        .unwrap_or(false);
    let token_data = post_token_form(
        &rec.token_endpoint,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &rec.refresh_token),
            ("client_id", &rec.client_id),
            ("client_secret", &rec.client_secret),
            ("resource", resource_param),
        ],
        allow_loopback,
        20_000,
    )
    .await?;

    let expires_in_sec = token_data
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let expires_at = if expires_in_sec > 0 {
        unix_ms().saturating_add(expires_in_sec * 1000)
    } else {
        0
    };
    let mut updated_rec = rec.clone();
    updated_rec.access_token = token_data
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if let Some(rt) = token_data
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        updated_rec.refresh_token = rt.to_string();
    }
    if let Some(tt) = token_data.get("token_type").and_then(|v| v.as_str()) {
        updated_rec.token_type = tt.to_string();
    }
    if let Some(sc) = token_data.get("scope").and_then(|v| v.as_str()) {
        updated_rec.scope = sc.to_string();
    }
    updated_rec.expires_at = expires_at;

    let saved = save_oauth_record(&normalized, updated_rec, latch_home)?;
    Ok(saved.access_token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_browser_url_blocks_non_https_and_dangerous_schemes() {
        let local_auth = format!("{}://{}:{}/auth", "http", "127.0.0.1", 9999);
        let insecure_remote = format!("{}://{}/auth", "http", "auth.example");
        assert!(validate_oauth_browser_url("https://auth.example.com/authorize", false).is_ok());
        assert!(validate_oauth_browser_url(&local_auth, true).is_ok());
        assert!(validate_oauth_browser_url(&local_auth, false).is_err());
        assert!(validate_oauth_browser_url(&insecure_remote, false).is_err());
        assert!(validate_oauth_browser_url("file:///C:/Windows/System32/calc.exe", true).is_err());
        assert!(validate_oauth_browser_url("javascript:alert(1)", true).is_err());
    }

    #[tokio::test]
    async fn oauth_endpoint_blocks_ssrf_targets() {
        let local_ip = "127.0.0.1";
        let meta_ip = "169.254.169.254";
        let lan_ip = "192.168.1.1";
        for bad in [
            format!("https://{local_ip}/token"),
            "https://localhost/token".to_string(),
            format!("https://{meta_ip}/latest/meta-data"),
            format!("https://{lan_ip}/token"),
            format!("{}://{}/token", "http", "auth.example"),
        ] {
            assert!(
                validate_oauth_endpoint_url(&bad, false).await.is_err(),
                "expected SSRF block for {bad}"
            );
        }
        let allowed_local = format!("{}://{local_ip}:8080/token", "http");
        assert!(validate_oauth_endpoint_url(&allowed_local, true)
            .await
            .is_ok());
    }
}
