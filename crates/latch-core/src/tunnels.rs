use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as TokioCommand;

use crate::storage::{hex_encode, random_bytes};

pub const TAILSCALE_HTTPS_PORTS: [u16; 3] = [443, 8443, 10000];
const CLOUDFLARED_RELEASE_BASE: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub enum TunnelCallbackEvent {
    Log { level: String, message: String },
    State {
        status: String,
        url: Option<String>,
        error: Option<String>,
        action_url: Option<String>,
    },
    Ready { url: String },
}

pub type TunnelCallback = Arc<dyn Fn(TunnelCallbackEvent) + Send + Sync>;

pub struct ActiveTunnel {
    stopped: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
    tailscale_off: Option<(PathBuf, u16, String)>,
}

impl ActiveTunnel {
    pub async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let pid = self.child_pid.lock().ok().and_then(|mut g| g.take());
        if let Some(p) = pid {
            kill_pid_tree(p);
        }
        if let Some((bin, https_port, path_prefix)) = &self.tailscale_off {
            let args = build_tailscale_funnel_off_args(*https_port, path_prefix);
            let _ = exec_cmd_output(bin, &args, Duration::from_secs(8)).await;
        }
    }
}

pub fn compute_tunnel_backoff_ms(attempt: u32) -> u64 {
    let n = attempt.clamp(1, 8);
    (1000u64.saturating_mul(1u64 << (n - 1))).min(30_000)
}

pub fn extract_trycloudflare_url(text: &str) -> Option<String> {
    let mut search = text;
    while let Some(idx) = search.find("https://") {
        let rest = &search[idx..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':' || c == '/'))
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if let Some(host) = candidate.strip_prefix("https://") {
            let host_only = host.split('/').next().unwrap_or("");
            if let Some(sub) = host_only.strip_suffix(".trycloudflare.com") {
                if !sub.is_empty()
                    && sub
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return Some(format!("https://{host_only}"));
                }
            }
        }
        search = &rest[8..];
    }
    None
}

pub fn extract_tailscale_action_url(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let needle = "https://login.tailscale.com/";
    if let Some(idx) = lower.find(needle) {
        let rest = &text[idx..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        return rest[..end].to_string();
    }
    String::new()
}

pub fn build_tailscale_public_url(dns_name: &str, https_port: u16) -> String {
    build_tailscale_public_url_with_path(dns_name, https_port, "")
}

pub fn build_tailscale_public_url_with_path(
    dns_name: &str,
    https_port: u16,
    path_prefix: &str,
) -> String {
    let clean = dns_name.trim().trim_end_matches('.');
    if clean.is_empty() {
        return String::new();
    }
    let base = if https_port == 443 || https_port == 0 {
        format!("https://{clean}")
    } else {
        format!("https://{clean}:{https_port}")
    };
    let path = sanitize_tailscale_path(path_prefix);
    if path.is_empty() {
        base
    } else {
        format!("{base}{path}")
    }
}

pub fn generate_random_tailscale_path() -> String {
    format!("/{}", hex_encode(&random_bytes(4)))
}

pub fn sanitize_tailscale_path(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().trim_matches('/').to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let clipped: String = out.trim_matches('-').chars().take(63).collect();
    let final_s = clipped.trim_end_matches('-');
    if final_s.is_empty() {
        String::new()
    } else {
        format!("/{final_s}")
    }
}

pub fn build_tailscale_funnel_args(
    https_port: u16,
    local_port: u16,
    path_prefix: &str,
) -> Vec<String> {
    let mut args = vec![
        "funnel".to_string(),
        "--bg".to_string(),
        format!("--https={https_port}"),
    ];
    let path = sanitize_tailscale_path(path_prefix);
    if !path.is_empty() {
        args.push(format!("--set-path={path}"));
    }
    args.push(format!("http://127.0.0.1:{local_port}"));
    args
}

pub fn build_tailscale_funnel_off_args(https_port: u16, path_prefix: &str) -> Vec<String> {
    let mut args = vec!["funnel".to_string(), format!("--https={https_port}")];
    let path = sanitize_tailscale_path(path_prefix);
    if !path.is_empty() {
        args.push(format!("--set-path={path}"));
    }
    args.push("off".to_string());
    args
}

fn normalize_tailscale_mount_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

pub fn find_stale_tailscale_paths(
    status: &Value,
    dns_name: &str,
    https_port: u16,
    local_port: u16,
    keep_path: &str,
) -> Vec<String> {
    let clean_dns = dns_name.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean_dns.is_empty() || https_port == 0 || local_port == 0 {
        return Vec::new();
    }
    let target_host_key = format!("{clean_dns}:{https_port}");
    let target_proxy = format!("http://127.0.0.1:{local_port}");
    let keep_norm = {
        let s = sanitize_tailscale_path(keep_path);
        if s.is_empty() {
            "/".to_string()
        } else {
            s
        }
    };
    let Some(web) = status.get("Web").and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some((_, entry)) = web
        .iter()
        .find(|(k, _)| k.to_ascii_lowercase() == target_host_key)
    else {
        return Vec::new();
    };
    let Some(handlers) = entry.get("Handlers").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = handlers
        .iter()
        .filter_map(|(mount, cfg)| {
            let proxy = cfg
                .get("Proxy")
                .and_then(Value::as_str)?
                .trim()
                .trim_end_matches('/');
            if proxy != target_proxy {
                return None;
            }
            if normalize_tailscale_mount_key(mount) == keep_norm {
                return None;
            }
            Some(mount.clone())
        })
        .collect();
    stale.sort();
    stale
}

pub fn find_tailscale_funnel_ports_for_host(status: &Value, dns_name: &str) -> Vec<u16> {
    let clean_dns = dns_name.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean_dns.is_empty() {
        return Vec::new();
    }
    let Some(allow) = status.get("AllowFunnel").and_then(Value::as_object) else {
        return Vec::new();
    };
    let prefix = format!("{clean_dns}:");
    let mut ports: Vec<u16> = allow
        .iter()
        .filter_map(|(k, v)| {
            if v.as_bool() != Some(true) {
                return None;
            }
            let lower = k.to_ascii_lowercase();
            let port_str = lower.strip_prefix(&prefix)?;
            let port = port_str.parse::<u16>().ok()?;
            if port > 0 {
                Some(port)
            } else {
                None
            }
        })
        .collect();
    ports.sort();
    ports.dedup();
    ports
}

pub fn find_stale_tailscale_hostnames(status: &Value, current_dns: &str) -> Vec<String> {
    let clean_current = current_dns.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean_current.is_empty() {
        return Vec::new();
    }
    let mut hosts: Vec<String> = Vec::new();
    for section in ["Web", "AllowFunnel"] {
        if let Some(obj) = status.get(section).and_then(Value::as_object) {
            for key in obj.keys() {
                if let Some((host, _)) = key.rsplit_once(':') {
                    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
                    if !h.is_empty() && h != clean_current && !hosts.contains(&h) {
                        hosts.push(h);
                    }
                }
            }
        }
    }
    hosts.sort();
    hosts
}

pub async fn cleanup_stale_tailscale_funnel_paths(
    bin: &Path,
    dns_name: &str,
    https_port: u16,
    local_port: u16,
    keep_path: &str,
) {
    let Ok((true, _, stdout, _)) = exec_cmd_output(
        bin,
        &[
            "funnel".to_string(),
            "status".to_string(),
            "--json".to_string(),
        ],
        Duration::from_secs(8),
    )
    .await
    else {
        return;
    };
    let Ok(status) = serde_json::from_str::<Value>(&stdout) else {
        return;
    };
    for mount in find_stale_tailscale_paths(&status, dns_name, https_port, local_port, keep_path) {
        let mut args = vec!["funnel".to_string(), format!("--https={https_port}")];
        let trimmed = mount.trim();
        if !trimmed.is_empty() && trimmed != "/" {
            args.push(format!("--set-path={trimmed}"));
        }
        args.push("off".to_string());
        let _ = exec_cmd_output(bin, &args, Duration::from_secs(8)).await;
    }
}

pub fn generate_random_tailscale_hostname(prefix: &str) -> String {
    let clean_prefix: String = prefix
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let p = if clean_prefix.is_empty() {
        "latch"
    } else {
        clean_prefix.as_str()
    };
    format!("{p}-{}", hex_encode(&random_bytes(3)))
}

pub fn sanitize_tailscale_hostname(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let clipped: String = trimmed.chars().take(63).collect();
    let final_s = clipped.trim_end_matches('-').to_string();
    if final_s.len() < 2 {
        return String::new();
    }
    final_s
}

pub fn find_tailscale_binary(custom_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = custom_path {
        let trimmed = raw.trim().trim_matches('"');
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
        let pf86 = std::env::var("ProgramFiles(x86)")
            .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string());
        let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
        candidates.push(PathBuf::from(&pf).join(r"Tailscale\tailscale.exe"));
        candidates.push(PathBuf::from(&pf86).join(r"Tailscale\tailscale.exe"));
        if !local_app.is_empty() {
            candidates.push(PathBuf::from(&local_app).join(r"Programs\Tailscale\tailscale.exe"));
        }
        candidates.push(PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"));
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ));
        candidates.push(PathBuf::from("/usr/local/bin/tailscale"));
        candidates.push(PathBuf::from("/opt/homebrew/bin/tailscale"));
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        candidates.push(PathBuf::from("/usr/bin/tailscale"));
        candidates.push(PathBuf::from("/usr/local/bin/tailscale"));
    }

    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }

    let exe_name = if cfg!(target_os = "windows") {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let full = dir.join(exe_name);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

async fn exec_cmd_output(
    bin: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(bool, i32, String, String), String> {
    let mut cmd = TokioCommand::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| "Command timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let code = out.status.code().unwrap_or(if out.status.success() { 0 } else { 1 });
    Ok((
        out.status.success(),
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

pub async fn get_tailscale_status(custom_path: Option<&str>) -> Value {
    let Some(bin) = find_tailscale_binary(custom_path) else {
        return json!({
            "ok": false,
            "installed": false,
            "connected": false,
            "backendState": "NotInstalled",
            "dnsName": "",
            "certDomains": [],
            "httpsEnabled": false,
            "error": "Tailscale CLI not found. Install Tailscale from https://tailscale.com/download and sign in."
        });
    };

    let res = exec_cmd_output(
        &bin,
        &["status".to_string(), "--json".to_string()],
        Duration::from_secs(10),
    )
    .await;

    let (ok, _code, stdout, stderr) = match res {
        Ok(tuple) => tuple,
        Err(err) => {
            return json!({
                "ok": false,
                "installed": true,
                "connected": false,
                "backendState": "Error",
                "dnsName": "",
                "certDomains": [],
                "httpsEnabled": false,
                "error": err
            });
        }
    };

    if !ok {
        let combined = format!("{stderr}\n{stdout}").trim().to_string();
        return json!({
            "ok": false,
            "installed": true,
            "connected": false,
            "backendState": "Error",
            "dnsName": "",
            "certDomains": [],
            "httpsEnabled": false,
            "error": if combined.is_empty() { "Failed to query Tailscale status.".to_string() } else { combined }
        });
    }

    let data: Value = match serde_json::from_str(&stdout) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "ok": false,
                "installed": true,
                "connected": false,
                "backendState": "ParseError",
                "dnsName": "",
                "certDomains": [],
                "httpsEnabled": false,
                "error": format!("Could not parse Tailscale status: {e}")
            });
        }
    };

    let backend_state = data
        .get("BackendState")
        .and_then(Value::as_str)
        .unwrap_or("Unknown")
        .to_string();
    let connected = backend_state == "Running";
    let raw_dns = data
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let cert_domains: Vec<String> = data
        .get("CertDomains")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|d| d.trim_end_matches('.').to_string())
                .collect()
        })
        .unwrap_or_default();
    let dns_name = {
        let clean = raw_dns.trim_end_matches('.');
        if !clean.is_empty() {
            clean.to_string()
        } else {
            cert_domains.first().cloned().unwrap_or_default()
        }
    };
    let https_enabled = !cert_domains.is_empty();
    let err_msg = if connected {
        if dns_name.is_empty() {
            "MagicDNS name not found. Enable MagicDNS in Tailscale Admin -> DNS.".to_string()
        } else {
            String::new()
        }
    } else {
        format!("Tailscale is {backend_state}. Open Tailscale and sign in.")
    };

    json!({
        "ok": connected && !dns_name.is_empty(),
        "installed": true,
        "connected": connected,
        "backendState": backend_state,
        "dnsName": dns_name,
        "certDomains": cert_domains,
        "httpsEnabled": https_enabled,
        "error": err_msg
    })
}

pub async fn rotate_tailscale_hostname(
    custom_path: Option<&str>,
    requested_hostname: &str,
) -> Value {
    let Some(bin) = find_tailscale_binary(custom_path) else {
        return json!({
            "ok": false,
            "error": "Tailscale CLI not found. Install Tailscale from https://tailscale.com/download and sign in."
        });
    };

    let before = get_tailscale_status(custom_path).await;
    if before.get("ok").and_then(Value::as_bool) != Some(true) {
        return json!({
            "ok": false,
            "error": before.get("error").and_then(Value::as_str).unwrap_or("Tailscale is not connected.")
        });
    }
    let prev_dns = before
        .get("dnsName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // Turn off Funnel on the previous hostname before renaming so stale
    // AllowFunnel / Web entries do not accumulate in tailscale serve status.
    if !prev_dns.is_empty() {
        if let Ok((true, _, stdout, _)) = exec_cmd_output(
            &bin,
            &[
                "funnel".to_string(),
                "status".to_string(),
                "--json".to_string(),
            ],
            Duration::from_secs(8),
        )
        .await
        {
            if let Ok(funnel_status) = serde_json::from_str::<Value>(&stdout) {
                for port in find_tailscale_funnel_ports_for_host(&funnel_status, &prev_dns) {
                    let args = build_tailscale_funnel_off_args(port, "");
                    let _ = exec_cmd_output(&bin, &args, Duration::from_secs(8)).await;
                }
            }
        }
    }

    let next_host = if !requested_hostname.trim().is_empty() {
        sanitize_tailscale_hostname(requested_hostname)
    } else {
        generate_random_tailscale_hostname("latch")
    };
    if next_host.is_empty() {
        return json!({
            "ok": false,
            "error": "Invalid hostname. Use 2-63 lowercase letters, numbers, or hyphens."
        });
    }

    let res = exec_cmd_output(
        &bin,
        &["set".to_string(), format!("--hostname={next_host}")],
        Duration::from_secs(15),
    )
    .await;

    match res {
        Ok((true, _, _, _)) => {}
        Ok((false, _, stdout, stderr)) => {
            let combined = format!("{stderr}\n{stdout}").trim().to_string();
            let lower = combined.to_ascii_lowercase();
            let needs_op = lower.contains("access denied")
                || lower.contains("permission")
                || lower.contains("operator")
                || lower.contains("not allowed")
                || lower.contains("must be root");
            let hint = if needs_op && cfg!(target_os = "windows") {
                " Run once in an Administrator terminal: tailscale set --operator=%USERNAME%"
            } else {
                ""
            };
            return json!({
                "ok": false,
                "hostname": next_host,
                "previousDnsName": prev_dns,
                "error": format!("{}{hint}", if combined.is_empty() { "Failed to update Tailscale hostname." } else { &combined }).trim()
            });
        }
        Err(e) => {
            return json!({
                "ok": false,
                "hostname": next_host,
                "previousDnsName": prev_dns,
                "error": e
            });
        }
    }

    let mut latest_dns = prev_dns.clone();
    let expected_prefix = format!("{next_host}.");
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let st = get_tailscale_status(custom_path).await;
        if st.get("ok").and_then(Value::as_bool) == Some(true) {
            if let Some(dns) = st.get("dnsName").and_then(Value::as_str) {
                if !dns.is_empty() {
                    latest_dns = dns.to_string();
                    if dns.to_ascii_lowercase().starts_with(&expected_prefix) {
                        break;
                    }
                }
            }
        }
    }

    if !latest_dns.to_ascii_lowercase().starts_with(&expected_prefix) {
        if let Some(dot) = prev_dns.find('.') {
            latest_dns = format!("{next_host}{}", &prev_dns[dot..]);
        }
    }

    json!({
        "ok": true,
        "hostname": next_host,
        "previousDnsName": prev_dns,
        "dnsName": latest_dns
    })
}

pub fn find_cloudflared_binary(cache_dir: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };

    let cached = cache_dir.join(exe_name);
    if is_valid_binary(&cached) {
        return Some(cached);
    }

    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join(exe_name);
        if is_valid_binary(&local) {
            return Some(local);
        }
    }

    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let full = dir.join(exe_name);
            if is_valid_binary(&full) {
                return Some(full);
            }
        }
    }
    None
}

fn is_valid_binary(p: &Path) -> bool {
    fs::metadata(p)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

pub async fn ensure_cloudflared_binary(
    cache_dir: &Path,
    on_status: Option<Arc<dyn Fn(String) + Send + Sync>>,
) -> Result<PathBuf, String> {
    if let Some(found) = find_cloudflared_binary(cache_dir) {
        return Ok(found);
    }

    let (asset_name, exe_name, is_tgz) = if cfg!(target_os = "windows") {
        ("cloudflared-windows-amd64.exe", "cloudflared.exe", false)
    } else if cfg!(target_os = "macos") {
        let asset = if cfg!(target_arch = "aarch64") {
            "cloudflared-darwin-arm64.tgz"
        } else {
            "cloudflared-darwin-amd64.tgz"
        };
        (asset, "cloudflared", true)
    } else if cfg!(target_os = "linux") {
        let asset = if cfg!(target_arch = "aarch64") {
            "cloudflared-linux-arm64"
        } else {
            "cloudflared-linux-amd64"
        };
        (asset, "cloudflared", false)
    } else {
        return Err("Unsupported platform for automatic cloudflared install.".to_string());
    };

    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create cloudflared cache dir: {e}"))?;

    if let Some(cb) = &on_status {
        cb(format!(
            "Installing Cloudflare tunnel binary ({asset_name})..."
        ));
    }

    let url = format!("{CLOUDFLARED_RELEASE_BASE}/{asset_name}");
    let staging_name = format!(".cloudflared-dl-{}-{asset_name}", hex_encode(&random_bytes(4)));
    let staging_path = cache_dir.join(staging_name);
    let final_path = cache_dir.join(exe_name);

    let curl_bin = if cfg!(target_os = "windows") {
        PathBuf::from("curl.exe")
    } else {
        PathBuf::from("curl")
    };

    let dl = exec_cmd_output(
        &curl_bin,
        &[
            "-fsSL".to_string(),
            "--max-time".to_string(),
            "60".to_string(),
            "-o".to_string(),
            staging_path.to_string_lossy().into_owned(),
            url,
        ],
        Duration::from_secs(65),
    )
    .await;

    match dl {
        Ok((true, _, _, _)) => {}
        Ok((false, code, _, stderr)) => {
            let _ = fs::remove_file(&staging_path);
            return Err(format!(
                "Failed to download cloudflared (curl exit {code}): {}",
                stderr.trim()
            ));
        }
        Err(e) => {
            let _ = fs::remove_file(&staging_path);
            return Err(format!("Failed to run curl to download cloudflared: {e}"));
        }
    }

    if is_tgz {
        let tar_res = exec_cmd_output(
            Path::new("tar"),
            &[
                "-xzf".to_string(),
                staging_path.to_string_lossy().into_owned(),
                "-C".to_string(),
                cache_dir.to_string_lossy().into_owned(),
                "--".to_string(),
                exe_name.to_string(),
            ],
            Duration::from_secs(20),
        )
        .await;
        let _ = fs::remove_file(&staging_path);
        match tar_res {
            Ok((true, _, _, _)) => {}
            _ => return Err("Failed to extract cloudflared archive.".to_string()),
        }
    } else {
        if let Err(e) = fs::rename(&staging_path, &final_path) {
            let _ = fs::remove_file(&staging_path);
            return Err(format!("Failed to install cloudflared binary: {e}"));
        }
    }

    if !is_valid_binary(&final_path) {
        return Err("Downloaded cloudflared binary is invalid or empty.".to_string());
    }

    if let Some(cb) = &on_status {
        cb("Cloudflared tunnel binary installed successfully.".to_string());
    }

    Ok(final_path)
}

enum HealthProbeOutcome {
    Ok,
    AuthRejected(u16),
    Failed(String),
}

async fn probe_tunnel_status_url(
    client: &reqwest::Client,
    url: &str,
    auth_token: &str,
    timeout: Duration,
) -> HealthProbeOutcome {
    let mut req = client
        .get(url)
        .header("X-Bridge-Health-Probe", "1")
        .timeout(timeout);
    if !auth_token.is_empty() {
        req = req.header("Authorization", format!("Bearer {auth_token}"));
    }
    match req.send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            if resp.status().is_success() {
                HealthProbeOutcome::Ok
            } else if code == 401 || code == 403 {
                HealthProbeOutcome::AuthRejected(code)
            } else {
                HealthProbeOutcome::Failed(format!("HTTP {code}"))
            }
        }
        Err(err) => HealthProbeOutcome::Failed(err.to_string()),
    }
}

async fn wait_health_interval(
    stopped: &AtomicBool,
    attempt_done: Option<&AtomicBool>,
    health_interval_sec: &AtomicU32,
    override_delay_sec: Option<u32>,
) -> bool {
    let mut waited_ms: u64 = 0;
    loop {
        if stopped.load(Ordering::SeqCst)
            || attempt_done.map(|a| a.load(Ordering::SeqCst)).unwrap_or(false)
        {
            return false;
        }
        let configured = health_interval_sec.load(Ordering::Relaxed);
        if configured == 0 {
            waited_ms = 0;
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        let target_sec = match override_delay_sec {
            Some(ov) => configured.min(ov).max(1),
            None => configured.max(5),
        };
        let target_ms = u64::from(target_sec) * 1000;
        if waited_ms >= target_ms {
            return true;
        }
        let step_ms = (target_ms - waited_ms).min(1000);
        tokio::time::sleep(Duration::from_millis(step_ms)).await;
        waited_ms = waited_ms.saturating_add(step_ms);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_cloudflare_tunnel(
    rt_handle: &tokio::runtime::Handle,
    cloudflared_bin: PathBuf,
    local_port: u16,
    use_named_tunnel: bool,
    tunnel_token: String,
    fixed_public_url: String,
    auth_token_fn: Arc<dyn Fn() -> String + Send + Sync>,
    health_interval_sec: Arc<AtomicU32>,
    cb: TunnelCallback,
) -> ActiveTunnel {
    let stopped = Arc::new(AtomicBool::new(false));
    let child_pid: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));

    let stopped_task = Arc::clone(&stopped);
    let pid_task = Arc::clone(&child_pid);

    rt_handle.spawn(async move {
        let mut attempt: u32 = 0;
        let http_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        while !stopped_task.load(Ordering::SeqCst) {
            attempt = attempt.saturating_add(1);
            cb(TunnelCallbackEvent::State {
                status: if attempt == 1 {
                    "connecting".to_string()
                } else {
                    "reconnecting".to_string()
                },
                url: None,
                error: None,
                action_url: None,
            });

            let mut cmd = TokioCommand::new(&cloudflared_bin);
            cmd.env_remove("TUNNEL_TOKEN")
                .env_remove("TUNNEL_TOKEN_FILE")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            #[cfg(target_os = "windows")]
            cmd.creation_flags(CREATE_NO_WINDOW);
            #[cfg(unix)]
            cmd.process_group(0);

            if use_named_tunnel && !tunnel_token.trim().is_empty() {
                cmd.env("TUNNEL_TOKEN", tunnel_token.trim())
                    .args(["tunnel", "--no-autoupdate", "run"]);
            } else {
                cmd.args([
                    "tunnel",
                    "--no-autoupdate",
                    "--url",
                    &format!("http://127.0.0.1:{local_port}"),
                ]);
            }

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let msg = format!("Failed to spawn cloudflared: {e}");
                    cb(TunnelCallbackEvent::Log {
                        level: "error".to_string(),
                        message: msg.clone(),
                    });
                    cb(TunnelCallbackEvent::State {
                        status: "error".to_string(),
                        url: None,
                        error: Some(msg),
                        action_url: None,
                    });
                    break;
                }
            };

            let current_child_pid = child.id();
            if let Ok(mut g) = pid_task.lock() {
                *g = current_child_pid;
            }

            let announced = Arc::new(AtomicBool::new(false));
            let active_url_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let attempt_done = Arc::new(AtomicBool::new(false));
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let spawn_reader = |stream: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                                cb_r: TunnelCallback,
                                ann: Arc<AtomicBool>,
                                url_slot: Arc<Mutex<Option<String>>>,
                                fixed_url: String,
                                named: bool| {
                tokio::spawn(async move {
                    let mut lines = BufReader::new(stream).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if !ann.load(Ordering::SeqCst) {
                            if let Some(url) = extract_trycloudflare_url(trimmed) {
                                ann.store(true, Ordering::SeqCst);
                                if let Ok(mut g) = url_slot.lock() {
                                    *g = Some(url.clone());
                                }
                                cb_r(TunnelCallbackEvent::Log {
                                    level: "info".to_string(),
                                    message: format!("Cloudflare quick tunnel online: {url}"),
                                });
                                cb_r(TunnelCallbackEvent::State {
                                    status: "online".to_string(),
                                    url: Some(url.clone()),
                                    error: Some(String::new()),
                                    action_url: None,
                                });
                                cb_r(TunnelCallbackEvent::Ready { url });
                            } else if named
                                && trimmed
                                    .to_ascii_lowercase()
                                    .contains("registered tunnel connection")
                                && !fixed_url.is_empty()
                            {
                                ann.store(true, Ordering::SeqCst);
                                if let Ok(mut g) = url_slot.lock() {
                                    *g = Some(fixed_url.clone());
                                }
                                cb_r(TunnelCallbackEvent::State {
                                    status: "online".to_string(),
                                    url: Some(fixed_url.clone()),
                                    error: Some(String::new()),
                                    action_url: None,
                                });
                                cb_r(TunnelCallbackEvent::Ready {
                                    url: fixed_url.clone(),
                                });
                            }
                        }
                    }
                })
            };

            if let Some(s) = stdout {
                spawn_reader(
                    Box::new(s),
                    Arc::clone(&cb),
                    Arc::clone(&announced),
                    Arc::clone(&active_url_slot),
                    fixed_public_url.clone(),
                    use_named_tunnel,
                );
            }
            if let Some(s) = stderr {
                spawn_reader(
                    Box::new(s),
                    Arc::clone(&cb),
                    Arc::clone(&announced),
                    Arc::clone(&active_url_slot),
                    fixed_public_url.clone(),
                    use_named_tunnel,
                );
            }

            // Periodic remote + local health probe matching VizBridge tunnel-manager.js
            let probe_handle = {
                let stopped_p = Arc::clone(&stopped_task);
                let done_p = Arc::clone(&attempt_done);
                let url_p = Arc::clone(&active_url_slot);
                let interval_p = Arc::clone(&health_interval_sec);
                let token_fn_p = Arc::clone(&auth_token_fn);
                let cb_p = Arc::clone(&cb);
                let client_p = http_client.clone();
                tokio::spawn(async move {
                    let mut failures: u32 = 0;
                    loop {
                        let override_delay = if failures > 0 { Some(5) } else { None };
                        if !wait_health_interval(&stopped_p, Some(&done_p), &interval_p, override_delay).await {
                            break;
                        }
                        let public_url = url_p.lock().ok().and_then(|g| g.clone());
                        let Some(public_url) = public_url else {
                            continue;
                        };
                        let token = token_fn_p();
                        let remote_status_url = format!("{}/api/status", public_url.trim_end_matches('/'));
                        match probe_tunnel_status_url(
                            &client_p,
                            &remote_status_url,
                            &token,
                            Duration::from_secs(10),
                        )
                        .await
                        {
                            HealthProbeOutcome::Ok => {
                                failures = 0;
                            }
                            HealthProbeOutcome::AuthRejected(code) => {
                                failures = 0;
                                cb_p(TunnelCallbackEvent::Log {
                                    level: "warn".to_string(),
                                    message: format!(
                                        "Tunnel health probe got HTTP {code}; check auth token."
                                    ),
                                });
                            }
                            HealthProbeOutcome::Failed(detail) => {
                                if stopped_p.load(Ordering::SeqCst) || done_p.load(Ordering::SeqCst) {
                                    break;
                                }
                                // Confirm local MCP server is healthy before blaming the tunnel.
                                let local_url = format!("http://127.0.0.1:{local_port}/api/status");
                                match probe_tunnel_status_url(
                                    &client_p,
                                    &local_url,
                                    &token,
                                    Duration::from_secs(4),
                                )
                                .await
                                {
                                    HealthProbeOutcome::Ok => {
                                        failures = failures.saturating_add(1);
                                        if failures < 2 {
                                            cb_p(TunnelCallbackEvent::Log {
                                                level: "warn".to_string(),
                                                message: format!(
                                                    "Public tunnel probe failed ({detail}); confirming shortly..."
                                                ),
                                            });
                                        } else {
                                            cb_p(TunnelCallbackEvent::Log {
                                                level: "warn".to_string(),
                                                message: format!(
                                                    "Public link failed health check ({detail}); reconnecting tunnel..."
                                                ),
                                            });
                                            if let Some(pid) = current_child_pid {
                                                kill_pid_tree(pid);
                                            }
                                            break;
                                        }
                                    }
                                    HealthProbeOutcome::AuthRejected(_) => {}
                                    HealthProbeOutcome::Failed(local_err) => {
                                        cb_p(TunnelCallbackEvent::Log {
                                            level: "info".to_string(),
                                            message: format!(
                                                "Tunnel health probe skipped: local MCP server not responding ({local_err})."
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                    }
                })
            };

            let status = child.wait().await;
            attempt_done.store(true, Ordering::SeqCst);
            probe_handle.abort();
            if let Ok(mut g) = pid_task.lock() {
                *g = None;
            }
            if stopped_task.load(Ordering::SeqCst) {
                break;
            }
            if announced.load(Ordering::SeqCst) {
                attempt = 0;
            }
            let delay = compute_tunnel_backoff_ms(attempt);
            let code_str = status
                .ok()
                .and_then(|s| s.code())
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".to_string());
            cb(TunnelCallbackEvent::Log {
                level: "warn".to_string(),
                message: format!("Cloudflare tunnel exited ({code_str}); reconnecting in {delay}ms..."),
            });
            cb(TunnelCallbackEvent::State {
                status: "reconnecting".to_string(),
                url: None,
                error: None,
                action_url: None,
            });
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    });

    ActiveTunnel {
        stopped,
        child_pid,
        tailscale_off: None,
    }
}

fn is_tailscale_cgnat_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    // Tailscale CGNAT range 100.64.0.0/10
    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    is_cgnat || ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified()
}

pub fn parse_doh_a_records(json_text: &str) -> Vec<std::net::Ipv4Addr> {
    let Ok(val) = serde_json::from_str::<Value>(json_text) else {
        return Vec::new();
    };
    let Some(answers) = val.get("Answer").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut ips = Vec::new();
    for ans in answers {
        if ans.get("type").and_then(Value::as_u64) != Some(1) {
            continue;
        }
        let Some(data) = ans.get("data").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(ip) = data.trim().parse::<std::net::Ipv4Addr>() {
            if !is_tailscale_cgnat_or_private_ipv4(ip) && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    ips
}

async fn resolve_public_ipv4_doh(domain: &str) -> Vec<std::net::Ipv4Addr> {
    let clean = domain.trim().trim_end_matches('.');
    if clean.is_empty() {
        return Vec::new();
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    else {
        return Vec::new();
    };
    let providers = [
        (
            format!("https://dns.google/resolve?name={clean}&type=A"),
            None,
        ),
        (
            format!("https://cloudflare-dns.com/dns-query?name={clean}&type=A"),
            Some("application/dns-json"),
        ),
    ];
    for (url, accept) in providers {
        let mut req = client.get(&url);
        if let Some(a) = accept {
            req = req.header("Accept", a);
        }
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(text) = resp.text().await {
                    let ips = parse_doh_a_records(&text);
                    if !ips.is_empty() {
                        return ips;
                    }
                }
            }
        }
    }
    Vec::new()
}

#[derive(Debug, Clone)]
enum FunnelPublicProbeOutcome {
    Unavailable,
    AuthRejected(u16),
    AllOk {
        total: usize,
    },
    Partial {
        ok: usize,
        total: usize,
        failed_ips: Vec<String>,
    },
    AllFailed {
        total: usize,
        detail: String,
    },
}

async fn probe_tailscale_funnel_public(
    dns_name: &str,
    https_port: u16,
    path_prefix: &str,
    auth_token: &str,
) -> FunnelPublicProbeOutcome {
    let clean_dns = dns_name.trim().trim_end_matches('.');
    if clean_dns.is_empty() {
        return FunnelPublicProbeOutcome::Unavailable;
    }
    let port = if https_port == 0 { 443 } else { https_port };
    let ips = resolve_public_ipv4_doh(clean_dns).await;
    if ips.is_empty() {
        return FunnelPublicProbeOutcome::Unavailable;
    }
    let base = build_tailscale_public_url_with_path(clean_dns, port, path_prefix);
    let url = format!("{base}/mcp");
    let mut ok_count = 0usize;
    let mut failed_ips = Vec::new();
    let mut last_err = String::new();
    let tested = ips.into_iter().take(4).collect::<Vec<_>>();
    let total = tested.len();

    for ip in tested {
        let socket_addr = std::net::SocketAddr::V4(std::net::SocketAddrV4::new(ip, port));
        let Ok(client) = reqwest::Client::builder()
            .resolve(clean_dns, socket_addr)
            .timeout(Duration::from_secs(7))
            .build()
        else {
            failed_ips.push(ip.to_string());
            last_err = "HTTP client build failed".to_string();
            continue;
        };
        let mut req = client.get(&url).header("X-Bridge-Health-Probe", "1");
        if !auth_token.is_empty() {
            req = req.header("Authorization", format!("Bearer {auth_token}"));
        }
        match req.send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if (200..300).contains(&code) {
                    ok_count += 1;
                } else if code == 401 || code == 403 {
                    return FunnelPublicProbeOutcome::AuthRejected(code);
                } else {
                    failed_ips.push(ip.to_string());
                    last_err = format!("{ip}: HTTP {code}");
                }
            }
            Err(err) => {
                failed_ips.push(ip.to_string());
                last_err = format!("{ip}: {err}");
            }
        }
    }

    if ok_count == total {
        FunnelPublicProbeOutcome::AllOk { total }
    } else if ok_count > 0 {
        FunnelPublicProbeOutcome::Partial {
            ok: ok_count,
            total,
            failed_ips,
        }
    } else {
        FunnelPublicProbeOutcome::AllFailed {
            total,
            detail: last_err,
        }
    }
}

pub fn spawn_tailscale_tunnel(
    rt_handle: &tokio::runtime::Handle,
    tailscale_path_setting: Option<String>,
    local_port: u16,
    https_port: u16,
    path_prefix: String,
    health_interval_sec: Arc<AtomicU32>,
    auth_token_fn: Arc<dyn Fn() -> String + Send + Sync>,
    cb: TunnelCallback,
) -> ActiveTunnel {
    let stopped = Arc::new(AtomicBool::new(false));
    let child_pid = Arc::new(Mutex::new(None));
    let effective_port = if TAILSCALE_HTTPS_PORTS.contains(&https_port) {
        https_port
    } else {
        443
    };
    let clean_path = sanitize_tailscale_path(&path_prefix);
    let bin_opt = find_tailscale_binary(tailscale_path_setting.as_deref());
    let tailscale_off = bin_opt
        .clone()
        .map(|b| (b, effective_port, clean_path.clone()));

    let stopped_task = Arc::clone(&stopped);
    rt_handle.spawn(async move {
        cb(TunnelCallbackEvent::State {
            status: "connecting".to_string(),
            url: None,
            error: None,
            action_url: None,
        });
        cb(TunnelCallbackEvent::Log {
            level: "info".to_string(),
            message: format!(
                "Starting Tailscale Funnel (HTTPS :{effective_port}{clean_path} -> 127.0.0.1:{local_port})..."
            ),
        });

        let status = get_tailscale_status(tailscale_path_setting.as_deref()).await;
        if stopped_task.load(Ordering::SeqCst) {
            return;
        }
        if status.get("ok").and_then(Value::as_bool) != Some(true) {
            let err = status
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Tailscale is not connected.")
                .to_string();
            cb(TunnelCallbackEvent::Log {
                level: "error".to_string(),
                message: err.clone(),
            });
            cb(TunnelCallbackEvent::State {
                status: "error".to_string(),
                url: None,
                error: Some(err),
                action_url: None,
            });
            return;
        }

        let Some(bin) = bin_opt else {
            return;
        };
        let dns_name = status
            .get("dnsName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        cleanup_stale_tailscale_funnel_paths(
            &bin,
            &dns_name,
            effective_port,
            local_port,
            &clean_path,
        )
        .await;
        if stopped_task.load(Ordering::SeqCst) {
            return;
        }

        let funnel_args = build_tailscale_funnel_args(effective_port, local_port, &clean_path);
        let funnel_res = exec_cmd_output(&bin, &funnel_args, Duration::from_secs(25)).await;
        if stopped_task.load(Ordering::SeqCst) {
            return;
        }

        match funnel_res {
            Ok((true, _, stdout, stderr)) => {
                let combined = format!("{stdout}\n{stderr}").trim().to_string();
                for line in combined.lines() {
                    if !line.trim().is_empty() {
                        cb(TunnelCallbackEvent::Log {
                            level: "info".to_string(),
                            message: line.trim().to_string(),
                        });
                    }
                }
                let mut active_url =
                    build_tailscale_public_url_with_path(&dns_name, effective_port, &clean_path);
                cb(TunnelCallbackEvent::State {
                    status: "online".to_string(),
                    url: Some(active_url.clone()),
                    error: Some(String::new()),
                    action_url: Some(String::new()),
                });
                cb(TunnelCallbackEvent::Ready {
                    url: active_url.clone(),
                });

                if let Ok((true, _, st_out, _)) = exec_cmd_output(
                    &bin,
                    &[
                        "funnel".to_string(),
                        "status".to_string(),
                        "--json".to_string(),
                    ],
                    Duration::from_secs(8),
                )
                .await
                {
                    if let Ok(st_json) = serde_json::from_str::<Value>(&st_out) {
                        let stale_hosts = find_stale_tailscale_hostnames(&st_json, &dns_name);
                        if !stale_hosts.is_empty() {
                            cb(TunnelCallbackEvent::Log {
                                level: "warn".to_string(),
                                message: format!(
                                    "Stale Tailscale Funnel entries found for old hostname(s): {} — run `tailscale serve reset` if you want to clear them.",
                                    stale_hosts.join(", ")
                                ),
                            });
                        }
                    }
                }

                // Periodic local + public DoH Funnel health check driven by Settings.tunnelHealthIntervalSec (0 = paused)
                let mut consecutive_public_failures: u32 = 0;
                let mut last_partial_warn_key = String::new();
                while wait_health_interval(&stopped_task, None, &health_interval_sec, None).await {
                    let st = get_tailscale_status(tailscale_path_setting.as_deref()).await;
                    if stopped_task.load(Ordering::SeqCst) {
                        break;
                    }
                    if st.get("ok").and_then(Value::as_bool) != Some(true) {
                        consecutive_public_failures = 0;
                        let err = st
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Tailscale health check failed")
                            .to_string();
                        cb(TunnelCallbackEvent::State {
                            status: "reconnecting".to_string(),
                            url: None,
                            error: Some(err),
                            action_url: None,
                        });
                        continue;
                    }

                    let current_dns = st
                        .get("dnsName")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&dns_name)
                        .to_string();
                    let latest = build_tailscale_public_url_with_path(
                        &current_dns,
                        effective_port,
                        &clean_path,
                    );
                    if !latest.is_empty() && latest != active_url {
                        active_url = latest.clone();
                        cb(TunnelCallbackEvent::Ready { url: latest });
                    }

                    let auth_tok = auth_token_fn();
                    match probe_tailscale_funnel_public(
                        &current_dns,
                        effective_port,
                        &clean_path,
                        &auth_tok,
                    )
                    .await
                    {
                        FunnelPublicProbeOutcome::AllOk { total } => {
                            if consecutive_public_failures > 0 || !last_partial_warn_key.is_empty()
                            {
                                cb(TunnelCallbackEvent::Log {
                                    level: "info".to_string(),
                                    message: format!(
                                        "Tailscale Funnel public ingress recovered ({total}/{total} IPs reachable)."
                                    ),
                                });
                            }
                            consecutive_public_failures = 0;
                            last_partial_warn_key.clear();
                            cb(TunnelCallbackEvent::State {
                                status: "online".to_string(),
                                url: Some(active_url.clone()),
                                error: Some(String::new()),
                                action_url: None,
                            });
                        }
                        FunnelPublicProbeOutcome::Unavailable => {
                            cb(TunnelCallbackEvent::State {
                                status: "online".to_string(),
                                url: Some(active_url.clone()),
                                error: Some(String::new()),
                                action_url: None,
                            });
                        }
                        FunnelPublicProbeOutcome::AuthRejected(code) => {
                            consecutive_public_failures = 0;
                            cb(TunnelCallbackEvent::Log {
                                level: "warn".to_string(),
                                message: format!(
                                    "Tailscale Funnel health probe got HTTP {code}; check auth token."
                                ),
                            });
                        }
                        FunnelPublicProbeOutcome::Partial {
                            ok,
                            total,
                            failed_ips,
                        } => {
                            consecutive_public_failures = 0;
                            let key = failed_ips.join(",");
                            if key != last_partial_warn_key {
                                last_partial_warn_key = key.clone();
                                cb(TunnelCallbackEvent::Log {
                                    level: "warn".to_string(),
                                    message: format!(
                                        "Tailscale Funnel partially degraded ({ok}/{total} public IPs reachable; failing: {key})."
                                    ),
                                });
                            }
                            cb(TunnelCallbackEvent::State {
                                status: "online".to_string(),
                                url: Some(active_url.clone()),
                                error: Some(format!(
                                    "Funnel degraded ({ok}/{total} IPs reachable; failing: {key})"
                                )),
                                action_url: None,
                            });
                        }
                        FunnelPublicProbeOutcome::AllFailed { total, detail } => {
                            let local_url = format!("http://127.0.0.1:{local_port}/mcp");
                            let local_client = reqwest::Client::builder()
                                .timeout(Duration::from_secs(5))
                                .build()
                                .unwrap_or_default();
                            match probe_tunnel_status_url(
                                &local_client,
                                &auth_tok,
                                &local_url,
                                Duration::from_secs(5),
                            )
                            .await
                            {
                                HealthProbeOutcome::Ok => {
                                    consecutive_public_failures =
                                        consecutive_public_failures.saturating_add(1);
                                    if consecutive_public_failures < 2 {
                                        cb(TunnelCallbackEvent::Log {
                                            level: "warn".to_string(),
                                            message: format!(
                                                "Public Tailscale Funnel probe failed (0/{total} IPs reachable; {detail}); confirming shortly..."
                                            ),
                                        });
                                    } else {
                                        consecutive_public_failures = 0;
                                        cb(TunnelCallbackEvent::Log {
                                            level: "warn".to_string(),
                                            message: format!(
                                                "Public Tailscale Funnel unreachable ({detail}); re-applying Funnel configuration..."
                                            ),
                                        });
                                        cb(TunnelCallbackEvent::State {
                                            status: "reconnecting".to_string(),
                                            url: None,
                                            error: Some(format!(
                                                "Public Funnel unreachable ({detail})"
                                            )),
                                            action_url: None,
                                        });
                                        let off_args = build_tailscale_funnel_off_args(
                                            effective_port,
                                            &clean_path,
                                        );
                                        let _ = exec_cmd_output(
                                            &bin,
                                            &off_args,
                                            Duration::from_secs(8),
                                        )
                                        .await;
                                        let on_args = build_tailscale_funnel_args(
                                            effective_port,
                                            local_port,
                                            &clean_path,
                                        );
                                        match exec_cmd_output(
                                            &bin,
                                            &on_args,
                                            Duration::from_secs(25),
                                        )
                                        .await
                                        {
                                            Ok((true, _, _, _)) => {
                                                cb(TunnelCallbackEvent::Log {
                                                    level: "info".to_string(),
                                                    message: "Tailscale Funnel re-applied successfully."
                                                        .to_string(),
                                                });
                                                cb(TunnelCallbackEvent::State {
                                                    status: "online".to_string(),
                                                    url: Some(active_url.clone()),
                                                    error: Some(String::new()),
                                                    action_url: None,
                                                });
                                            }
                                            Ok((false, code, _, stderr)) => {
                                                cb(TunnelCallbackEvent::Log {
                                                    level: "error".to_string(),
                                                    message: format!(
                                                        "Tailscale Funnel re-apply failed (exit {code}): {}",
                                                        stderr.trim()
                                                    ),
                                                });
                                            }
                                            Err(e) => {
                                                cb(TunnelCallbackEvent::Log {
                                                    level: "error".to_string(),
                                                    message: format!(
                                                        "Tailscale Funnel re-apply error: {e}"
                                                    ),
                                                });
                                            }
                                        }
                                    }
                                }
                                HealthProbeOutcome::AuthRejected(_) => {}
                                HealthProbeOutcome::Failed(local_err) => {
                                    consecutive_public_failures = 0;
                                    cb(TunnelCallbackEvent::Log {
                                        level: "info".to_string(),
                                        message: format!(
                                            "Tailscale Funnel health probe skipped: local MCP server not responding ({local_err})."
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            Ok((false, code, stdout, stderr)) => {
                let combined = format!("{stdout}\n{stderr}").trim().to_string();
                let action_url = extract_tailscale_action_url(&combined);
                let msg = if combined.is_empty() {
                    format!("tailscale funnel exited with code {code}")
                } else {
                    combined
                };
                cb(TunnelCallbackEvent::Log {
                    level: "error".to_string(),
                    message: format!("Tailscale Funnel error: {msg}"),
                });
                cb(TunnelCallbackEvent::State {
                    status: "error".to_string(),
                    url: None,
                    error: Some(msg),
                    action_url: Some(action_url),
                });
            }
            Err(e) => {
                cb(TunnelCallbackEvent::State {
                    status: "error".to_string(),
                    url: None,
                    error: Some(e),
                    action_url: None,
                });
            }
        }
    });

    ActiveTunnel {
        stopped,
        child_pid,
        tailscale_off,
    }
}

fn kill_pid_tree(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let group_ok = std::process::Command::new("kill")
            .args(["-TERM", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !group_ok {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_trycloudflare_and_tailscale_urls() {
        let log = "INF |  https://quiet-river-91ab.trycloudflare.com  |";
        assert_eq!(
            extract_trycloudflare_url(log).as_deref(),
            Some("https://quiet-river-91ab.trycloudflare.com")
        );
        assert!(extract_trycloudflare_url("https://example.com").is_none());

        let ts = "Funnel is not enabled. Visit https://login.tailscale.com/f/funnel?node=abc123 to enable.";
        assert_eq!(
            extract_tailscale_action_url(ts),
            "https://login.tailscale.com/f/funnel?node=abc123"
        );
    }

    #[test]
    fn sanitizes_tailscale_hostnames_and_builds_urls() {
        assert_eq!(sanitize_tailscale_hostname("My_Host 01!!"), "my-host-01");
        assert_eq!(sanitize_tailscale_hostname("a"), "");
        assert_eq!(
            build_tailscale_public_url("my-pc.tailnet.ts.net.", 443),
            "https://my-pc.tailnet.ts.net"
        );
        assert_eq!(
            build_tailscale_public_url("my-pc.tailnet.ts.net", 8443),
            "https://my-pc.tailnet.ts.net:8443"
        );
        assert_eq!(
            build_tailscale_public_url_with_path("my-pc.tailnet.ts.net.", 443, "/a1b2c3d4"),
            "https://my-pc.tailnet.ts.net/a1b2c3d4"
        );
        assert_eq!(
            build_tailscale_public_url_with_path("my-pc.tailnet.ts.net", 8443, "foo-bar/"),
            "https://my-pc.tailnet.ts.net:8443/foo-bar"
        );
        assert_eq!(sanitize_tailscale_path(""), "");
        assert_eq!(sanitize_tailscale_path("///"), "");
        assert_eq!(sanitize_tailscale_path("/AbC_12!"), "/abc_12");
        assert_eq!(sanitize_tailscale_path("../secret"), "/secret");
        let gen = generate_random_tailscale_path();
        assert!(gen.starts_with('/') && gen.len() == 9, "{gen}");

        assert_eq!(
            build_tailscale_funnel_args(443, 3742, ""),
            vec!["funnel", "--bg", "--https=443", "http://127.0.0.1:3742"]
        );
        assert_eq!(
            build_tailscale_funnel_args(443, 3742, "/a1b2c3d4"),
            vec![
                "funnel",
                "--bg",
                "--https=443",
                "--set-path=/a1b2c3d4",
                "http://127.0.0.1:3742"
            ]
        );
        assert_eq!(
            build_tailscale_funnel_off_args(443, ""),
            vec!["funnel", "--https=443", "off"]
        );
        assert_eq!(
            build_tailscale_funnel_off_args(443, "/a1b2c3d4"),
            vec!["funnel", "--https=443", "--set-path=/a1b2c3d4", "off"]
        );

        let status = json!({
            "Web": {
                "reytr-pc.tailnet.ts.net:443": {
                    "Handlers": {
                        "/": { "Proxy": "http://127.0.0.1:3742" },
                        "/old11111": { "Proxy": "http://127.0.0.1:3742/" },
                        "/new22222": { "Proxy": "http://127.0.0.1:3742" },
                        "/other": { "Proxy": "http://127.0.0.1:9999" }
                    }
                },
                "reytr-pc.tailnet.ts.net:4173": {
                    "Handlers": {
                        "/": { "Proxy": "http://127.0.0.1:4173" }
                    }
                }
            }
        });
        assert_eq!(
            find_stale_tailscale_paths(&status, "reytr-pc.tailnet.ts.net.", 443, 3742, "/new22222"),
            vec!["/".to_string(), "/old11111".to_string()]
        );
        assert_eq!(compute_tunnel_backoff_ms(1), 1000);
        assert_eq!(compute_tunnel_backoff_ms(6), 30000);
    }

    #[test]
    fn parses_doh_a_records_and_filters_tailscale_ips() {
        let sample = json!({
            "Status": 0,
            "Answer": [
                { "name": "latch-74b1e3.tailf7ebe6.ts.net.", "type": 1, "data": "103.84.155.217" },
                { "name": "latch-74b1e3.tailf7ebe6.ts.net.", "type": 1, "data": "100.74.104.18" },
                { "name": "latch-74b1e3.tailf7ebe6.ts.net.", "type": 1, "data": "103.84.155.153" },
                { "name": "latch-74b1e3.tailf7ebe6.ts.net.", "type": 5, "data": "cname.example.com." }
            ]
        })
        .to_string();
        assert_eq!(
            parse_doh_a_records(&sample),
            vec![
                std::net::Ipv4Addr::new(103, 84, 155, 217),
                std::net::Ipv4Addr::new(103, 84, 155, 153),
            ]
        );
    }

    #[test]
    fn finds_stale_tailscale_hostnames_and_host_funnel_ports() {
        let status = json!({
            "Web": {
                "latch-74b1e3.tailf7ebe6.ts.net:443": { "Handlers": {} },
                "reytr-pc.tailf7ebe6.ts.net:4173": { "Handlers": {} },
                "vb-b058d0.tailf7ebe6.ts.net:443": { "Handlers": {} }
            },
            "AllowFunnel": {
                "latch-74b1e3.tailf7ebe6.ts.net:443": true,
                "reytr-pc.tailf7ebe6.ts.net:443": true,
                "reytr-pc.tailf7ebe6.ts.net:8443": true,
                "vb-3dfea3.tailf7ebe6.ts.net:443": false
            }
        });
        assert_eq!(
            find_tailscale_funnel_ports_for_host(&status, "reytr-pc.tailf7ebe6.ts.net."),
            vec![443, 8443]
        );
        assert_eq!(
            find_stale_tailscale_hostnames(&status, "latch-74b1e3.tailf7ebe6.ts.net."),
            vec![
                "reytr-pc.tailf7ebe6.ts.net".to_string(),
                "vb-3dfea3.tailf7ebe6.ts.net".to_string(),
                "vb-b058d0.tailf7ebe6.ts.net".to_string(),
            ]
        );
    }
}
