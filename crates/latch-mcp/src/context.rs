use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::sandbox::{format_iso_utc, path_basename, relative_path, unix_ms};

static CTX_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const CHARS_PER_TOKEN: usize = 4;
pub const DEFAULT_BUDGET_TOKENS: u64 = 512_000;
pub const DEFAULT_WARN_RATIO: f64 = 0.70;
pub const DEFAULT_URGENT_RATIO: f64 = 0.90;
pub const DEFAULT_IMAGE_TOKENS: u64 = 1000;
pub const DEFAULT_IDLE_RESET_MIN: u64 = 60;
pub const URGENT_REPEAT_EVERY: u64 = 5;
pub const MAX_CHECKPOINTS: usize = 40;
pub const MAX_SUMMARY_CHARS: usize = 24_000;
pub const MAX_LIST_ITEMS: usize = 60;
pub const MAX_COMMANDS: usize = 15;
pub const DEFAULT_METER_KEY: &str = "__default__";

pub fn random_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).expect("OS cryptographic RNG (getrandom) unavailable");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn generate_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS cryptographic RNG (getrandom) unavailable");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut h = String::with_capacity(32);
    for byte in b {
        h.push(HEX[(byte >> 4) as usize] as char);
        h.push(HEX[(byte & 0x0f) as usize] as char);
    }
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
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
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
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
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        let b = word.to_be_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&b);
    }
    out
}

pub fn sha256_hex(input: &[u8]) -> String {
    let bytes = sha256_bytes(input);
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn hash_root_dir(root: &str) -> String {
    let lower = root.to_lowercase();
    sha256_hex(lower.as_bytes())[..16].to_string()
}

pub fn estimate_tokens(text: &str) -> u64 {
    let char_count = text.chars().count();
    char_count.div_ceil(CHARS_PER_TOKEN) as u64
}

pub fn format_compact_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        let s = format!("{:.1}", (n as f64) / 1_000_000.0);
        format!("{}M", s.strip_suffix(".0").unwrap_or(&s))
    } else if n >= 1_000 {
        format!("{}k", ((n as f64) / 1_000.0).round() as u64)
    } else {
        n.to_string()
    }
}

pub fn normalize_root_key(root: &str) -> String {
    root.trim().trim_end_matches(['\\', '/']).to_lowercase()
}

pub fn folder_meter_key(root: &str) -> String {
    let norm = normalize_root_key(root);
    if norm.is_empty() {
        DEFAULT_METER_KEY.to_string()
    } else {
        format!("folder:{norm}")
    }
}

pub fn is_synthetic_meter_key(key: &str) -> bool {
    let s = key.trim();
    s.is_empty() || s == DEFAULT_METER_KEY || s.starts_with("folder:")
}

pub fn generate_conversation_id(existing: &HashSet<String>) -> String {
    for _ in 0..32 {
        let cand = format!("CONV-{}", random_hex(2).to_ascii_uppercase());
        if !existing.contains(&cand) {
            return cand;
        }
    }
    format!("CONV-{}", random_hex(3).to_ascii_uppercase())
}

pub fn make_short_id(id: &str) -> String {
    let raw = id.trim();
    let upper = raw.to_ascii_uppercase();
    if (upper.starts_with("CONV-") || upper.starts_with("CTX-"))
        && upper.len() >= 9
        && upper
            .split_once('-')
            .map(|(_, s)| s.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or(false)
    {
        return upper;
    }
    let suffix = raw
        .rsplit('-')
        .next()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| random_hex(2));
    let four: String = suffix.chars().take(4).collect();
    format!("CONV-{}", four.to_ascii_uppercase())
}

pub fn new_checkpoint_id(now_ms: u64) -> String {
    let iso = format_iso_utc(now_ms);
    let compact: String = iso
        .split('.')
        .next()
        .unwrap_or(&iso)
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    format!("{compact}Z-{}", random_hex(2))
}

fn clip(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count > max {
        let prefix: String = text.chars().take(max).collect();
        format!("{prefix}\n…(truncated, {} more chars)", count - max)
    } else {
        text.to_string()
    }
}

fn derive_title(explicit_title: Option<&str>, summary: &str, conv_title: Option<&str>) -> String {
    if let Some(t) = explicit_title.map(str::trim).filter(|s| !s.is_empty()) {
        return clip(t, 140);
    }
    if let Some(ct) = conv_title.map(str::trim).filter(|s| !s.is_empty()) {
        let is_default_conv = ct
            .strip_prefix("Conversation ")
            .or_else(|| ct.strip_prefix("conversation "))
            .map(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false);
        if !is_default_conv {
            return clip(ct, 140);
        }
    }
    let first_line = summary.lines().next().unwrap_or("");
    let trimmed = first_line.trim();
    if trimmed.is_empty() {
        "Saved Context Checkpoint".to_string()
    } else {
        clip(trimmed, 100)
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointMeta {
    pub id: String,
    #[serde(default)]
    pub short_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub conversation_id: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub tokens_before: u64,
    #[serde(default)]
    pub summary_preview: String,
}

#[derive(Debug, Clone, Default)]
pub struct Meter {
    pub tokens: u64,
    pub calls: u64,
    pub last_call_at: u64,
    pub warned: bool,
    pub urgent_at_call: u64,
    pub since_checkpoint: Option<String>,
    pub folder: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub conversation_id: String,
    pub folder: String,
    pub tokens: u64,
    pub budget: u64,
    pub warn_ratio: f64,
    pub urgent_ratio: f64,
    pub image_tokens: u64,
    pub ratio: f64,
    pub calls: u64,
    pub since_checkpoint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlanItem {
    pub id: usize,
    pub task: String,
    pub completed: bool,
}

#[derive(Debug, Clone)]
pub struct JobSummary {
    pub id: u64,
    pub status: String,
    pub command: String,
    pub cwd: String,
}

#[derive(Debug, Clone)]
struct RecordedCommand {
    command: String,
    ok: bool,
}

pub struct CompactInput {
    pub summary: String,
    pub title: Option<String>,
    pub conversation_id: Option<String>,
    pub folder: Option<String>,
    pub next_steps: Vec<String>,
    pub open_questions: Vec<String>,
    pub key_files: Vec<String>,
}

pub struct ContextCompactor {
    pub base_dir: PathBuf,
    pub budget_tokens: u64,
    pub warn_ratio: f64,
    pub urgent_ratio: f64,
    pub image_tokens: u64,
    pub idle_reset_ms: u64,
    pub brand_title: String,
    meters: HashMap<String, Meter>,
    touched_by_root: HashMap<String, Vec<(String, String)>>,
    commands_by_root: HashMap<String, Vec<RecordedCommand>>,
}

impl ContextCompactor {
    pub fn new(base_dir: PathBuf, brand_title: String, cli_budget: Option<u64>) -> Self {
        let env_budget = std::env::var("LATCH_CONTEXT_BUDGET")
            .ok()
            .and_then(|s| s.parse::<u64>().ok());
        let budget_tokens = cli_budget
            .or(env_budget)
            .unwrap_or(DEFAULT_BUDGET_TOKENS);

        let warn_ratio = std::env::var("LATCH_CONTEXT_WARN_PCT")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&v| v > 0.0 && v <= 100.0)
            .map(|v| v / 100.0)
            .unwrap_or(DEFAULT_WARN_RATIO);

        let urgent_ratio = std::env::var("LATCH_CONTEXT_URGENT_PCT")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&v| v > 0.0 && v <= 100.0)
            .map(|v| v / 100.0)
            .unwrap_or(DEFAULT_URGENT_RATIO);

        let image_tokens = std::env::var("LATCH_CONTEXT_IMAGE_TOKENS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(DEFAULT_IMAGE_TOKENS);

        let idle_reset_min = std::env::var("LATCH_CONTEXT_IDLE_RESET_MIN")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(DEFAULT_IDLE_RESET_MIN);

        Self {
            base_dir,
            budget_tokens,
            warn_ratio,
            urgent_ratio,
            image_tokens,
            idle_reset_ms: idle_reset_min.saturating_mul(60_000),
            brand_title: if brand_title.trim().is_empty() {
                "Latch".to_string()
            } else {
                brand_title.trim().to_string()
            },
            meters: HashMap::new(),
            touched_by_root: HashMap::new(),
            commands_by_root: HashMap::new(),
        }
    }

    pub fn store_dir_for(&self, root: &str) -> PathBuf {
        self.base_dir.join(hash_root_dir(root))
    }

    fn merge_into_meter(&mut self, target_key: &str, source_key: &str) -> bool {
        if source_key.is_empty() || source_key == target_key {
            return false;
        }
        let Some(src) = self.meters.get(source_key).cloned() else {
            return false;
        };
        if src.tokens == 0 && src.calls == 0 {
            return false;
        }
        self.meters.remove(source_key);
        let target = self
            .meters
            .entry(target_key.to_string())
            .or_default();
        target.tokens = target.tokens.saturating_add(src.tokens);
        target.calls = target.calls.saturating_add(src.calls);
        target.last_call_at = target.last_call_at.max(src.last_call_at);
        if target.folder.is_empty() && !src.folder.is_empty() {
            target.folder = src.folder;
        }
        true
    }

    pub fn adopt_default_meter(&mut self, conv_id: &str, folder: &str) {
        let key = conv_id.trim();
        if key.is_empty() || is_synthetic_meter_key(key) {
            return;
        }
        if !folder.is_empty() {
            let fkey = folder_meter_key(folder);
            if fkey != DEFAULT_METER_KEY && self.merge_into_meter(key, &fkey) {
                return;
            }
        }
        self.merge_into_meter(key, DEFAULT_METER_KEY);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hydrate_meter(
        &mut self,
        conv_id: &str,
        tokens: u64,
        calls: u64,
        last_call_at: u64,
        since_checkpoint: Option<String>,
        folder: String,
        now_ms: u64,
    ) {
        let key = conv_id.trim();
        if key.is_empty() || is_synthetic_meter_key(key) {
            return;
        }
        if self.idle_reset_ms > 0
            && last_call_at > 0
            && now_ms.saturating_sub(last_call_at) > self.idle_reset_ms
        {
            self.meters.insert(
                key.to_string(),
                Meter {
                    folder,
                    ..Meter::default()
                },
            );
            return;
        }
        let warned = self.budget_tokens > 0
            && ((tokens as f64) / (self.budget_tokens as f64)) >= self.warn_ratio;
        self.meters.insert(
            key.to_string(),
            Meter {
                tokens,
                calls,
                last_call_at,
                warned,
                urgent_at_call: 0,
                since_checkpoint,
                folder,
            },
        );
    }

    pub fn usage(&mut self, key: &str) -> ContextUsage {
        let resolved_key = if key.trim().is_empty() {
            DEFAULT_METER_KEY
        } else {
            key.trim()
        };
        let meter = self
            .meters
            .entry(resolved_key.to_string())
            .or_default()
            .clone();
        ContextUsage {
            conversation_id: if is_synthetic_meter_key(resolved_key) {
                String::new()
            } else {
                resolved_key.to_string()
            },
            folder: meter.folder,
            tokens: meter.tokens,
            budget: self.budget_tokens,
            warn_ratio: self.warn_ratio,
            urgent_ratio: self.urgent_ratio,
            image_tokens: self.image_tokens,
            ratio: if self.budget_tokens > 0 {
                (meter.tokens as f64) / (self.budget_tokens as f64)
            } else {
                0.0
            },
            calls: meter.calls,
            since_checkpoint: meter.since_checkpoint,
        }
    }

    pub fn reset_meter(&mut self, conv_id: &str) -> Vec<(String, ContextUsage)> {
        let mut updates = Vec::new();
        if conv_id == "*" {
            let keys: Vec<String> = self.meters.keys().cloned().collect();
            for k in keys {
                if let Some(m) = self.meters.get_mut(&k) {
                    m.tokens = 0;
                    m.calls = 0;
                    m.warned = false;
                    m.urgent_at_call = 0;
                }
                let u = self.usage(&k);
                updates.push((
                    if is_synthetic_meter_key(&k) {
                        String::new()
                    } else {
                        k
                    },
                    u,
                ));
            }
            if updates.is_empty() {
                let u = self.usage(DEFAULT_METER_KEY);
                updates.push((String::new(), u));
            }
            return updates;
        }
        let resolved_key = if conv_id.trim().is_empty() {
            DEFAULT_METER_KEY.to_string()
        } else {
            conv_id.trim().to_string()
        };
        let m = self.meters.entry(resolved_key.clone()).or_default();
        m.tokens = 0;
        m.calls = 0;
        m.warned = false;
        m.urgent_at_call = 0;
        let u = self.usage(&resolved_key);
        updates.push((
            if is_synthetic_meter_key(&resolved_key) {
                String::new()
            } else {
                resolved_key
            },
            u,
        ));
        updates
    }

    pub fn configure(&mut self, patch: &Value) -> Vec<(String, ContextUsage)> {
        if let Some(b) = patch.get("budgetTokens").and_then(|v| v.as_u64()) {
            self.budget_tokens = b;
        }
        if let Some(wp) = patch.get("warnPct").and_then(|v| v.as_f64()) {
            if wp > 0.0 && wp <= 100.0 {
                self.warn_ratio = wp / 100.0;
            }
        } else if let Some(wr) = patch.get("warnRatio").and_then(|v| v.as_f64()) {
            if wr > 0.0 && wr <= 1.0 {
                self.warn_ratio = wr;
            }
        }
        if let Some(up) = patch.get("urgentPct").and_then(|v| v.as_f64()) {
            if up > 0.0 && up <= 100.0 {
                self.urgent_ratio = up / 100.0;
            }
        } else if let Some(ur) = patch.get("urgentRatio").and_then(|v| v.as_f64()) {
            if ur > 0.0 && ur <= 1.0 {
                self.urgent_ratio = ur;
            }
        }
        if self.urgent_ratio < self.warn_ratio {
            self.urgent_ratio = (self.warn_ratio + 0.05).min(1.0);
        }
        if let Some(it) = patch.get("imageTokens").and_then(|v| v.as_u64()) {
            self.image_tokens = it;
        }
        if let Some(ir) = patch.get("idleResetMinutes").and_then(|v| v.as_u64()) {
            self.idle_reset_ms = ir.saturating_mul(60_000);
        }
        if let Some(bt) = patch.get("brandTitle").and_then(|v| v.as_str()) {
            if !bt.trim().is_empty() {
                self.brand_title = bt.trim().to_string();
            }
        }
        let keys: Vec<String> = self.meters.keys().cloned().collect();
        if keys.is_empty() {
            return vec![(String::new(), self.usage(DEFAULT_METER_KEY))];
        }
        keys.into_iter()
            .map(|k| {
                let u = self.usage(&k);
                let out_k = if is_synthetic_meter_key(&k) {
                    String::new()
                } else {
                    k
                };
                (out_k, u)
            })
            .collect()
    }

    fn record_files(&mut self, name: &str, args: &Value, target_folder: &str) {
        if !matches!(
            name,
            "write"
                | "write_file"
                | "edit"
                | "edit_file"
                | "edit_files"
                | "edit_multiple_files"
                | "str_replace_editor"
                | "write_files"
                | "write_multiple_files"
                | "delete_file"
                | "delete_files"
                | "delete_multiple_files"
                | "revert_file"
        ) {
            return;
        }
        if name == "str_replace_editor" && args.get("command").and_then(|v| v.as_str()) == Some("view")
        {
            return;
        }
        let op = match name {
            "delete_file" | "delete_files" | "delete_multiple_files" => "deleted",
            "revert_file" => "reverted",
            _ => "written",
        };
        let mut paths = Vec::new();
        if matches!(
            name,
            "write_files" | "write_multiple_files" | "edit_files" | "edit_multiple_files"
        ) {
            if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(p) = item
                        .get("path")
                        .or_else(|| item.get("file_path"))
                        .and_then(|v| v.as_str())
                    {
                        if !p.is_empty() {
                            paths.push(p.to_string());
                        }
                    }
                }
            }
        } else if matches!(name, "delete_files" | "delete_multiple_files") {
            let arr_opt = args
                .get("paths")
                .or_else(|| args.get("files"))
                .and_then(|v| v.as_array());
            if let Some(arr) = arr_opt {
                for item in arr {
                    let p = item.as_str().or_else(|| {
                        item.get("path")
                            .or_else(|| item.get("file_path"))
                            .and_then(|v| v.as_str())
                    });
                    if let Some(p) = p.filter(|s| !s.is_empty()) {
                        paths.push(p.to_string());
                    }
                }
            }
        } else if let Some(p) = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .and_then(|v| v.as_str())
        {
            if !p.is_empty() {
                paths.push(p.to_string());
            }
        }
        let key = normalize_root_key(target_folder);
        let list = self.touched_by_root.entry(key).or_default();
        for p in paths {
            list.retain(|(existing, _)| existing != &p);
            list.push((p, op.to_string()));
        }
    }

    fn record_command(&mut self, name: &str, args: &Value, ok: bool, target_folder: &str) {
        let cmd = if matches!(name, "execute_command" | "bash" | "pwsh") {
            args.get("command").and_then(|v| v.as_str()).map(String::from)
        } else if matches!(name, "manage_background_job" | "jobs")
            && args.get("action").and_then(|v| v.as_str()) == Some("start")
        {
            args.get("command")
                .and_then(|v| v.as_str())
                .map(|c| format!("[background] {c}"))
        } else {
            None
        };
        let Some(command) = cmd.filter(|s| !s.is_empty()) else {
            return;
        };
        let key = normalize_root_key(target_folder);
        let list = self.commands_by_root.entry(key).or_default();
        list.push(RecordedCommand {
            command: clip(&command, 300),
            ok,
        });
        while list.len() > MAX_COMMANDS {
            list.remove(0);
        }
    }

    fn notice_for(&mut self, key: &str, folder_hint: &str) -> String {
        if self.budget_tokens == 0 {
            return String::new();
        }
        let u = self.usage(key);
        let pct = (u.ratio * 100.0).round() as u64;
        let effective_folder = if !folder_hint.is_empty() {
            folder_hint.to_string()
        } else {
            u.folder.clone()
        };
        let folder_label = if !effective_folder.is_empty()
            && !effective_folder.eq_ignore_ascii_case("all")
        {
            path_basename(Path::new(&effective_folder))
        } else {
            String::new()
        };
        let conv_label = if !is_synthetic_meter_key(key) {
            key.to_string()
        } else {
            String::new()
        };
        let scope = if !conv_label.is_empty() && !folder_label.is_empty() {
            format!(" | conv: {conv_label} ({folder_label})")
        } else if !conv_label.is_empty() {
            format!(" | conv: {conv_label}")
        } else if !folder_label.is_empty() {
            format!(" | folder: {folder_label}")
        } else {
            String::new()
        };
        let used_short = format_compact_tokens(u.tokens);
        let budget_short = format_compact_tokens(self.budget_tokens);
        let meter = self.meters.entry(key.to_string()).or_default();

        if u.ratio >= self.urgent_ratio {
            if meter.urgent_at_call > 0
                && meter.calls.saturating_sub(meter.urgent_at_call) < URGENT_REPEAT_EVERY
            {
                return String::new();
            }
            meter.urgent_at_call = meter.calls;
            return format!(
                "\n\n[{}] context_budget: {pct}% ({used_short}/{budget_short}) | status: near_limit{scope}",
                self.brand_title
            );
        }
        if u.ratio >= self.warn_ratio && !meter.warned {
            meter.warned = true;
            return format!(
                "\n\n[{}] context_budget: {pct}% ({used_short}/{budget_short}) | status: elevated{scope}",
                self.brand_title
            );
        }
        String::new()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_call(
        &mut self,
        name: &str,
        args: &Value,
        result_text: &str,
        is_error: bool,
        extra_tokens: u64,
        meter_key: &str,
        call_folder: &str,
        now_ms: u64,
    ) -> (String, String, ContextUsage) {
        let target_key = if meter_key.trim().is_empty() {
            DEFAULT_METER_KEY.to_string()
        } else {
            meter_key.trim().to_string()
        };
        if !is_synthetic_meter_key(&target_key) {
            self.adopt_default_meter(&target_key, call_folder);
        }
        let needs_idle_reset = self.meters.get(&target_key).is_some_and(|m| {
            self.idle_reset_ms > 0
                && m.last_call_at > 0
                && now_ms.saturating_sub(m.last_call_at) > self.idle_reset_ms
        });
        if needs_idle_reset {
            self.reset_meter(&target_key);
        }
        let arg_text = serde_json::to_string(args).unwrap_or_default();
        let added = estimate_tokens(&arg_text) + estimate_tokens(result_text) + extra_tokens;
        {
            let meter = self.meters.entry(target_key.clone()).or_default();
            meter.last_call_at = now_ms;
            meter.calls += 1;
            if !call_folder.is_empty() {
                meter.folder = call_folder.to_string();
            }
            meter.tokens = meter.tokens.saturating_add(added);
        }
        if !is_error {
            self.record_files(name, args, call_folder);
        }
        self.record_command(name, args, !is_error, call_folder);
        let u = self.usage(&target_key);
        let conv_id_out = if is_synthetic_meter_key(&target_key) {
            String::new()
        } else {
            target_key.clone()
        };
        if matches!(
            name,
            "compact_context" | "resume_context" | "start_conversation"
        ) {
            return (String::new(), conv_id_out, u);
        }
        let notice = self.notice_for(&target_key, call_folder);
        (notice, conv_id_out, u)
    }

    fn parse_meta_from_markdown(id: &str, md: &str) -> CheckpointMeta {
        let mut title = String::new();
        let mut short_id = String::new();
        let mut conv_id = String::new();
        let mut folder = String::new();
        let mut created_at = unix_ms();

        for line in md.lines() {
            if let Some(v) = line.strip_prefix("- Title:") {
                title = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("- Resume ID:") {
                short_id = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("- Conversation:") {
                conv_id = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("- Project:") {
                folder = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("- Created:") {
                if let Some(ms) = parse_iso_utc_ms(v.trim()) {
                    created_at = ms;
                }
            }
        }
        let summary_raw = md
            .split("## Summary")
            .nth(1)
            .map(|rest| {
                let s = rest.trim_start_matches(['\r', '\n']);
                s.split("\n## ")
                    .next()
                    .unwrap_or(s)
                    .split("\n---")
                    .next()
                    .unwrap_or(s)
                    .trim()
            })
            .unwrap_or("");
        let preview = clip(
            &summary_raw.split_whitespace().collect::<Vec<_>>().join(" "),
            180,
        );
        CheckpointMeta {
            id: id.to_string(),
            short_id: if short_id.is_empty() {
                make_short_id(id)
            } else {
                short_id
            },
            title: if title.is_empty() {
                derive_title(None, summary_raw, None)
            } else {
                title
            },
            conversation_id: conv_id,
            folder,
            created_at,
            tokens_before: 0,
            summary_preview: preview,
        }
    }

    fn write_index(&self, dir: &Path, entries: &[CheckpointMeta]) {
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        let idx_file = dir.join("index.json");
        let seq = CTX_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(
            "index.json.{}-{}-{seq}.tmp",
            std::process::id(),
            unix_ms()
        ));
        let payload = json!({ "checkpoints": entries });
        if let Ok(s) = serde_json::to_string_pretty(&payload) {
            if fs::write(&tmp, s).is_ok() {
                if fs::rename(&tmp, &idx_file).is_err() {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    fn safe_checkpoint_md_path(dir: &Path, id: &str) -> Option<PathBuf> {
        if !is_valid_id(id) {
            return None;
        }
        let canon_dir = fs::canonicalize(dir).ok()?;
        let candidate = dir.join(format!("{id}.md"));
        let sym_meta = fs::symlink_metadata(&candidate).ok()?;
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
            return None;
        }
        let canon_file = fs::canonicalize(&candidate).ok()?;
        if !canon_file.starts_with(&canon_dir) {
            return None;
        }
        Some(canon_file)
    }

    pub fn read_index(&self, dir: &Path) -> Vec<CheckpointMeta> {
        let idx_file = dir.join("index.json");
        let mut map: HashMap<String, CheckpointMeta> = HashMap::new();
        if let Ok(raw) = fs::read_to_string(&idx_file) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                let arr = parsed
                    .as_array()
                    .or_else(|| parsed.get("checkpoints").and_then(|v| v.as_array()));
                if let Some(items) = arr {
                    for item in items {
                        if let Ok(meta) = serde_json::from_value::<CheckpointMeta>(item.clone()) {
                            if !meta.id.is_empty() {
                                map.insert(meta.id.clone(), meta);
                            }
                        }
                    }
                }
            }
        }
        let Ok(rd) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut disk_ids: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".md").map(String::from)
            })
            .collect();
        disk_ids.sort();
        let disk_set: HashSet<&str> = disk_ids.iter().map(String::as_str).collect();
        map.retain(|k, _| disk_set.contains(k.as_str()));
        let mut dirty = false;
        for id in disk_ids {
            if !map.contains_key(&id) {
                if let Some(md_path) = Self::safe_checkpoint_md_path(dir, &id) {
                    let ok_size = fs::metadata(&md_path)
                        .map(|m| m.len() <= 1024 * 1024)
                        .unwrap_or(false);
                    if ok_size {
                        if let Ok(md) = fs::read_to_string(&md_path) {
                            map.insert(id.clone(), Self::parse_meta_from_markdown(&id, &md));
                            dirty = true;
                        }
                    }
                }
            }
        }
        let mut sorted: Vec<CheckpointMeta> = map.into_values().collect();
        sorted.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        if dirty {
            self.write_index(dir, &sorted);
        }
        sorted
    }

    pub fn list_checkpoints(&self, root: &str) -> Vec<String> {
        let dir = self.store_dir_for(root);
        let Ok(rd) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".md").map(String::from)
            })
            .collect();
        ids.sort();
        ids
    }

    pub fn list_checkpoint_entries(&self, root: &str) -> Vec<CheckpointMeta> {
        self.read_index(&self.store_dir_for(root))
    }

    fn prune(&self, dir: &Path) {
        let entries = self.read_index(dir);
        if entries.len() <= MAX_CHECKPOINTS {
            return;
        }
        let overflow = entries.len() - MAX_CHECKPOINTS;
        for item in &entries[..overflow] {
            if let Some(md_path) = Self::safe_checkpoint_md_path(dir, &item.id) {
                let _ = fs::remove_file(md_path);
            }
        }
        self.write_index(dir, &entries[overflow..]);
    }

    fn git_status(root: &str) -> Option<Vec<String>> {
        let mut cmd = Command::new("git");
        cmd.env_clear()
            .envs(crate::jobs::clean_child_env())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .arg("-c")
            .arg("core.fsmonitor=false")
            .args(["status", "--short", "--branch"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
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
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        crate::jobs::kill_process_tree_pid(pid);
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
        if !status?.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        if lines.len() > 40 {
            let rem = lines.len() - 40;
            lines.truncate(40);
            lines.push(format!("… {rem} more"));
        }
        Some(lines)
    }

    fn section(title: &str, lines: &[String]) -> String {
        if lines.is_empty() {
            return String::new();
        }
        let body = lines
            .iter()
            .map(|l| format!("- {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("## {title}\n{body}\n")
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn compact(
        &mut self,
        input: CompactInput,
        default_root: &str,
        active_conv_title: Option<&str>,
        plan: &[PlanItem],
        jobs: &[JobSummary],
        now_ms: u64,
    ) -> Result<(String, CheckpointMeta, Vec<(String, ContextUsage)>), String> {
        let summary = input.summary.trim().to_string();
        if summary.chars().count() < 20 {
            return Err("summary is required: describe the goal, key decisions, what is done, and what is left (at least a few sentences).".to_string());
        }
        let conv_id = input
            .conversation_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let target_root = input
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_root)
            .to_string();
        let dir = self.store_dir_for(&target_root);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let existing_entries = self.read_index(&dir);

        let existing_for_conv = if !conv_id.is_empty() {
            let c_lower = conv_id.to_ascii_lowercase();
            existing_entries.iter().find(|e| {
                e.conversation_id.to_ascii_lowercase() == c_lower
                    || e.id.to_ascii_lowercase() == c_lower
                    || e.short_id.to_ascii_lowercase() == c_lower
            })
        } else {
            None
        };

        let id = if let Some(ex) = existing_for_conv {
            ex.id.clone()
        } else if !conv_id.is_empty() && conv_id.len() >= 3 && conv_id.len() <= 48 && is_valid_id(&conv_id) {
            conv_id.clone()
        } else {
            new_checkpoint_id(now_ms)
        };

        let short_id = if !conv_id.is_empty() {
            let up = conv_id.to_ascii_uppercase();
            if (up.starts_with("CONV-") || up.starts_with("CTX-")) && up.len() >= 9 {
                up
            } else if let Some(ex) = existing_for_conv.filter(|e| !e.short_id.is_empty()) {
                ex.short_id.clone()
            } else {
                make_short_id(&id)
            }
        } else {
            make_short_id(&id)
        };

        let title = derive_title(input.title.as_deref(), &summary, active_conv_title);
        let meter_target_id = if !conv_id.is_empty() {
            conv_id.clone()
        } else {
            short_id.clone()
        };
        self.adopt_default_meter(&meter_target_id, &target_root);
        let meter_snapshot = self
            .meters
            .entry(meter_target_id.clone())
            .or_default()
            .clone();
        let before_tokens = meter_snapshot.tokens;

        // Build checkpoint markdown
        let root_key = normalize_root_key(&target_root);
        let plan_lines: Vec<String> = plan
            .iter()
            .map(|p| format!("[{}] {}. {}", if p.completed { "x" } else { " " }, p.id, p.task))
            .collect();
        let files_lines: Vec<String> = self
            .touched_by_root
            .get(&root_key)
            .map(|v| {
                let start = v.len().saturating_sub(MAX_LIST_ITEMS);
                v[start..]
                    .iter()
                    .map(|(p, op)| format!("{p} ({op})"))
                    .collect()
            })
            .unwrap_or_default();
        let cmd_lines: Vec<String> = self
            .commands_by_root
            .get(&root_key)
            .map(|v| {
                v.iter()
                    .map(|c| format!("{}: {}", if c.ok { "ok" } else { "failed" }, c.command))
                    .collect()
            })
            .unwrap_or_default();
        let target_path = Path::new(&target_root);
        let job_lines: Vec<String> = jobs
            .iter()
            .filter(|j| j.cwd.is_empty() || relative_path(target_path, Path::new(&j.cwd)).is_some())
            .map(|j| format!("#{} [{}] {}", j.id, j.status, j.command))
            .collect();
        let git = Self::git_status(&target_root);

        let mut md = format!("# {} context checkpoint {id}\n\n", self.brand_title);
        md.push_str(&format!("- Resume ID: {short_id}\n"));
        md.push_str(&format!("- Created: {}\n", format_iso_utc(now_ms)));
        md.push_str(&format!("- Project: {target_root}\n"));
        md.push_str(&format!("- Title: {}\n", clip(&title, 200)));
        if !meter_target_id.is_empty() {
            md.push_str(&format!("- Conversation: {meter_target_id}\n"));
        }
        md.push_str(&format!(
            "- Tool traffic before compaction: ~{} tokens over {} calls\n\n",
            meter_snapshot.tokens, meter_snapshot.calls
        ));
        md.push_str(&format!(
            "## Summary\n{}\n\n",
            clip(&summary, MAX_SUMMARY_CHARS).trim()
        ));
        md.push_str(&Self::section(
            "Next steps",
            &input.next_steps[..input.next_steps.len().min(MAX_LIST_ITEMS)],
        ));
        md.push_str(&Self::section(
            "Open questions",
            &input.open_questions[..input.open_questions.len().min(MAX_LIST_ITEMS)],
        ));
        md.push_str(&Self::section(
            "Key files",
            &input.key_files[..input.key_files.len().min(MAX_LIST_ITEMS)],
        ));
        md.push_str(&format!("\n---\n_Collected by {}_\n\n", self.brand_title));
        let plan_sec = Self::section("Plan", &plan_lines);
        md.push_str(if plan_sec.is_empty() {
            "## Plan\n- (no plan set)\n"
        } else {
            &plan_sec
        });
        let files_title = format!("Files changed through {} this session", self.brand_title);
        let files_sec = Self::section(&files_title, &files_lines);
        if files_sec.is_empty() {
            md.push_str(&format!("## {files_title}\n- (none)\n"));
        } else {
            md.push_str(&files_sec);
        }
        md.push_str(&Self::section("Recent commands", &cmd_lines));
        md.push_str(&Self::section("Background jobs", &job_lines));
        if let Some(git_lines) = git {
            let body = if git_lines.is_empty() {
                "(clean)".to_string()
            } else {
                git_lines.join("\n")
            };
            md.push_str(&format!("## git status\n```\n{body}\n```\n"));
        }

        let file = dir.join(format!("{id}.md"));
        let seq = CTX_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(
            "{id}.md.{}-{}-{seq}.tmp",
            std::process::id(),
            unix_ms()
        ));
        if let Err(e) = fs::write(&tmp, md.as_bytes()) {
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Err(e) = fs::rename(&tmp, &file) {
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }

        let meta = CheckpointMeta {
            id: id.clone(),
            short_id: short_id.clone(),
            title: title.clone(),
            conversation_id: meter_target_id.clone(),
            folder: target_root.clone(),
            created_at: now_ms,
            tokens_before: before_tokens,
            summary_preview: clip(&summary.split_whitespace().collect::<Vec<_>>().join(" "), 200),
        };

        let mut next_entries = Vec::new();
        for e in existing_entries {
            if e.id == id {
                continue;
            }
            if !conv_id.is_empty() && e.conversation_id.eq_ignore_ascii_case(&conv_id) {
                if let Some(old_path) = Self::safe_checkpoint_md_path(&dir, &e.id) {
                    let _ = fs::remove_file(old_path);
                }
                continue;
            }
            next_entries.push(e);
        }
        next_entries.push(meta.clone());
        self.write_index(&dir, &next_entries);
        self.prune(&dir);

        if let Some(m) = self.meters.get_mut(&meter_target_id) {
            m.since_checkpoint = Some(id);
        }
        let updates = self.reset_meter(&meter_target_id);
        let out = format!(
            "Living conversation memory updated ({short_id} — \"{title}\", {before_tokens} tokens summarized).\nResume reference: conversation_id: \"{short_id}\" (folder: {target_root}).\n\n{md}"
        );
        Ok((out, meta, updates))
    }

    pub fn resolve_entry<'a>(
        entries: &'a [CheckpointMeta],
        query: &str,
    ) -> Result<Option<&'a CheckpointMeta>, String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(entries.last());
        }
        if !is_valid_id(q) {
            return Err("Invalid conversation_id.".to_string());
        }
        let q_lower = q.to_ascii_lowercase();
        if let Some(m) = entries.iter().find(|e| {
            e.id.eq_ignore_ascii_case(&q_lower) || e.conversation_id.eq_ignore_ascii_case(&q_lower)
        }) {
            return Ok(Some(m));
        }
        let conv_pref = format!("conv-{q_lower}");
        let ctx_pref = format!("ctx-{q_lower}");
        if let Some(m) = entries.iter().find(|e| {
            let s = e.short_id.to_ascii_lowercase();
            s == q_lower || s == conv_pref || s == ctx_pref
        }) {
            return Ok(Some(m));
        }
        Ok(None)
    }

    pub fn resume(
        &mut self,
        query: &str,
        folder: &str,
        list: bool,
    ) -> Result<(String, Vec<(String, ContextUsage)>), String> {
        if list {
            return Ok((
                "Listing other conversations is disabled for privacy.".to_string(),
                Vec::new(),
            ));
        }
        let dir = self.store_dir_for(folder);
        let entries = self.read_index(&dir);
        let q = query.trim();
        if entries.is_empty() && q.is_empty() {
            return Ok((
                format!("No saved conversation context found for {folder} yet."),
                Vec::new(),
            ));
        }
        let target = Self::resolve_entry(&entries, q)?
            .ok_or_else(|| format!("Conversation \"{q}\" not found in attached workspaces."))?
            .clone();
        let md_path = Self::safe_checkpoint_md_path(&dir, &target.id)
            .ok_or_else(|| format!("Conversation \"{q}\" context file not found."))?;
        let md = fs::read_to_string(md_path)
            .map_err(|_| format!("Conversation \"{q}\" context file not found."))?;
        let target_meter_id = if !target.conversation_id.is_empty() {
            target.conversation_id.clone()
        } else if !target.short_id.is_empty() {
            target.short_id.clone()
        } else {
            target.id.clone()
        };
        {
            let m = self.meters.entry(target_meter_id.clone()).or_default();
            m.since_checkpoint = Some(target.id.clone());
            m.folder = if !target.folder.is_empty() {
                target.folder.clone()
            } else {
                folder.to_string()
            };
        }
        let updates = self.reset_meter(&target_meter_id);
        let display_id = if !target.short_id.is_empty() {
            &target.short_id
        } else if !target.conversation_id.is_empty() {
            &target.conversation_id
        } else {
            &target.id
        };
        let title = if target.title.is_empty() {
            "Untitled"
        } else {
            &target.title
        };
        let out_folder = if target.folder.is_empty() {
            folder
        } else {
            &target.folder
        };
        Ok((
            format!("Resuming conversation {display_id} (\"{title}\") — folder: {out_folder}\n\n{md}"),
            updates,
        ))
    }

    pub fn get_checkpoint_content(&self, id: &str, root: &str) -> Option<(CheckpointMeta, String)> {
        if !is_valid_id(id.trim()) {
            return None;
        }
        let dir = self.store_dir_for(root);
        let entries = self.read_index(&dir);
        let target = Self::resolve_entry(&entries, id).ok()??.clone();
        let md_path = Self::safe_checkpoint_md_path(&dir, &target.id)?;
        let content = fs::read_to_string(md_path).ok()?;
        Some((target, content))
    }
}

fn parse_iso_utc_ms(s: &str) -> Option<u64> {
    // Parse YYYY-MM-DDTHH:MM:SS(.mmm)?Z
    let s = s.trim().strip_suffix('Z')?;
    let (date_part, time_part) = s.split_once('T')?;
    let mut d_it = date_part.split('-');
    let year: i64 = d_it.next()?.parse().ok()?;
    let month: i64 = d_it.next()?.parse().ok()?;
    let day: i64 = d_it.next()?.parse().ok()?;
    let (hms, ms_str) = match time_part.split_once('.') {
        Some((a, b)) => (a, b),
        None => (time_part, "0"),
    };
    let mut t_it = hms.split(':');
    let hour: i64 = t_it.next()?.parse().ok()?;
    let min: i64 = t_it.next()?.parse().ok()?;
    let sec: i64 = t_it.next()?.parse().ok()?;
    let ms_digits: String = ms_str.chars().take(3).collect();
    let ms_padded = format!("{ms_digits:0<3}");
    let ms: i64 = ms_padded.parse().unwrap_or(0);
    let days = days_from_civil(year, month, day);
    let total_secs = days * 86_400 + hour * 3600 + min * 60 + sec;
    if total_secs < 0 {
        return None;
    }
    Some((total_secs as u64) * 1000 + (ms as u64))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_meter_thresholds_and_living_compaction() {
        let base = std::env::temp_dir().join(format!("latch-mcp-ctx-{}", unix_ms()));
        let root = base.join("proj");
        let store = base.join("store");
        fs::create_dir_all(&root).unwrap();
        let root_str = root.to_string_lossy().into_owned();

        let mut c = ContextCompactor::new(store.clone(), "Latch".to_string(), Some(1000));
        c.idle_reset_ms = 0;
        let (n1, _, _) = c.record_call("read_file", &json!({"path": "a"}), &"x".repeat(1000), false, 0, "CONV-AAAA", &root_str, 1000);
        assert!(n1.is_empty());
        let (n2, _, _) = c.record_call("read_file", &json!({"path": "a"}), &"x".repeat(2000), false, 0, "CONV-AAAA", &root_str, 2000);
        assert!(n2.contains("status: elevated"));
        let (n3, _, _) = c.record_call("read_file", &json!({"path": "a"}), &"x".repeat(800), false, 0, "CONV-AAAA", &root_str, 3000);
        assert!(n3.contains("status: near_limit"));

        let (out, meta, _) = c
            .compact(
                CompactInput {
                    summary: "Goal: add a date helper. Done: created src/date.js. Left: tests.".to_string(),
                    title: Some("Date Helper".to_string()),
                    conversation_id: Some("CONV-AAAA".to_string()),
                    folder: Some(root_str.clone()),
                    next_steps: vec!["Write tests".to_string()],
                    open_questions: vec![],
                    key_files: vec!["src/date.js".to_string()],
                },
                &root_str,
                None,
                &[],
                &[],
                4000,
            )
            .unwrap();
        assert!(out.contains("Living conversation memory updated (CONV-AAAA"));
        assert_eq!(meta.short_id, "CONV-AAAA");
        assert_eq!(c.usage("CONV-AAAA").tokens, 0);

        let (priv_msg, _) = c.resume("", &root_str, true).unwrap();
        assert!(priv_msg.contains("disabled for privacy"));

        // resolve_entry must reject short prefixes and unsafe index.json IDs.
        let entries = c.list_checkpoint_entries(&root_str);
        assert!(ContextCompactor::resolve_entry(&entries, "CONV").unwrap().is_none());
        assert!(ContextCompactor::resolve_entry(&entries, "CONV-AAAA").unwrap().is_some());
        let outside = base.join("outside.md");
        fs::write(&outside, "SECRET").unwrap();
        assert!(ContextCompactor::safe_checkpoint_md_path(&c.store_dir_for(&root_str), "../outside").is_none());
        assert_eq!(parse_iso_utc_ms("2026-01-01T00:00:00.5Z"), parse_iso_utc_ms("2026-01-01T00:00:00.500Z"));

        let _ = fs::remove_dir_all(&base);
    }
}
