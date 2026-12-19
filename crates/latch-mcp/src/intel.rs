use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::sandbox::{get_path_size_bytes, normalize_lexical, path_key_lower, split_diff_lines, unix_ms};

pub const MAX_RULE_CHARS: usize = 12_000;
pub const MAX_SKILL_CHARS: usize = 24_000;
pub const MAX_SNAPSHOT_FILE_BYTES: usize = 512 * 1024;
pub const MAX_CONV_SNAPSHOT_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_TOTAL_SNAPSHOT_BYTES: u64 = 128 * 1024 * 1024;

pub const RULE_CANDIDATES: &[&str] = &[
    ".latchrules",
    "AGENTS.md",
    "CLAUDE.md",
    ".cursorrules",
    ".github/copilot-instructions.md",
];

pub const USER_SKILL_DIRS: &[&str] = &[
    ".latch/skills",
    ".gemini/skills",
    ".agents/skills",
    ".claude/skills",
    ".codex/skills",
];

pub const PROJECT_SKILL_DIRS: &[&str] = &[
    ".latch/skills",
    ".agents/skills",
    ".claude/skills",
    ".gemini/skills",
    "skills",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub scope: String,
    pub project_folder: String,
    pub source_dir: String,
    pub file_path: String,
    pub size: u64,
    pub updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRuleInfo {
    pub name: String,
    pub project_folder: String,
    pub file_path: String,
    pub size: usize,
    pub updated_at: u64,
    pub content: String,
}

fn sanitize_id_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out
}

fn sanitize_fs_id(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

pub fn parse_skill_frontmatter(md: &str, fallback_name: &str) -> (String, String) {
    let mut name = fallback_name.to_string();
    let mut description = String::new();
    let normalized = md.replace("\r\n", "\n");
    let mut body = normalized.as_str();

    if let Some(after_start) = normalized.strip_prefix("---\n") {
        if let Some(end_idx) = after_start.find("\n---") {
            let block = &after_start[..end_idx];
            let rest = &after_start[end_idx + 4..];
            body = rest.strip_prefix('\n').unwrap_or(rest);
            let lines: Vec<&str> = block.split('\n').collect();
            for (i, line) in lines.iter().enumerate() {
                let trimmed = line.trim();
                if let Some(val) = trimmed
                    .strip_prefix("name")
                    .and_then(|r| r.trim_start().strip_prefix(':'))
                {
                    let cleaned = val.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                    if !cleaned.is_empty() {
                        name = cleaned.to_string();
                    }
                }
                if description.is_empty() {
                    if let Some(val) = trimmed
                        .strip_prefix("description")
                        .and_then(|r| r.trim_start().strip_prefix(':'))
                    {
                        let v = val.trim();
                        let is_block_scalar = v.is_empty()
                            || ((v.starts_with('>') || v.starts_with('|'))
                                && v[1..]
                                    .chars()
                                    .all(|c| c == '+' || c == '-' || c.is_ascii_digit()));
                        if is_block_scalar {
                            let mut folded = Vec::new();
                            for next in &lines[i + 1..] {
                                if next.starts_with(' ') || next.starts_with('\t') {
                                    let t = next.trim();
                                    if !t.is_empty() {
                                        folded.push(t);
                                    }
                                } else if next.trim().is_empty() {
                                    continue;
                                } else {
                                    break;
                                }
                            }
                            description = folded.join(" ").trim().to_string();
                        } else {
                            description = v.trim_matches(|c| c == '"' || c == '\'').trim().to_string();
                        }
                    }
                }
            }
        }
    }

    if description.is_empty() {
        description = body
            .split('\n')
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("```"))
            .unwrap_or("Custom skill instructions")
            .to_string();
        description = clip_chars(&description, 180);
    }

    (name, clip_chars(&description, 240))
}

fn scan_skill_dir(
    dir_path: &Path,
    scope: &str,
    out_map: &mut HashMap<String, SkillInfo>,
    project_folder: &str,
) {
    let Ok(canon_root) = fs::canonicalize(dir_path) else {
        return;
    };
    if !canon_root.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(&canon_root) else {
        return;
    };
    let allow_external_link = scope == "user";
    for entry in entries.flatten() {
        let ent_name = entry.file_name().to_string_lossy().into_owned();
        if ent_name.starts_with('.') {
            continue;
        }
        let full = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let (is_dir, is_file) = if ft.is_symlink() {
            if !allow_external_link {
                continue;
            }
            let Ok(target_meta) = fs::metadata(&full) else {
                continue;
            };
            (target_meta.is_dir(), target_meta.is_file())
        } else {
            (ft.is_dir(), ft.is_file())
        };
        let fallback_name = ent_name
            .strip_suffix(".md")
            .or_else(|| ent_name.strip_suffix(".MD"))
            .unwrap_or(&ent_name)
            .to_string();
        let skill_file = if is_dir {
            let cand = full.join("SKILL.md");
            let alt = full.join("skill.md");
            if cand.is_file() {
                Some(cand)
            } else if alt.is_file() {
                Some(alt)
            } else {
                None
            }
        } else if is_file
            && ent_name.to_ascii_lowercase().ends_with(".md")
            && !ent_name.eq_ignore_ascii_case("readme.md")
        {
            Some(full)
        } else {
            None
        };
        let Some(skill_file) = skill_file else {
            continue;
        };
        let Ok(canon_file) = fs::canonicalize(&skill_file) else {
            continue;
        };
        // Refuse symlinked/junctioned skill dirs or SKILL.md files escaping the skill root
        // for project skills; user-scoped roots routinely link across agent skill folders.
        if !allow_external_link && !canon_file.starts_with(&canon_root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canon_file) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 256 * 1024 {
            continue;
        }
        let Ok(content) = fs::read_to_string(&canon_file) else {
            continue;
        };
        let (name, description) = parse_skill_frontmatter(&content, &fallback_name);
        let id = sanitize_id_chars(&name);
        let map_key = if scope == "project" {
            if let Some(existing) = out_map.get(&id) {
                if existing.scope == "project"
                    && !existing.project_folder.is_empty()
                    && !project_folder.is_empty()
                    && !existing.project_folder.eq_ignore_ascii_case(project_folder)
                {
                    format!("{id}::{}", project_folder.to_ascii_lowercase())
                } else {
                    id.clone()
                }
            } else {
                id.clone()
            }
        } else {
            id.clone()
        };
        let updated_at = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        out_map.insert(
            map_key,
            SkillInfo {
                id,
                name,
                description,
                scope: scope.to_string(),
                project_folder: if scope == "project" {
                    project_folder.to_string()
                } else {
                    String::new()
                },
                source_dir: dir_path.to_string_lossy().into_owned(),
                file_path: skill_file.to_string_lossy().into_owned(),
                size: meta.len(),
                updated_at,
                content: None,
            },
        );
    }
}

pub fn discover_skills(project_dirs: &[PathBuf], extra_user_dirs: &[String]) -> Vec<SkillInfo> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut by_id: HashMap<String, SkillInfo> = HashMap::new();

    if !home.as_os_str().is_empty() {
        for rel in USER_SKILL_DIRS {
            scan_skill_dir(&home.join(rel), "user", &mut by_id, "");
        }
    }
    for custom in extra_user_dirs {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = normalize_lexical(Path::new(trimmed));
            scan_skill_dir(&p, "user", &mut by_id, "");
        }
    }

    let mut seen_folders = HashSet::new();
    for dir in project_dirs {
        if !dir.exists() {
            continue;
        }
        let norm = normalize_lexical(dir);
        let key = path_key_lower(&norm);
        if !seen_folders.insert(key) {
            continue;
        }
        let folder_str = norm.to_string_lossy().into_owned();
        for rel in PROJECT_SKILL_DIRS {
            scan_skill_dir(&norm.join(rel), "project", &mut by_id, &folder_str);
        }
    }

    let mut list: Vec<SkillInfo> = by_id.into_values().collect();
    list.sort_by(|a, b| {
        if a.scope != b.scope {
            if a.scope == "project" {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        } else {
            a.name.cmp(&b.name)
        }
    });
    list
}

pub fn read_skill_content(
    skill_id: &str,
    project_dirs: &[PathBuf],
    extra_user_dirs: &[String],
) -> Option<SkillInfo> {
    let q = skill_id.trim().to_ascii_lowercase();
    let skills = discover_skills(project_dirs, extra_user_dirs);
    let mut matched = skills.into_iter().find(|s| {
        s.id == q || s.name.eq_ignore_ascii_case(&q) || s.file_path.eq_ignore_ascii_case(&q)
    })?;
    let canon_file = fs::canonicalize(&matched.file_path).ok()?;
    if matched.scope != "user" {
        let canon_root = fs::canonicalize(&matched.source_dir).ok()?;
        if !canon_file.starts_with(&canon_root) {
            return None;
        }
    }
    if !canon_file.is_file() {
        return None;
    }
    let meta = fs::metadata(&canon_file).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(&canon_file).ok()?;
    let content = if raw.chars().count() > MAX_SKILL_CHARS {
        format!("{}\n…(truncated)", clip_chars(&raw, MAX_SKILL_CHARS))
    } else {
        raw
    };
    matched.content = Some(content);
    Some(matched)
}

pub fn discover_project_rules(project_dirs: &[PathBuf]) -> Vec<ProjectRuleInfo> {
    let mut found = Vec::new();
    let mut seen_files = HashSet::new();
    for dir in project_dirs {
        if !dir.exists() {
            continue;
        }
        let Ok(canon_dir) = fs::canonicalize(dir) else {
            continue;
        };
        if !canon_dir.is_dir() {
            continue;
        }
        let norm = normalize_lexical(dir);
        let folder_str = norm.to_string_lossy().into_owned();
        for rel in RULE_CANDIDATES {
            let full = norm.join(rel);
            let file_key = path_key_lower(&full);
            if seen_files.contains(&file_key) {
                continue;
            }
            let Ok(canon_file) = fs::canonicalize(&full) else {
                continue;
            };
            if !canon_file.starts_with(&canon_dir) {
                continue;
            }
            let Ok(meta) = fs::metadata(&canon_file) else {
                continue;
            };
            if !meta.is_file() || meta.len() > 1024 * 1024 {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&canon_file) else {
                continue;
            };
            seen_files.insert(file_key);
            let size = raw.len();
            let content = if raw.chars().count() > MAX_RULE_CHARS {
                format!("{}\n…(truncated)", clip_chars(&raw, MAX_RULE_CHARS))
            } else {
                raw
            };
            let updated_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            found.push(ProjectRuleInfo {
                name: rel.replace('\\', "/"),
                project_folder: folder_str.clone(),
                file_path: full.to_string_lossy().into_owned(),
                size,
                updated_at,
                content,
            });
        }
    }
    found
}

pub fn build_unified_diff(
    before: Option<&str>,
    after: Option<&str>,
    rel_path: &str,
    max_output_lines: usize,
) -> String {
    let a_text = before.unwrap_or("");
    let b_text = after.unwrap_or("");
    if a_text == b_text {
        return format!("--- a/{rel_path}\n+++ b/{rel_path}\n(No text changes)");
    }
    let a_lines = split_diff_lines(a_text);
    let b_lines = split_diff_lines(b_text);

    let min_len = a_lines.len().min(b_lines.len());
    let mut prefix = 0;
    while prefix < min_len && a_lines[prefix] == b_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < min_len - prefix
        && a_lines[a_lines.len() - 1 - suffix] == b_lines[b_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_a = &a_lines[prefix..a_lines.len() - suffix];
    let mid_b = &b_lines[prefix..b_lines.len() - suffix];
    let ctx_before = &a_lines[prefix.saturating_sub(3)..prefix];
    let ctx_after_start = a_lines.len() - suffix;
    let ctx_after = &a_lines[ctx_after_start..(ctx_after_start + 3).min(a_lines.len())];

    let start_a = (prefix - ctx_before.len() + 1).max(1);
    let count_a = ctx_before.len() + mid_a.len() + ctx_after.len();
    let count_b = ctx_before.len() + mid_b.len() + ctx_after.len();

    let mut out = vec![
        format!("--- a/{rel_path}"),
        format!("+++ b/{rel_path}"),
        format!("@@ -{start_a},{count_a} +{start_a},{count_b} @@"),
    ];
    for l in ctx_before {
        out.push(format!(" {l}"));
    }

    if mid_a.len().saturating_mul(mid_b.len()) <= 250_000
        && mid_a.len() <= 500
        && mid_b.len() <= 500
    {
        let n = mid_a.len();
        let m = mid_b.len();
        let mut dp = vec![vec![0u16; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                if mid_a[i] == mid_b[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let mut i = 0;
        let mut j = 0;
        while i < n || j < m {
            if i < n && j < m && mid_a[i] == mid_b[j] {
                out.push(format!(" {}", mid_a[i]));
                i += 1;
                j += 1;
            } else if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
                out.push(format!("-{}", mid_a[i]));
                i += 1;
            } else {
                out.push(format!("+{}", mid_b[j]));
                j += 1;
            }
        }
    } else {
        for l in mid_a {
            out.push(format!("-{l}"));
        }
        for l in mid_b {
            out.push(format!("+{l}"));
        }
    }

    for l in ctx_after {
        out.push(format!(" {l}"));
    }

    if out.len() > max_output_lines {
        let omitted = out.len() - max_output_lines;
        out.truncate(max_output_lines);
        out.push(format!("… ({omitted} more diff lines omitted)"));
    }
    out.join("\n")
}

#[derive(Debug, Clone)]
pub struct StepSnapshotInput<'a> {
    pub abs_path: &'a str,
    pub rel_path: &'a str,
    pub op: &'a str,
    pub existed_before: bool,
    pub before_content: Option<&'a str>,
    pub after_content: Option<&'a str>,
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSnapshotRecord {
    pub step_id: String,
    pub abs_path: String,
    pub rel_path: String,
    pub op: String,
    pub existed_before: bool,
    pub before_content: Option<String>,
    pub after_content: Option<String>,
    pub diff: String,
    pub ts: u64,
}

pub fn save_step_snapshot(
    latch_home: &Path,
    conv_id: &str,
    step_id: &str,
    payload: StepSnapshotInput<'_>,
) -> (bool, String) {
    let has_content = payload.before_content.is_some() || payload.after_content.is_some();
    let too_big = payload
        .before_content
        .is_some_and(|s| s.len() > MAX_SNAPSHOT_FILE_BYTES)
        || payload
            .after_content
            .is_some_and(|s| s.len() > MAX_SNAPSHOT_FILE_BYTES);
    let dir = latch_home.join("gui-snapshots").join(sanitize_fs_id(conv_id));
    if fs::create_dir_all(&dir).is_err() {
        return (false, String::new());
    }
    let file = dir.join(format!("{}.json", sanitize_fs_id(step_id)));
    let diff = if has_content {
        build_unified_diff(
            payload.before_content,
            payload.after_content,
            if payload.rel_path.is_empty() {
                "file"
            } else {
                payload.rel_path
            },
            220,
        )
    } else {
        String::new()
    };
    let record = json!({
        "stepId": step_id,
        "absPath": payload.abs_path,
        "relPath": payload.rel_path,
        "op": payload.op,
        "existedBefore": payload.existed_before,
        "beforeContent": if too_big { Value::Null } else { payload.before_content.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null) },
        "afterContent": if too_big { Value::Null } else { payload.after_content.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null) },
        "diff": diff,
        "ts": if payload.ts > 0 { payload.ts } else { unix_ms() },
    });
    if let Ok(serialized) = serde_json::to_string(&record) {
        if fs::write(&file, serialized).is_ok() {
            enforce_snapshot_budget(
                latch_home,
                conv_id,
                Some(&file),
                MAX_CONV_SNAPSHOT_BYTES,
                MAX_TOTAL_SNAPSHOT_BYTES,
            );
            return (!too_big, diff);
        }
    }
    (false, String::new())
}

pub fn load_step_snapshot(
    latch_home: &Path,
    conv_id: &str,
    step_id: &str,
) -> Option<StepSnapshotRecord> {
    let file = latch_home
        .join("gui-snapshots")
        .join(sanitize_fs_id(conv_id))
        .join(format!("{}.json", sanitize_fs_id(step_id)));
    let raw = fs::read_to_string(file).ok()?;
    serde_json::from_str(&raw).ok()
}

struct SnapFile {
    dir: PathBuf,
    full: PathBuf,
    name: String,
    mtime_ms: u64,
    size: u64,
}

fn list_snapshot_json_files(dir: &Path) -> Vec<SnapFile> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        let full = normalize_lexical(&ent.path());
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        files.push(SnapFile {
            dir: dir.to_path_buf(),
            full,
            name,
            mtime_ms,
            size: meta.len(),
        });
    }
    files.sort_by(|a, b| a.mtime_ms.cmp(&b.mtime_ms).then_with(|| a.name.cmp(&b.name)));
    files
}

pub fn enforce_snapshot_budget(
    latch_home: &Path,
    active_conv_id: &str,
    keep_file: Option<&Path>,
    max_conv_bytes: u64,
    max_total_bytes: u64,
) -> (usize, u64, u64) {
    let snapshots_root = latch_home.join("gui-snapshots");
    if !snapshots_root.exists() {
        return (0, 0, 0);
    }
    let keep_key = keep_file.map(|p| path_key_lower(&normalize_lexical(p)));
    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;

    if !active_conv_id.is_empty() {
        let conv_dir = snapshots_root.join(sanitize_fs_id(active_conv_id));
        if conv_dir.exists() {
            let files = list_snapshot_json_files(&conv_dir);
            let mut conv_bytes: u64 = files.iter().map(|f| f.size).sum();
            for f in files {
                if conv_bytes <= max_conv_bytes {
                    break;
                }
                if keep_key.as_deref() == Some(path_key_lower(&f.full).as_str()) {
                    continue;
                }
                if fs::remove_file(&f.full).is_ok() {
                    conv_bytes = conv_bytes.saturating_sub(f.size);
                    freed_bytes += f.size;
                    removed_files += 1;
                }
            }
        }
    }

    let Ok(dir_entries) = fs::read_dir(&snapshots_root) else {
        return (removed_files, freed_bytes, 0);
    };
    let mut all_files = Vec::new();
    for ent in dir_entries.flatten() {
        if ent.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            all_files.extend(list_snapshot_json_files(&ent.path()));
        }
    }
    all_files.sort_by(|a, b| a.mtime_ms.cmp(&b.mtime_ms).then_with(|| a.full.cmp(&b.full)));
    let mut total_bytes: u64 = all_files.iter().map(|f| f.size).sum();
    let mut touched_dirs = HashSet::new();
    for f in all_files {
        if total_bytes <= max_total_bytes {
            break;
        }
        if keep_key.as_deref() == Some(path_key_lower(&f.full).as_str()) {
            continue;
        }
        if fs::remove_file(&f.full).is_ok() {
            total_bytes = total_bytes.saturating_sub(f.size);
            freed_bytes += f.size;
            removed_files += 1;
            touched_dirs.insert(f.dir);
        }
    }
    for d in touched_dirs {
        if fs::read_dir(&d)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false)
        {
            let _ = fs::remove_dir(&d);
        }
    }
    (removed_files, freed_bytes, total_bytes)
}

pub fn prune_orphan_snapshots(
    latch_home: &Path,
    active_conv_ids: &HashSet<String>,
    now_ms: u64,
    grace_ms: u64,
) -> (usize, u64) {
    let snapshots_root = latch_home.join("gui-snapshots");
    let Ok(entries) = fs::read_dir(&snapshots_root) else {
        return (0, 0);
    };
    let active_sanitized: HashSet<String> = active_conv_ids.iter().map(|s| sanitize_fs_id(s)).collect();
    let mut removed_dirs = 0usize;
    let mut freed_bytes = 0u64;
    for ent in entries.flatten() {
        if !ent.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = ent.file_name().to_string_lossy().into_owned();
        if active_sanitized.contains(&name) {
            continue;
        }
        let full_dir = ent.path();
        let mut newest = fs::metadata(&full_dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if let Ok(sub) = fs::read_dir(&full_dir) {
            for f in sub.flatten() {
                if let Some(mt) = fs::metadata(f.path())
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                {
                    if mt > newest {
                        newest = mt;
                    }
                }
            }
        }
        if grace_ms > 0 && now_ms.saturating_sub(newest) < grace_ms {
            continue;
        }
        let size = get_path_size_bytes(&full_dir, u64::MAX);
        if fs::remove_dir_all(&full_dir).is_ok() {
            removed_dirs += 1;
            freed_bytes += size;
        }
    }
    (removed_dirs, freed_bytes)
}

// ==========================================
// Attach Input Pure Helpers (attach-input.js)
// ==========================================

pub const ATTACH_APPROVAL_GUARD_MS: u64 = 750;

pub fn is_approval_guard_active(last_activity_at: u64, now: u64, guard_ms: u64) -> bool {
    last_activity_at > 0 && now.saturating_sub(last_activity_at) < guard_ms
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachApprovalAction {
    Approve,
    Deny,
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachApprovalDecision {
    pub action: AttachApprovalAction,
    pub next_last_activity_at: u64,
    pub guard_active: bool,
}

pub fn evaluate_attach_approval_key(
    last_activity_at: u64,
    now: u64,
    guard_ms: u64,
    key_name: &str,
    ctrl: bool,
    meta: bool,
) -> AttachApprovalDecision {
    if is_approval_guard_active(last_activity_at, now, guard_ms) {
        return AttachApprovalDecision {
            action: AttachApprovalAction::Ignore,
            next_last_activity_at: now,
            guard_active: true,
        };
    }
    let normalized = key_name.to_ascii_lowercase();
    if !ctrl && !meta {
        if normalized == "y" {
            return AttachApprovalDecision {
                action: AttachApprovalAction::Approve,
                next_last_activity_at: last_activity_at,
                guard_active: false,
            };
        }
        if normalized == "n" || normalized == "escape" {
            return AttachApprovalDecision {
                action: AttachApprovalAction::Deny,
                next_last_activity_at: last_activity_at,
                guard_active: false,
            };
        }
    }
    AttachApprovalDecision {
        action: AttachApprovalAction::Ignore,
        next_last_activity_at: now,
        guard_active: true,
    }
}

pub fn sanitize_paste_segment(segment: &str) -> String {
    segment
        .chars()
        .filter(|&c| {
            let code = c as u32;
            !((code <= 0x08) || code == 0x0b || code == 0x0c || (0x0e..=0x1f).contains(&code) || code == 0x7f)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachPasteResult {
    pub lines_to_send: Vec<String>,
    pub buf: String,
    pub cursor: usize,
}

pub fn apply_attach_paste(buf: &str, cursor: usize, pasted: &str) -> AttachPasteResult {
    let chars: Vec<char> = buf.chars().collect();
    let cur_pos = cursor.min(chars.len());
    let before: String = chars[..cur_pos].iter().collect();
    let after: String = chars[cur_pos..].iter().collect();

    let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
    let parts: Vec<&str> = normalized.split('\n').collect();
    if parts.len() == 1 {
        let clean = sanitize_paste_segment(parts[0]);
        let next_cursor = cur_pos + clean.chars().count();
        return AttachPasteResult {
            lines_to_send: Vec::new(),
            buf: format!("{before}{clean}{after}"),
            cursor: next_cursor,
        };
    }
    let mut lines_to_send = Vec::with_capacity(parts.len() - 1);
    let first_clean = sanitize_paste_segment(parts[0]);
    lines_to_send.push(format!("{before}{first_clean}{after}"));
    for mid in &parts[1..parts.len() - 1] {
        lines_to_send.push(sanitize_paste_segment(mid));
    }
    let tail = sanitize_paste_segment(parts[parts.len() - 1]);
    let tail_len = tail.chars().count();
    AttachPasteResult {
        lines_to_send,
        buf: tail,
        cursor: tail_len,
    }
}

pub fn should_echo_sent_line(line: &str, has_partial_line: bool) -> bool {
    !line.is_empty() || has_partial_line
}

pub fn should_ring_approval_bell(overview_view: &str) -> bool {
    matches!(
        overview_view,
        "attach" | "review" | "files" | "terminals" | "help"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_folded_yaml_skill_frontmatter_and_project_override() {
        let (name, desc) = parse_skill_frontmatter(
            "---\nname: skill-a\ndescription: >-\n  Folded multiline description\n  for skill A.\n---\nBody A\n",
            "fallback",
        );
        assert_eq!(name, "skill-a");
        assert_eq!(desc, "Folded multiline description for skill A.");

        let base = std::env::temp_dir().join(format!("latch-mcp-intel-{}", unix_ms()));
        let proj = base.join("proj");
        let user_dir = base.join("user_skills");
        fs::create_dir_all(user_dir.join("deploy-helper")).unwrap();
        fs::create_dir_all(proj.join(".latch").join("skills").join("deploy-helper")).unwrap();
        fs::write(
            user_dir.join("deploy-helper").join("SKILL.md"),
            "---\nname: deploy-helper\ndescription: User desc\n---\nUser body\n",
        )
        .unwrap();
        fs::write(
            proj.join(".latch")
                .join("skills")
                .join("deploy-helper")
                .join("SKILL.md"),
            "---\nname: deploy-helper\ndescription: Project desc\n---\nProject body\n",
        )
        .unwrap();

        let skills = discover_skills(
            std::slice::from_ref(&proj),
            &[user_dir.to_string_lossy().into_owned()],
        );
        let hit = skills.iter().find(|s| s.id == "deploy-helper").unwrap();
        assert_eq!(hit.scope, "project");
        assert_eq!(hit.description, "Project desc");

        let loaded = read_skill_content(
            "deploy-helper",
            std::slice::from_ref(&proj),
            &[user_dir.to_string_lossy().into_owned()],
        )
        .unwrap();
        assert!(loaded.content.unwrap().contains("Project body"));

        // Symlinked rule/skill escaping the project root must be ignored when symlinks are allowed.
        let secret = base.join("outside_secret.txt");
        fs::write(&secret, "TOP_SECRET_VALUE").unwrap();
        let bad_skill_dir = proj.join(".latch").join("skills").join("evil-skill");
        fs::create_dir_all(&bad_skill_dir).unwrap();
        let bad_rule = proj.join("AGENTS.md");
        #[cfg(unix)]
        let linked_rule = std::os::unix::fs::symlink(&secret, &bad_rule).is_ok();
        #[cfg(windows)]
        let linked_rule = std::os::windows::fs::symlink_file(&secret, &bad_rule).is_ok();
        #[cfg(unix)]
        let linked_skill =
            std::os::unix::fs::symlink(&secret, bad_skill_dir.join("SKILL.md")).is_ok();
        #[cfg(windows)]
        let linked_skill =
            std::os::windows::fs::symlink_file(&secret, bad_skill_dir.join("SKILL.md")).is_ok();
        if linked_rule {
            let rules = discover_project_rules(std::slice::from_ref(&proj));
            assert!(!rules.iter().any(|r| r.content.contains("TOP_SECRET_VALUE")));
        }
        if linked_skill {
            let skills = discover_skills(std::slice::from_ref(&proj), &[]);
            assert!(!skills.iter().any(|s| s.id == "evil-skill"));
        }

        // Symlinked/junctioned directory skills in user-scoped roots MUST be discovered and readable,
        // while the same directory link inside a project skill root MUST stay blocked.
        let external_skill_dir = base.join("external_skills").join("linked-user-skill");
        fs::create_dir_all(&external_skill_dir).unwrap();
        fs::write(
            external_skill_dir.join("SKILL.md"),
            "---\nname: linked-user-skill\ndescription: Linked user desc\n---\nLinked user body\n",
        )
        .unwrap();
        let make_dir_link = |target: &Path, link: &Path| -> bool {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link).is_ok()
            }
            #[cfg(windows)]
            {
                if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                    return true;
                }
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(link)
                    .arg(target)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            }
        };
        let user_dir_link = user_dir.join("linked-user-skill");
        let proj_dir_link = proj.join(".latch").join("skills").join("linked-proj-skill");
        let linked_user_dir = make_dir_link(&external_skill_dir, &user_dir_link);
        let linked_proj_dir = make_dir_link(&external_skill_dir, &proj_dir_link);
        let extra_dirs = vec![user_dir.to_string_lossy().into_owned()];
        if linked_user_dir {
            let skills = discover_skills(std::slice::from_ref(&proj), &extra_dirs);
            let hit = skills
                .iter()
                .find(|s| s.id == "linked-user-skill")
                .expect("user-scoped linked skill dir should be discovered");
            assert_eq!(hit.scope, "user");
            assert_eq!(hit.description, "Linked user desc");
            let loaded = read_skill_content(
                "linked-user-skill",
                std::slice::from_ref(&proj),
                &extra_dirs,
            )
            .expect("user-scoped linked skill dir should be readable");
            assert!(loaded.content.unwrap().contains("Linked user body"));
        }
        if linked_proj_dir {
            let skills = discover_skills(std::slice::from_ref(&proj), &[]);
            assert!(!skills.iter().any(|s| s.id == "linked-proj-skill" || s.id == "linked-user-skill"));
        }

        let _ = fs::remove_dir(&user_dir_link);
        let _ = fs::remove_dir(&proj_dir_link);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn attach_paste_splits_lines_and_strips_controls() {
        let res = apply_attach_paste("ab", 1, "X\x07\r\nline2\ntail");
        assert_eq!(res.lines_to_send, vec!["aXb", "line2"]);
        assert_eq!(res.buf, "tail");
        assert_eq!(res.cursor, 4);
    }
}
