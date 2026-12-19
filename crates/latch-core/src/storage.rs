use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const GIT_CACHE_TTL_MS: u64 = 30_000;
const GIT_PROBE_TIMEOUT_MS: u64 = 5_000;

struct GitCacheEntry {
    checked_at_ms: u64,
    value: Value,
}

fn git_status_cache() -> &'static Mutex<HashMap<String, GitCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, GitCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn git_inflight_set() -> &'static Mutex<HashSet<String>> {
    static INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

struct GitInflightGuard(String);

impl Drop for GitInflightGuard {
    fn drop(&mut self) {
        let mut inflight = git_inflight_set()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        inflight.remove(&self.0);
    }
}

fn run_git_probe_with_timeout(dir: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    #[cfg(target_os = "windows")]
                    {
                        let _ = Command::new("taskkill")
                            .args(["/PID", &pid.to_string(), "/T", "/F"])
                            .creation_flags(CREATE_NO_WINDOW)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    }
                    #[cfg(not(target_os = "windows"))]
                    let _ = pid;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let bytes = reader.join().unwrap_or_default();
    let st = status?;
    if !st.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn probe_folder_git_status(folder: &str) -> Value {
    let dir = PathBuf::from(resolve_path_string(folder));
    if !dir.is_dir() {
        return json!({ "isRepo": false, "branch": "", "dirtyCount": 0 });
    }
    let timeout = Duration::from_millis(GIT_PROBE_TIMEOUT_MS);
    let Some(rev_out) = run_git_probe_with_timeout(&dir, &["rev-parse", "--abbrev-ref", "HEAD"], timeout) else {
        return json!({ "isRepo": false, "branch": "", "dirtyCount": 0 });
    };
    let branch = rev_out.trim().to_string();
    if branch.is_empty() {
        return json!({ "isRepo": false, "branch": "", "dirtyCount": 0 });
    }

    let dirty_count = run_git_probe_with_timeout(&dir, &["status", "--porcelain"], timeout)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);

    json!({
        "isRepo": true,
        "branch": branch,
        "dirtyCount": dirty_count
    })
}

pub fn get_cached_folder_git(folder: &str) -> Value {
    let key = resolve_path_string(folder).to_lowercase();
    let cache = git_status_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache.get(&key) {
        return entry.value.clone();
    }
    json!({ "isRepo": false, "branch": "", "dirtyCount": 0 })
}

pub fn get_cached_folder_git_map(folders: &[String]) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let cache = git_status_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for f in folders {
        let key = resolve_path_string(f).to_lowercase();
        if let Some(entry) = cache.get(&key) {
            out.insert(f.clone(), entry.value.clone());
        }
    }
    out
}

/// Refreshes stale/uncached folder git statuses synchronously (call from a blocking thread).
/// Returns `true` if any folder's git status changed compared to the previous cached value.
pub fn refresh_folder_git_cache(folders: &[String], force: bool) -> bool {
    let now = unix_ms();
    let mut to_probe: Vec<(GitInflightGuard, String)> = Vec::new();
    {
        let cache = git_status_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut inflight = git_inflight_set()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for f in folders {
            if f.trim().is_empty() {
                continue;
            }
            let key = resolve_path_string(f).to_lowercase();
            let stale = force
                || cache
                    .get(&key)
                    .map(|e| now.saturating_sub(e.checked_at_ms) >= GIT_CACHE_TTL_MS)
                    .unwrap_or(true);
            if stale && inflight.insert(key.clone()) {
                to_probe.push((GitInflightGuard(key), f.clone()));
            }
        }
    }

    let mut changed = false;
    for (guard, folder) in to_probe {
        let val = probe_folder_git_status(&folder);
        let checked_at_ms = unix_ms();
        {
            let mut cache = git_status_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let prev = cache.get(&guard.0).map(|e| &e.value);
            if prev != Some(&val) {
                changed = true;
            }
            cache.insert(
                guard.0.clone(),
                GitCacheEntry {
                    checked_at_ms,
                    value: val,
                },
            );
        }
        drop(guard);
    }
    changed
}

use serde_json::{json, Value};

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).expect("OS cryptographic RNG (getrandom) unavailable");
    buf
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn generate_auth_token() -> String {
    hex_encode(&random_bytes(24))
}

pub fn generate_uuid_v4() -> String {
    let mut b = random_bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex_encode(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

pub fn generate_conversation_id(existing: &HashSet<String>) -> String {
    for _ in 0..32 {
        let cand = format!("CONV-{}", hex_encode(&random_bytes(2)).to_ascii_uppercase());
        if !existing.contains(&cand) {
            return cand;
        }
    }
    format!("CONV-{}", hex_encode(&random_bytes(3)).to_ascii_uppercase())
}

pub fn new_checkpoint_id(now_ms: u64) -> String {
    let secs = now_ms / 1000;
    let suffix = hex_encode(&random_bytes(2));
    format!("{secs}-{suffix}")
}

/// Pure-Rust SHA-256 matching Node's `crypto.createHash('sha256')`.
pub fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

pub fn hash_root_dir(root: &str) -> String {
    let lower = root.to_lowercase();
    sha256_hex(lower.as_bytes())[..16].to_string()
}

pub fn resolve_latch_home() -> PathBuf {
    if let Ok(custom) = std::env::var("LATCH_HOME_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".latch")
}

pub fn resolve_legacy_home() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .ok()?;
    Some(home.join(".vizbridge"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated: bool,
    pub copied_files: usize,
    pub source_dir: Option<PathBuf>,
}

fn copy_dir_non_destructive(src: &Path, dst: &Path) -> usize {
    if !src.is_dir() {
        return 0;
    }
    if fs::create_dir_all(dst).is_err() {
        return 0;
    }
    let mut copied = 0usize;
    let Ok(entries) = fs::read_dir(src) else {
        return 0;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            copied += copy_dir_non_destructive(&src_path, &dst_path);
        } else if ft.is_file() && !dst_path.exists() && fs::copy(&src_path, &dst_path).is_ok() {
            copied += 1;
        }
    }
    copied
}

/// One-time, non-destructive migration from `~/.vizbridge` into `~/.latch`.
/// Copies settings (upgrading the default `"VizBridge"` brand title to `"Latch"`),
/// instances, conversations, archives, rollback snapshots, context checkpoints,
/// OAuth tokens, LAN sessions, and user skills without modifying `~/.vizbridge`.
pub fn migrate_legacy_home_if_needed(
    target_home: &Path,
    legacy_override: Option<&Path>,
) -> MigrationReport {
    let marker = target_home.join(".migrated-from-legacy");
    if marker.is_file()
        || target_home.join("gui-settings.json").is_file()
        || target_home.join("gui-instances.json").is_file()
    {
        return MigrationReport::default();
    }

    let legacy_owned;
    let legacy = match legacy_override {
        Some(p) => p,
        None => match resolve_legacy_home() {
            Some(p) => {
                legacy_owned = p;
                legacy_owned.as_path()
            }
            None => return MigrationReport::default(),
        },
    };
    if !legacy.is_dir() || legacy == target_home {
        return MigrationReport::default();
    }

    let has_data = legacy.join("gui-settings.json").is_file()
        || legacy.join("gui-instances.json").is_file()
        || legacy.join("context").is_dir()
        || legacy.join("gui-conversations").is_dir();
    if !has_data {
        return MigrationReport::default();
    }

    if fs::create_dir_all(target_home).is_err() {
        return MigrationReport::default();
    }

    let mut copied = 0usize;

    // 1. Copy gui-settings.json while upgrading default brandTitle "VizBridge" -> "Latch"
    let legacy_settings = legacy.join("gui-settings.json");
    let target_settings = target_home.join("gui-settings.json");
    if legacy_settings.is_file() && !target_settings.exists() {
        if let Ok(raw) = fs::read_to_string(&legacy_settings) {
            let trimmed = raw.trim_start_matches('\u{feff}');
            if let Ok(mut val) = serde_json::from_str::<Value>(trimmed) {
                if let Some(obj) = val.as_object_mut() {
                    if obj
                        .get("brandTitle")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().eq_ignore_ascii_case("vizbridge"))
                        .unwrap_or(false)
                    {
                        obj.insert("brandTitle".to_string(), json!("Latch"));
                    }
                }
                if let Ok(out) = serde_json::to_string_pretty(&val) {
                    if fs::write(&target_settings, out).is_ok() {
                        copied += 1;
                    }
                }
            } else if fs::copy(&legacy_settings, &target_settings).is_ok() {
                copied += 1;
            }
        }
    }

    // 2. Copy top-level JSON data files (non-destructively)
    for file_name in [
        "gui-instances.json",
        "gui-archived-conversations.json",
        "mcp-oauth-tokens.json",
        "lan-sessions.json",
        "settings.json",
        "archived-conversations.json",
    ] {
        let src_f = legacy.join(file_name);
        let dst_f = target_home.join(file_name);
        if src_f.is_file() && !dst_f.exists() && fs::copy(&src_f, &dst_f).is_ok() {
            copied += 1;
        }
    }

    // 3. Copy state & memory directories (skip trash/, logs/, chrome-extension/)
    for dir_name in [
        "gui-conversations",
        "gui-snapshots",
        "gui-history",
        "context",
        "skills",
    ] {
        copied += copy_dir_non_destructive(&legacy.join(dir_name), &target_home.join(dir_name));
    }

    let marker_payload = json!({
        "migratedAt": unix_ms(),
        "source": legacy.to_string_lossy(),
        "copiedFiles": copied
    });
    let _ = fs::write(
        &marker,
        serde_json::to_string_pretty(&marker_payload).unwrap_or_else(|_| "{}".to_string()),
    );

    MigrationReport {
        migrated: true,
        copied_files: copied,
        source_dir: Some(legacy.to_path_buf()),
    }
}

pub fn resolve_path_string(raw: &str) -> String {
    let p = Path::new(raw);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p.to_path_buf()
    };
    normalize_path_lexical(&abs).to_string_lossy().into_owned()
}

fn normalize_path_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn is_port_available(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub fn find_free_port(reserved: &HashSet<u16>, base_port: u16) -> u16 {
    let start = if base_port >= 1024 { base_port } else { 3737 };
    for offset in 0..2000u16 {
        let Some(cand) = start.checked_add(offset) else {
            break;
        };
        if reserved.contains(&cand) {
            continue;
        }
        if is_port_available(cand) {
            return cand;
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
        .unwrap_or(start)
}

pub fn sanitize_instance_name(project_dir: &str, existing_names: &[String]) -> String {
    let base = Path::new(project_dir)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Latch".to_string());
    let lower_set: HashSet<String> = existing_names.iter().map(|s| s.to_lowercase()).collect();
    if !lower_set.contains(&base.to_lowercase()) {
        return base;
    }
    for n in 2..1000 {
        let cand = format!("{base} ({n})");
        if !lower_set.contains(&cand.to_lowercase()) {
            return cand;
        }
    }
    format!("{base}-{}", hex_encode(&random_bytes(2)))
}

pub fn context_dir_for(context_store_dir: &Path, folder_path: &str) -> PathBuf {
    let resolved = resolve_path_string(folder_path);
    context_store_dir.join(hash_root_dir(&resolved))
}

fn parse_meta_from_markdown(id: &str, md: &str, fallback_folder: &str) -> Value {
    let mut title = String::new();
    let mut short_id = String::new();
    let mut conv_id = String::new();
    let mut folder = fallback_folder.to_string();
    let mut in_summary = false;
    let mut summary_lines: Vec<&str> = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("- Title:") {
            title = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("- Resume ID:") {
            short_id = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("- Conversation:") {
            conv_id = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("- Project:") {
            let p = rest.trim();
            if !p.is_empty() {
                folder = p.to_string();
            }
        } else if trimmed == "## Summary" {
            in_summary = true;
            continue;
        } else if in_summary && (trimmed.starts_with("## ") || trimmed == "---") {
            in_summary = false;
        } else if in_summary {
            summary_lines.push(line);
        }
    }

    if short_id.is_empty() {
        let suffix = id.rsplit('-').next().unwrap_or(id);
        short_id = format!(
            "CONV-{}",
            suffix.chars().take(4).collect::<String>().to_ascii_uppercase()
        );
    }
    let summary_joined = summary_lines
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let summary_preview: String = summary_joined.chars().take(180).collect();
    if title.is_empty() {
        title = if !summary_preview.is_empty() {
            summary_preview.chars().take(80).collect()
        } else {
            id.to_string()
        };
    }

    json!({
        "id": id,
        "shortId": short_id,
        "title": title,
        "conversationId": conv_id,
        "folder": folder,
        "createdAt": unix_ms(),
        "summaryPreview": summary_preview
    })
}

pub fn collect_checkpoints_for_folder(context_store_dir: &Path, folder_path: &str) -> Vec<Value> {
    let dir = context_dir_for(context_store_dir, folder_path);
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut by_id: HashMap<String, Value> = HashMap::new();
    let idx_file = dir.join("index.json");
    if let Ok(raw) = fs::read_to_string(&idx_file) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            let arr = parsed
                .as_array()
                .or_else(|| parsed.get("checkpoints").and_then(Value::as_array));
            if let Some(items) = arr {
                for item in items {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        by_id.insert(id.to_string(), item.clone());
                    }
                }
            }
        }
    }

    let mut out: Vec<Value> = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let meta = if let Some(mut existing) = by_id.remove(stem) {
            if existing
                .get("folder")
                .and_then(Value::as_str)
                .map(|s| s.is_empty())
                .unwrap_or(true)
            {
                if let Some(obj) = existing.as_object_mut() {
                    obj.insert("folder".to_string(), json!(folder_path));
                }
            }
            existing
        } else if let Ok(md) = fs::read_to_string(&path) {
            let mut m = parse_meta_from_markdown(stem, &md, folder_path);
            if let Ok(md_meta) = fs::metadata(&path) {
                if let Ok(mtime) = md_meta.modified() {
                    if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                        if let Some(obj) = m.as_object_mut() {
                            obj.insert("createdAt".to_string(), json!(dur.as_millis() as u64));
                        }
                    }
                }
            }
            m
        } else {
            continue;
        };
        out.push(meta);
    }

    out.sort_by(|a, b| {
        let tb = b.get("createdAt").and_then(Value::as_u64).unwrap_or(0);
        let ta = a.get("createdAt").and_then(Value::as_u64).unwrap_or(0);
        tb.cmp(&ta)
    });
    out
}

pub fn get_checkpoint_detail(
    context_store_dir: &Path,
    folder_path: &str,
    checkpoint_id: &str,
) -> Option<Value> {
    let dir = context_dir_for(context_store_dir, folder_path);
    let clean = checkpoint_id.trim();
    if clean.is_empty() || !dir.is_dir() {
        return None;
    }
    let all = collect_checkpoints_for_folder(context_store_dir, folder_path);
    let target_lower = clean.to_lowercase();
    let matched = all.iter().find(|cp| {
        cp.get("id")
            .and_then(Value::as_str)
            .map(|s| s.to_lowercase() == target_lower)
            .unwrap_or(false)
            || cp
                .get("shortId")
                .and_then(Value::as_str)
                .map(|s| s.to_lowercase() == target_lower)
                .unwrap_or(false)
            || cp
                .get("conversationId")
                .and_then(Value::as_str)
                .map(|s| s.to_lowercase() == target_lower)
                .unwrap_or(false)
    });

    let id_str = matched
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .unwrap_or(clean);
    if id_str.is_empty()
        || !id_str
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let md_path = dir.join(format!("{id_str}.md"));
    let canon_dir = fs::canonicalize(&dir).ok()?;
    let canon_file = fs::canonicalize(&md_path).ok()?;
    if !canon_file.starts_with(&canon_dir) {
        return None;
    }
    let content = fs::read_to_string(&canon_file).ok()?;
    let mut meta = matched
        .cloned()
        .unwrap_or_else(|| parse_meta_from_markdown(id_str, &content, folder_path));
    if let Some(obj) = meta.as_object_mut() {
        obj.insert("content".to_string(), json!(content));
        obj.insert("folder".to_string(), json!(resolve_path_string(folder_path)));
    }
    Some(meta)
}

pub fn save_checkpoint_content(
    context_store_dir: &Path,
    folder_path: &str,
    checkpoint_id: &str,
    conversation_id: &str,
    title: &str,
    content: &str,
) -> Result<Value, String> {
    let resolved_folder = resolve_path_string(folder_path);
    let dir = context_dir_for(context_store_dir, &resolved_folder);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create context dir: {e}"))?;

    let safe_id: String = checkpoint_id
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let final_id = if safe_id.is_empty() {
        new_checkpoint_id(unix_ms())
    } else {
        safe_id
    };

    let md_path = dir.join(format!("{final_id}.md"));
    fs::write(&md_path, content).map_err(|e| format!("Failed to write checkpoint markdown: {e}"))?;

    let mut meta = parse_meta_from_markdown(&final_id, content, &resolved_folder);
    let now = unix_ms();
    if let Some(obj) = meta.as_object_mut() {
        if !title.trim().is_empty() {
            obj.insert("title".to_string(), json!(title.trim()));
        }
        if !conversation_id.trim().is_empty() {
            obj.insert("conversationId".to_string(), json!(conversation_id.trim()));
            if conversation_id.starts_with("CONV-") || conversation_id.starts_with("CTX-") {
                obj.insert("shortId".to_string(), json!(conversation_id.trim()));
            }
        }
        obj.insert("folder".to_string(), json!(resolved_folder));
        obj.insert("createdAt".to_string(), json!(now));
    }

    // Update index.json
    let mut existing = collect_checkpoints_for_folder(context_store_dir, &resolved_folder);
    existing.retain(|item| item.get("id").and_then(Value::as_str) != Some(final_id.as_str()));
    existing.insert(0, meta.clone());
    let idx_path = dir.join("index.json");
    let _ = fs::write(
        &idx_path,
        serde_json::to_string_pretty(&json!({ "checkpoints": existing })).unwrap_or_default(),
    );

    if let Some(obj) = meta.as_object_mut() {
        obj.insert("content".to_string(), json!(content));
    }
    Ok(meta)
}

pub fn delete_checkpoint_file(
    context_store_dir: &Path,
    folder_path: &str,
    checkpoint_id: &str,
) -> bool {
    let dir = context_dir_for(context_store_dir, folder_path);
    if !dir.is_dir() {
        return false;
    }
    let clean = checkpoint_id.trim().to_lowercase();
    let all = collect_checkpoints_for_folder(context_store_dir, folder_path);
    let mut removed = false;
    let mut kept = Vec::new();
    for cp in all {
        let id = cp.get("id").and_then(Value::as_str).unwrap_or("");
        let short = cp.get("shortId").and_then(Value::as_str).unwrap_or("");
        let conv = cp.get("conversationId").and_then(Value::as_str).unwrap_or("");
        if id.to_lowercase() == clean
            || short.to_lowercase() == clean
            || conv.to_lowercase() == clean
        {
            let _ = fs::remove_file(dir.join(format!("{id}.md")));
            removed = true;
        } else {
            kept.push(cp);
        }
    }
    if removed {
        let _ = fs::write(
            dir.join("index.json"),
            serde_json::to_string_pretty(&json!({ "checkpoints": kept })).unwrap_or_default(),
        );
    }
    removed
}

pub fn load_step_snapshot(
    latch_home: &Path,
    conversation_id: &str,
    step_id: &str,
) -> Option<Value> {
    let safe_conv = sanitize_fs_token(conversation_id);
    let safe_step = sanitize_fs_token(step_id);
    if safe_conv.is_empty() || safe_step.is_empty() {
        return None;
    }
    let path = latch_home
        .join("gui-snapshots")
        .join(safe_conv)
        .join(format!("{safe_step}.json"));
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_slim_step_snapshot(
    latch_home: &Path,
    conversation_id: &str,
    step_id: &str,
    snapshot: &Value,
) -> bool {
    let safe_conv = sanitize_fs_token(conversation_id);
    let safe_step = sanitize_fs_token(step_id);
    if safe_conv.is_empty() || safe_step.is_empty() {
        return false;
    }
    let dir = latch_home.join("gui-snapshots").join(safe_conv);
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let mut slim = snapshot.clone();
    if let Some(obj) = slim.as_object_mut() {
        obj.remove("beforeContent");
        obj.remove("afterContent");
        obj.insert("stepId".to_string(), json!(step_id));
    }
    let Ok(serialized) = serde_json::to_string(&slim) else {
        return false;
    };
    fs::write(dir.join(format!("{safe_step}.json")), serialized).is_ok()
}

pub fn delete_conversation_snapshots(latch_home: &Path, conversation_id: &str) {
    let safe_conv = sanitize_fs_token(conversation_id);
    if safe_conv.is_empty() {
        return;
    }
    let dir = latch_home.join("gui-snapshots").join(safe_conv);
    if dir.is_dir() {
        let _ = fs::remove_dir_all(dir);
    }
}

fn sanitize_fs_token(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

const RULE_FILES: &[&str] = &[
    ".latchrules",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    ".cursorrules",
    ".windsurfrules",
    ".clinerules",
    ".github/copilot-instructions.md",
];

pub fn discover_project_rules(folders: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in folders {
        let dir = PathBuf::from(resolve_path_string(raw));
        let Ok(canon_dir) = fs::canonicalize(&dir) else {
            continue;
        };
        if !canon_dir.is_dir() {
            continue;
        }
        for rel in RULE_FILES {
            let full = dir.join(rel);
            let Ok(canon_file) = fs::canonicalize(&full) else {
                continue;
            };
            if !canon_file.starts_with(&canon_dir) || !canon_file.is_file() {
                continue;
            }
            let key = full.to_string_lossy().to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let content = fs::read_to_string(&canon_file).unwrap_or_default();
            let size = content.len();
            let preview: String = content.chars().take(240).collect();
            let full_str = full.to_string_lossy().into_owned();
            out.push(json!({
                "name": rel,
                "filePath": full_str,
                "path": full_str,
                "projectFolder": dir.to_string_lossy(),
                "size": size,
                "preview": preview,
                "content": content
            }));
        }
    }
    out
}

pub fn save_project_rule_file(
    folder_path: &str,
    file_name: &str,
    content: &str,
) -> Result<Value, String> {
    let dir = PathBuf::from(resolve_path_string(folder_path));
    if !dir.is_dir() {
        return Err("Workspace folder does not exist.".to_string());
    }
    let canon_dir = fs::canonicalize(&dir).map_err(|e| format!("Invalid workspace folder: {e}"))?;
    let trimmed = file_name.trim().replace('\\', "/");
    let safe_name = match trimmed.as_str() {
        "AGENTS.md"
        | ".latchrules"
        | "CLAUDE.md"
        | ".cursorrules"
        | ".github/copilot-instructions.md" => trimmed.as_str(),
        _ => return Err(format!("Unsupported rule filename \"{trimmed}\".")),
    };
    let full = canon_dir.join(safe_name);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent dir: {e}"))?;
        let canon_parent = fs::canonicalize(parent).map_err(|e| e.to_string())?;
        if !canon_parent.starts_with(&canon_dir) {
            return Err("Security Violation: Rule file parent resolves outside workspace folder.".to_string());
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&full) {
        if meta.file_type().is_symlink() {
            return Err("Security Violation: Refusing to overwrite a symlinked rule file.".to_string());
        }
    }
    fs::write(&full, content).map_err(|e| format!("Failed to save rule file: {e}"))?;
    Ok(json!({
        "ok": true,
        "name": safe_name,
        "path": full.to_string_lossy(),
        "projectFolder": dir.to_string_lossy(),
        "size": content.len()
    }))
}

fn parse_skill_frontmatter(md: &str, fallback_id: &str) -> (String, String) {
    let mut name = fallback_id.to_string();
    let mut desc = String::new();
    let mut lines = md.lines();
    if lines.next().map(|l| l.trim()) == Some("---") {
        for line in lines {
            let t = line.trim();
            if t == "---" {
                break;
            }
            if let Some(rest) = t.strip_prefix("name:") {
                let v = rest.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() {
                    name = v.to_string();
                }
            } else if let Some(rest) = t.strip_prefix("description:") {
                let v = rest.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() && v != "|" && v != ">" {
                    desc = v.to_string();
                }
            }
        }
    }
    (name, desc)
}

fn discover_skills_entries(folders: &[String], extra_dirs: &[String]) -> Vec<(Value, PathBuf)> {
    let mut skill_roots: Vec<(PathBuf, &str, String)> = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let h = PathBuf::from(home);
        for rel in [
            ".latch/skills",
            ".agents/skills",
            ".claude/skills",
            ".gemini/skills",
        ] {
            skill_roots.push((h.join(rel), "user", String::new()));
        }
    }
    for d in extra_dirs {
        if !d.trim().is_empty() {
            skill_roots.push((PathBuf::from(resolve_path_string(d)), "user", String::new()));
        }
    }
    for f in folders {
        let p = PathBuf::from(resolve_path_string(f));
        let f_str = p.to_string_lossy().into_owned();
        for rel in [".agents/skills", ".claude/skills", ".gemini/skills", "skills"] {
            skill_roots.push((p.join(rel), "project", f_str.clone()));
        }
    }

    let mut by_id: HashMap<String, (Value, PathBuf)> = HashMap::new();
    for (root, scope, proj_folder) in skill_roots {
        let allow_external_link = scope == "user";
        let Ok(canon_root) = fs::canonicalize(&root) else {
            continue;
        };
        if !canon_root.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&canon_root) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let skill_md = p.join("SKILL.md");
            let Ok(canon_file) = fs::canonicalize(&skill_md) else {
                continue;
            };
            // Refuse symlinked/junctioned skill dirs or SKILL.md files that escape the skill root
            // for project skills; user-scoped roots routinely link across agent skill folders.
            if (!allow_external_link && !canon_file.starts_with(&canon_root))
                || !canon_file.is_file()
            {
                continue;
            }
            let id = p
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let raw = fs::read_to_string(&canon_file).unwrap_or_default();
            let (name, description) = parse_skill_frontmatter(&raw, &id);
            by_id.insert(
                id.to_lowercase(),
                (
                    json!({
                        "id": id,
                        "name": name,
                        "description": description,
                        "scope": scope,
                        "path": skill_md.to_string_lossy(),
                        "projectFolder": proj_folder
                    }),
                    canon_root.clone(),
                ),
            );
        }
    }
    let mut list: Vec<(Value, PathBuf)> = by_id.into_values().collect();
    list.sort_by(|a, b| {
        a.0.get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.0.get("id").and_then(Value::as_str).unwrap_or(""))
    });
    list
}

pub fn discover_skills(folders: &[String], extra_dirs: &[String]) -> Vec<Value> {
    discover_skills_entries(folders, extra_dirs)
        .into_iter()
        .map(|(v, _)| v)
        .collect()
}

pub fn read_skill_detail(folders: &[String], extra_dirs: &[String], skill_id: &str) -> Option<Value> {
    let target = skill_id.trim().to_lowercase();
    let skills = discover_skills_entries(folders, extra_dirs);
    let (found, canon_root) = skills.into_iter().find(|(s, _)| {
        s.get("id")
            .and_then(Value::as_str)
            .map(|v| v.to_lowercase() == target)
            .unwrap_or(false)
    })?;
    let path = found.get("path").and_then(Value::as_str)?;
    let scope = found
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("project");
    let canon_file = fs::canonicalize(path).ok()?;
    if (scope != "user" && !canon_file.starts_with(&canon_root)) || !canon_file.is_file() {
        return None;
    }
    let content = fs::read_to_string(&canon_file).ok()?;
    let mut out = found;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("content".to_string(), json!(content));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn checkpoint_save_read_and_delete_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("vb-store-test-{}", generate_auth_token()));
        let proj = tmp.join("demo-proj");
        fs::create_dir_all(&proj).unwrap();
        let ctx_dir = tmp.join("context");
        let saved = save_checkpoint_content(
            &ctx_dir,
            &proj.to_string_lossy(),
            "CONV-AB12",
            "CONV-AB12",
            "Demo Chat",
            "# Demo\n\n- Resume ID: CONV-AB12\n- Title: Demo Chat\n\n## Summary\nWorking nicely.\n",
        )
        .unwrap();
        assert_eq!(saved["id"], "CONV-AB12");
        let loaded = get_checkpoint_detail(&ctx_dir, &proj.to_string_lossy(), "CONV-AB12").unwrap();
        assert!(loaded["content"].as_str().unwrap().contains("Working nicely."));
        assert!(delete_checkpoint_file(&ctx_dir, &proj.to_string_lossy(), "CONV-AB12"));
        assert!(get_checkpoint_detail(&ctx_dir, &proj.to_string_lossy(), "CONV-AB12").is_none());

        // Path traversal in checkpoint_id and rule filenames must be rejected
        fs::write(tmp.join("outside.md"), "secret").unwrap();
        assert!(get_checkpoint_detail(&ctx_dir, &proj.to_string_lossy(), "../../outside").is_none());
        assert!(save_project_rule_file(&proj.to_string_lossy(), "evil.ps1", "bad").is_err());
        assert!(save_project_rule_file(&proj.to_string_lossy(), "../outside.md", "bad").is_err());
        assert!(save_project_rule_file(&proj.to_string_lossy(), "AGENTS.md", "# Rules").is_ok());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn migrates_from_legacy_home_non_destructively() {
        let tmp = std::env::temp_dir().join(format!("latch-mig-test-{}", generate_auth_token()));
        let legacy = tmp.join(".vizbridge");
        let target = tmp.join(".latch");
        fs::create_dir_all(legacy.join("gui-conversations")).unwrap();
        fs::create_dir_all(legacy.join("context").join("abc")).unwrap();
        fs::create_dir_all(legacy.join("trash")).unwrap();

        fs::write(
            legacy.join("gui-settings.json"),
            r#"{"brandTitle":"VizBridge","theme":"light","uiScale":110,"lanControlEnabled":true}"#,
        )
        .unwrap();
        fs::write(
            legacy.join("gui-instances.json"),
            r#"{"instances":[{"id":"inst-1","name":"MyProj"}]}"#,
        )
        .unwrap();
        fs::write(
            legacy.join("gui-conversations").join("inst-1.json"),
            r#"{"conversations":[]}"#,
        )
        .unwrap();
        fs::write(legacy.join("context").join("abc").join("CONV-1234.md"), "# Ctx").unwrap();
        fs::write(legacy.join("mcp-oauth-tokens.json"), r#"{"tokens":{}}"#).unwrap();
        fs::write(legacy.join("trash").join("old.tmp"), "ignore").unwrap();

        let report = migrate_legacy_home_if_needed(&target, Some(&legacy));
        assert!(report.migrated);
        assert!(report.copied_files >= 5);

        // Settings upgraded brandTitle "VizBridge" -> "Latch", kept user prefs
        let migrated_settings: Value =
            serde_json::from_str(&fs::read_to_string(target.join("gui-settings.json")).unwrap())
                .unwrap();
        assert_eq!(migrated_settings["brandTitle"], "Latch");
        assert_eq!(migrated_settings["theme"], "light");
        assert_eq!(migrated_settings["uiScale"], 110);
        assert_eq!(migrated_settings["lanControlEnabled"], true);

        // Instances, conversations, checkpoints, OAuth tokens copied; trash skipped
        assert!(target.join("gui-instances.json").is_file());
        assert!(target.join("gui-conversations").join("inst-1.json").is_file());
        assert!(target.join("context").join("abc").join("CONV-1234.md").is_file());
        assert!(target.join("mcp-oauth-tokens.json").is_file());
        assert!(!target.join("trash").exists());
        assert!(target.join(".migrated-from-legacy").is_file());

        // Legacy ~/.vizbridge remains untouched (non-destructive)
        let orig_settings: Value =
            serde_json::from_str(&fs::read_to_string(legacy.join("gui-settings.json")).unwrap())
                .unwrap();
        assert_eq!(orig_settings["brandTitle"], "VizBridge");

        // Second run is a no-op
        let second = migrate_legacy_home_if_needed(&target, Some(&legacy));
        assert!(!second.migrated);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn git_probe_and_cache_refresh_track_repo_and_clear_inflight() {
        let non_repo = std::env::temp_dir().join(format!("latch-nonrepo-{}", generate_auth_token()));
        fs::create_dir_all(&non_repo).unwrap();
        let non_repo_str = non_repo.to_string_lossy().into_owned();

        let non_status = probe_folder_git_status(&non_repo_str);
        assert_eq!(non_status["isRepo"], false);

        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .to_path_buf();
        let repo_str = repo_root.to_string_lossy().into_owned();

        let repo_status = probe_folder_git_status(&repo_str);
        assert_eq!(repo_status["isRepo"], true);
        assert!(!repo_status["branch"].as_str().unwrap_or("").is_empty());

        let folders = vec![repo_str.clone(), non_repo_str.clone()];
        let changed_first = refresh_folder_git_cache(&folders, true);
        assert!(changed_first);

        let cached_repo = get_cached_folder_git(&repo_str);
        assert_eq!(cached_repo["isRepo"], true);

        // Immediate repeat without force should hit TTL cache and report unchanged
        let changed_second = refresh_folder_git_cache(&folders, false);
        assert!(!changed_second);

        // Inflight guard must have released both keys
        let inflight = git_inflight_set().lock().unwrap_or_else(|e| e.into_inner());
        assert!(!inflight.contains(&resolve_path_string(&repo_str).to_lowercase()));
        assert!(!inflight.contains(&resolve_path_string(&non_repo_str).to_lowercase()));

        let _ = fs::remove_dir_all(&non_repo);
    }

    #[test]
    fn discover_skills_allows_user_links_and_blocks_project_links() {
        fn make_dir_link(target: &Path, link: &Path) -> bool {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link).is_ok()
            }
            #[cfg(windows)]
            {
                if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                    return true;
                }
                Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(link)
                    .arg(target)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            }
        }

        let tmp = std::env::temp_dir().join(format!("latch-skill-links-{}", generate_auth_token()));
        let outside_skill = tmp.join("external-repo").join("shared-skill");
        let user_root = tmp.join("user-skills");
        let proj_root = tmp.join("project");
        let proj_skills = proj_root.join(".agents").join("skills");
        fs::create_dir_all(&outside_skill).unwrap();
        fs::create_dir_all(&user_root).unwrap();
        fs::create_dir_all(&proj_skills).unwrap();
        fs::write(
            outside_skill.join("SKILL.md"),
            "---\nname: shared-skill\ndescription: Linked from external folder\n---\nExternal body\n",
        )
        .unwrap();

        let user_link = user_root.join("shared-user-link");
        let proj_link = proj_skills.join("shared-proj-link");
        let linked_user = make_dir_link(&outside_skill, &user_link);
        let linked_proj = make_dir_link(&outside_skill, &proj_link);

        let folders = vec![proj_root.to_string_lossy().into_owned()];
        let extra = vec![user_root.to_string_lossy().into_owned()];
        let skills = discover_skills(&folders, &extra);

        if linked_user {
            let hit = skills
                .iter()
                .find(|s| s.get("id").and_then(Value::as_str) == Some("shared-user-link"))
                .expect("user-scoped linked skill should be discovered");
            assert_eq!(hit.get("scope").and_then(Value::as_str), Some("user"));
            assert_eq!(
                hit.get("description").and_then(Value::as_str),
                Some("Linked from external folder")
            );
            let detail = read_skill_detail(&folders, &extra, "shared-user-link")
                .expect("user-scoped linked skill detail should be readable");
            assert!(detail
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .contains("External body"));
        }
        if linked_proj {
            assert!(
                !skills
                    .iter()
                    .any(|s| s.get("id").and_then(Value::as_str) == Some("shared-proj-link")),
                "project-scoped linked skill escaping skill root must remain blocked"
            );
            assert!(read_skill_detail(&folders, &extra, "shared-proj-link").is_none());
        }

        let _ = fs::remove_dir(&user_link);
        let _ = fs::remove_dir(&proj_link);
        let _ = fs::remove_dir_all(&tmp);
    }
}
