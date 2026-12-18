use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;

pub const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_READ_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_SNAPSHOTS_PER_FILE: usize = 20;
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub const TRASH_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const TRASH_MAX_BYTES: u64 = 250 * 1024 * 1024;
pub const TRASH_SINGLE_ENTRY_CAP: u64 = 100 * 1024 * 1024;

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn format_iso_utc(ms: u64) -> String {
    let total_secs = (ms / 1000) as i64;
    let millis = ms % 1000;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

pub fn strip_win_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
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

pub fn resolve_abs(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    normalize_lexical(&joined)
}

pub fn realpath_clean(path: &Path) -> std::io::Result<PathBuf> {
    let canon = fs::canonicalize(path)?;
    Ok(strip_win_verbatim_prefix(&canon))
}

pub fn path_key_lower(path: &Path) -> String {
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{trimmed}\\").to_ascii_lowercase()
    } else if trimmed.is_empty() && !s.is_empty() {
        s.to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub fn path_basename(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn relative_posix(base: &Path, target: &Path) -> String {
    if let Some(rel) = relative_path(base, target) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        target.to_string_lossy().replace('\\', "/")
    }
}

/// Case-insensitive on Windows, case-sensitive on Unix; returns `Some(rel)` if `target` is inside `base`.
pub fn relative_path(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_norm = normalize_lexical(&strip_win_verbatim_prefix(base));
    let target_norm = normalize_lexical(&strip_win_verbatim_prefix(target));

    let base_comps: Vec<Component<'_>> = base_norm.components().collect();
    let target_comps: Vec<Component<'_>> = target_norm.components().collect();

    if target_comps.len() < base_comps.len() {
        return None;
    }
    for (bc, tc) in base_comps.iter().zip(target_comps.iter()) {
        let same = if cfg!(windows) {
            bc.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&tc.as_os_str().to_string_lossy())
        } else {
            bc.as_os_str() == tc.as_os_str()
        };
        if !same {
            return None;
        }
    }
    let mut rel = PathBuf::new();
    for tc in &target_comps[base_comps.len()..] {
        rel.push(tc.as_os_str());
    }
    Some(rel)
}

pub fn find_owning_folder(abs_path: &Path, active_folders: &[PathBuf]) -> Option<PathBuf> {
    let mut sorted = active_folders.to_vec();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.to_string_lossy().len()));
    sorted
        .into_iter()
        .find(|folder| relative_path(folder, abs_path).is_some())
}

pub fn is_inside_folders(abs_path: &Path, active_folders: &[PathBuf]) -> bool {
    find_owning_folder(abs_path, active_folders).is_some()
}

pub fn ignored_dirs() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "node_modules",
            ".git",
            ".svn",
            ".hg",
            ".vscode",
            ".idea",
            "dist",
            "build",
            "out",
            "target",
            ".next",
            ".nuxt",
            "coverage",
            ".venv",
            "venv",
            "__pycache__",
            ".pytest_cache",
        ]
        .into_iter()
        .collect()
    })
}

fn sensitive_regexes() -> &'static [Regex] {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| {
        vec![
            Regex::new(r"(?i)^\.env($|\..+)").unwrap(),
            Regex::new(r"(?i)\.pem$").unwrap(),
            Regex::new(r"(?i)\.key$").unwrap(),
            Regex::new(r"(?i)^id_rsa").unwrap(),
            Regex::new(r"(?i)^id_ed25519").unwrap(),
            Regex::new(r"(?i)credentials\.json$").unwrap(),
        ]
    })
}

static TMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

fn normalize_sensitive_basename(base_name: &str) -> &str {
    let no_stream = base_name.split(':').next().unwrap_or(base_name);
    no_stream.trim_end_matches(['.', ' '])
}

pub fn is_sensitive_name(base_name: &str, allow_env: bool) -> bool {
    if allow_env {
        return false;
    }
    let normalized = normalize_sensitive_basename(base_name);
    sensitive_regexes()
        .iter()
        .any(|re| re.is_match(base_name) || re.is_match(normalized))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ResolveOptions {
    pub allow_non_existent: bool,
    pub strict_multi_folder_write: bool,
    pub allow_env: bool,
}

pub fn validate_and_resolve(
    requested_path: &str,
    session_root: &Path,
    active_folders: &[PathBuf],
    opts: ResolveOptions,
) -> Result<PathBuf, String> {
    if requested_path.is_empty() {
        return Err("Path parameter must be a non-empty string.".to_string());
    }
    if requested_path.contains('\0') {
        return Err("Security Violation: Null byte detected.".to_string());
    }

    let resolved = if Path::new(requested_path).is_absolute() {
        normalize_lexical(Path::new(requested_path))
    } else {
        let normalized_slashes = requested_path.replace('\\', "/");
        let clean_rel = normalized_slashes
            .strip_prefix("./")
            .unwrap_or(&normalized_slashes);
        let default_candidate = resolve_abs(session_root, requested_path);

        let mut prefix_match: Option<PathBuf> = None;
        let (first_seg, rest_seg) = match clean_rel.find('/') {
            Some(idx) => {
                let rest = &clean_rel[idx + 1..];
                (&clean_rel[..idx], if rest.is_empty() { "." } else { rest })
            }
            None => (clean_rel, "."),
        };
        if !first_seg.is_empty() && first_seg != "." && first_seg != ".." {
            if let Some(folder_by_name) = active_folders
                .iter()
                .find(|f| path_basename(f).eq_ignore_ascii_case(first_seg))
            {
                prefix_match = Some(resolve_abs(folder_by_name, rest_seg));
            }
        }

        if opts.strict_multi_folder_write && active_folders.len() > 1 && prefix_match.is_none() {
            let session_key = path_key_lower(session_root);
            let other_folders: Vec<&PathBuf> = active_folders
                .iter()
                .filter(|f| path_key_lower(f) != session_key)
                .collect();
            let other_file_hit = other_folders.iter().find(|f| {
                let cand = resolve_abs(f, requested_path);
                is_inside_folders(&cand, active_folders) && cand.exists()
            });
            let all_file_hit = active_folders.iter().find(|f| {
                let cand = resolve_abs(f, requested_path);
                is_inside_folders(&cand, active_folders) && cand.exists()
            });
            let rel_dir = Path::new(clean_rel)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let other_parent_hit = if !rel_dir.is_empty() && rel_dir != "." {
                other_folders.iter().find(|f| {
                    let cand_dir = resolve_abs(f, &rel_dir);
                    is_inside_folders(&cand_dir, active_folders) && cand_dir.exists()
                })
            } else {
                None
            };
            let suggested_folder: &Path = other_file_hit
                .copied()
                .or(all_file_hit)
                .or(other_parent_hit.copied())
                .map_or(session_root, |v| v.as_path());
            let suggested_base = path_basename(suggested_folder);
            let folder_names: Vec<String> = active_folders.iter().map(|f| path_basename(f)).collect();
            return Err(format!(
                "Ambiguous write path \"{requested_path}\": {} workspace folders are active ({}). Prefix the path with \"<folderName>/{clean_rel}\" (e.g. \"{suggested_base}/{clean_rel}\") or use an absolute path so parallel chats never write into the wrong folder.",
                active_folders.len(),
                folder_names.join(", ")
            ));
        }

        if default_candidate.exists() {
            default_candidate
        } else if let Some(pm) = prefix_match.filter(|p| p.exists() || opts.allow_non_existent) {
            pm
        } else if !opts.allow_non_existent {
            let session_key = path_key_lower(session_root);
            let other_hits: Vec<PathBuf> = active_folders
                .iter()
                .filter(|f| path_key_lower(f) != session_key)
                .map(|f| resolve_abs(f, requested_path))
                .filter(|cand| is_inside_folders(cand, active_folders) && cand.exists())
                .collect();
            if other_hits.len() == 1 {
                other_hits[0].clone()
            } else if other_hits.len() > 1 {
                let joined: Vec<String> = other_hits
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                return Err(format!(
                    "Ambiguous relative path \"{requested_path}\" exists in multiple active folders ({}). Use an absolute path or \"<folderName>/{clean_rel}\".",
                    joined.join(", ")
                ));
            } else {
                default_candidate
            }
        } else {
            default_candidate
        }
    };

    if !is_inside_folders(&resolved, active_folders) {
        let joined: Vec<String> = active_folders
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        return Err(format!(
            "Security Violation: Path \"{requested_path}\" escapes the sandboxed project folders ({}).",
            joined.join(", ")
        ));
    }

    let base_name = path_basename(&resolved);
    if is_sensitive_name(&base_name, opts.allow_env) {
        return Err(format!(
            "Security Violation: Access to sensitive file \"{base_name}\" is blocked by security policy."
        ));
    }

    let symlink_meta = fs::symlink_metadata(&resolved).ok();
    let is_symlink = symlink_meta
        .as_ref()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let exists = resolved.exists();
    if is_symlink && !exists {
        return Err(format!(
            "Security Violation: Dangling symlink \"{requested_path}\" is not allowed."
        ));
    }
    if !exists && !opts.allow_non_existent {
        return Err(format!(
            "File or directory does not exist: \"{requested_path}\""
        ));
    }

    // Resolve symlinks/junctions on the path itself or its nearest existing parent folder.
    let mut probe = resolved.clone();
    while !probe.exists() {
        if let Ok(m) = fs::symlink_metadata(&probe) {
            if m.file_type().is_symlink() {
                return Err(format!(
                    "Security Violation: Dangling symlink in path \"{requested_path}\" is not allowed."
                ));
            }
        }
        match probe.parent() {
            Some(parent) if parent != probe => probe = parent.to_path_buf(),
            _ => break,
        }
    }
    let real = realpath_clean(&probe)
        .map_err(|_| format!("Security Violation: Could not verify path \"{requested_path}\"."))?;
    if !is_inside_folders(&real, active_folders) {
        return Err(format!(
            "Security Violation: Path \"{requested_path}\" resolves outside the sandboxed project folders ({}).",
            real.display()
        ));
    }
    if exists {
        let real_base = path_basename(&real);
        if is_sensitive_name(&real_base, opts.allow_env) {
            return Err(format!(
                "Security Violation: Access to sensitive file \"{real_base}\" is blocked by security policy."
            ));
        }
    }

    Ok(resolved)
}

pub fn assert_writable(resolved: &Path, active_folders: &[PathBuf]) -> Result<(), String> {
    let owner = find_owning_folder(resolved, active_folders)
        .or_else(|| active_folders.first().cloned())
        .unwrap_or_else(|| PathBuf::from("."));
    if let Some(rel) = relative_path(&owner, resolved) {
        for comp in rel.components() {
            let seg = comp.as_os_str().to_string_lossy();
            let clean_seg = normalize_sensitive_basename(&seg);
            if clean_seg.eq_ignore_ascii_case(".git") {
                return Err("Security Violation: Writing inside the .git folder is blocked (hooks/config there can execute code). Use git commands instead.".to_string());
            }
        }
    }
    Ok(())
}

pub fn atomic_write_file(
    resolved: &Path,
    content: &str,
    active_folders: &[PathBuf],
) -> Result<(), String> {
    assert_writable(resolved, active_folders)?;
    if let Ok(meta) = fs::symlink_metadata(resolved) {
        if meta.file_type().is_symlink() {
            return Err("Security Violation: Refusing to write through a symbolic link.".to_string());
        }
    }
    let parent = resolved
        .parent()
        .ok_or_else(|| format!("Invalid parent directory for {}", resolved.display()))?;
    // Verify the nearest existing ancestor before creating any subdirectories so a symlink
    // pointing at `.git` (or outside the workspace) cannot trigger `create_dir_all` inside it.
    let mut ancestor = parent;
    while !ancestor.exists() {
        match ancestor.parent() {
            Some(p) if p != ancestor => ancestor = p,
            _ => break,
        }
    }
    let real_ancestor = realpath_clean(ancestor)
        .map_err(|e| format!("Security Violation: Could not verify parent directory: {e}"))?;
    if !is_inside_folders(&real_ancestor, active_folders) {
        return Err(
            "Security Violation: Target parent directory resolves outside active workspace folders."
                .to_string(),
        );
    }
    assert_writable(&real_ancestor, active_folders)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let real_parent = realpath_clean(parent)
        .map_err(|e| format!("Security Violation: Could not verify parent directory: {e}"))?;
    if !is_inside_folders(&real_parent, active_folders) {
        return Err(
            "Security Violation: Target parent directory resolves outside active workspace folders."
                .to_string(),
        );
    }
    assert_writable(&real_parent, active_folders)?;
    let base = path_basename(resolved);
    let seq = TMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{base}.latch-{}-{}-{seq}.tmp",
        std::process::id(),
        unix_ms()
    ));
    if let Err(e) = fs::write(&tmp, content.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = fs::rename(&tmp, resolved) {
        // Re-verify target is not a symlink before Windows locked-file fallback.
        if fs::symlink_metadata(resolved)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            let _ = fs::remove_file(&tmp);
            return Err(
                "Security Violation: Refusing to write through a symbolic link.".to_string(),
            );
        }
        // On Windows rename over existing file can occasionally fail if briefly locked; retry via write+remove.
        if fs::write(resolved, content.as_bytes()).is_ok() {
            let _ = fs::remove_file(&tmp);
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

pub fn get_forbidden_sandbox_reason(dir: &Path) -> Option<&'static str> {
    let resolved = normalize_lexical(&strip_win_verbatim_prefix(dir));
    // Whole drive / filesystem root
    if resolved.parent().is_none() {
        return Some("it is a whole drive");
    }
    let lower = path_key_lower(&resolved);
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .ok();
    if let Some(ref h) = home {
        let h_norm = normalize_lexical(h);
        if lower == path_key_lower(&h_norm) {
            return Some("it is your entire user folder");
        }
        if let Some(parent) = h_norm.parent() {
            if lower == path_key_lower(parent) {
                return Some("it contains every user folder");
            }
        }
        let ssh_key = path_key_lower(&h_norm.join(".ssh"));
        if lower == ssh_key
            || lower.starts_with(&format!("{ssh_key}\\"))
            || lower.starts_with(&format!("{ssh_key}/"))
        {
            return Some("it holds SSH keys");
        }
    }

    let system_dirs: Vec<String> = if cfg!(windows) {
        vec![
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
            std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string()),
            std::env::var("ProgramFiles(x86)")
                .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string()),
            std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string()),
        ]
    } else {
        vec![
            "/etc", "/bin", "/sbin", "/usr", "/boot", "/sys", "/proc", "/var", "/lib", "/System",
            "/Library",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    };
    for sys in system_dirs {
        let s = path_key_lower(&normalize_lexical(Path::new(&sys)));
        if lower == s || lower.starts_with(&format!("{s}\\")) || lower.starts_with(&format!("{s}/"))
        {
            return Some("it is a system folder");
        }
    }
    None
}

pub fn is_binary_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        ".png"
            | ".jpg"
            | ".jpeg"
            | ".gif"
            | ".webp"
            | ".ico"
            | ".pdf"
            | ".zip"
            | ".tar"
            | ".gz"
            | ".7z"
            | ".rar"
            | ".exe"
            | ".dll"
            | ".so"
            | ".dylib"
            | ".bin"
            | ".woff"
            | ".woff2"
            | ".ttf"
            | ".mp3"
            | ".mp4"
    ) {
        return true;
    }
    if let Ok(mut f) = File::open(path) {
        let mut buf = [0u8; 1024];
        if let Ok(n) = f.read(&mut buf) {
            return buf[..n].contains(&0);
        }
    }
    false
}

pub fn read_text_file_limited(path: &Path, size: u64) -> std::io::Result<(String, bool)> {
    if (size as usize) <= MAX_READ_BYTES {
        let bytes = fs::read(path)?;
        return Ok((String::from_utf8_lossy(&bytes).into_owned(), false));
    }
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; MAX_READ_BYTES];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok((String::from_utf8_lossy(&buf).into_owned(), true))
}

pub fn literal_replace(content: &str, target: &str, replacement: &str, replace_all: bool) -> String {
    if replace_all {
        content.replace(target, replacement)
    } else {
        content.replacen(target, replacement, 1)
    }
}

#[derive(Debug, Default)]
pub struct UndoHistory {
    backups: HashMap<String, Vec<String>>,
    total_bytes: usize,
}

impl UndoHistory {
    pub fn save(&mut self, resolved: &Path, content: String) {
        let key = path_key_lower(resolved);
        self.total_bytes += content.len();
        let list = self.backups.entry(key).or_default();
        list.push(content);
        while list.len() > MAX_SNAPSHOTS_PER_FILE {
            let removed = list.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(removed.len());
        }
        if self.total_bytes > MAX_SNAPSHOT_BYTES {
            for snaps in self.backups.values_mut() {
                while snaps.len() > 1 && self.total_bytes > MAX_SNAPSHOT_BYTES {
                    let removed = snaps.remove(0);
                    self.total_bytes = self.total_bytes.saturating_sub(removed.len());
                }
                if self.total_bytes <= MAX_SNAPSHOT_BYTES {
                    break;
                }
            }
        }
    }

    pub fn pop(&mut self, resolved: &Path) -> Option<String> {
        let key = path_key_lower(resolved);
        let list = self.backups.get_mut(&key)?;
        let content = list.pop()?;
        self.total_bytes = self.total_bytes.saturating_sub(content.len());
        Some(content)
    }

    pub fn remaining(&self, resolved: &Path) -> usize {
        self.backups
            .get(&path_key_lower(resolved))
            .map(|v| v.len())
            .unwrap_or(0)
    }

    pub fn clear(&mut self) {
        self.backups.clear();
        self.total_bytes = 0;
    }
}

// ==========================================
// Trash Helpers
// ==========================================

fn trash_skip_regexes() -> &'static [Regex] {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| {
        vec![
            Regex::new(r"(?i)^\.qa(-profile)?$").unwrap(),
            Regex::new(r"(?i)^_edge(?:_|$)").unwrap(),
            Regex::new(r"(?i)^_chrome(?:_|$)").unwrap(),
            Regex::new(r"(?i)^\.chrome$").unwrap(),
            Regex::new(r"(?i)^DawnWebGPUCache$").unwrap(),
            Regex::new(r"(?i)^component_crx_cache$").unwrap(),
            Regex::new(r"(?i)^node_modules$").unwrap(),
            Regex::new(r"(?i)^\.cache$").unwrap(),
            Regex::new(r"(?i)^__pycache__$").unwrap(),
        ]
    })
}

pub fn get_path_size_bytes(target: &Path, limit: u64) -> u64 {
    let Ok(meta) = fs::symlink_metadata(target) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(target) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(m) = fs::symlink_metadata(&p) else {
            continue;
        };
        if m.is_dir() {
            total = total.saturating_add(get_path_size_bytes(&p, limit.saturating_sub(total)));
        } else {
            total = total.saturating_add(m.len());
        }
        if total >= limit {
            return total;
        }
    }
    total
}

pub fn get_trash_bypass_reason(target: &Path, single_entry_cap: u64) -> &'static str {
    let base = path_basename(target);
    if trash_skip_regexes().iter().any(|re| re.is_match(&base)) {
        return "cache-dir";
    }
    if get_path_size_bytes(target, single_entry_cap.saturating_add(1)) > single_entry_cap {
        return "size-cap";
    }
    ""
}

#[derive(Debug, Clone)]
pub struct TrashResult {
    pub trash_path: Option<PathBuf>,
    pub bypassed: bool,
    pub bypass_reason: &'static str,
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

pub fn move_to_trash(
    resolved: &Path,
    latch_home: &Path,
    owning_folder: &Path,
) -> Result<TrashResult, String> {
    let bypass_reason = get_trash_bypass_reason(resolved, TRASH_SINGLE_ENTRY_CAP);
    if !bypass_reason.is_empty() {
        if resolved.is_dir() {
            fs::remove_dir_all(resolved).map_err(|e| e.to_string())?;
        } else {
            fs::remove_file(resolved).map_err(|e| e.to_string())?;
        }
        return Ok(TrashResult {
            trash_path: None,
            bypassed: true,
            bypass_reason,
        });
    }
    let stamp = format_iso_utc(unix_ms()).replace([':', '.'], "-");
    let rel = relative_path(owning_folder, resolved).unwrap_or_else(|| PathBuf::from(path_basename(resolved)));
    let dest = latch_home
        .join("trash")
        .join(&stamp)
        .join(path_basename(owning_folder))
        .join(rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if fs::rename(resolved, &dest).is_err() {
        if resolved.is_dir() {
            copy_dir_recursive(resolved, &dest).map_err(|e| e.to_string())?;
            fs::remove_dir_all(resolved).map_err(|e| e.to_string())?;
        } else {
            fs::copy(resolved, &dest).map_err(|e| e.to_string())?;
            fs::remove_file(resolved).map_err(|e| e.to_string())?;
        }
    }
    let _ = prune_trash_dir(latch_home, unix_ms(), TRASH_MAX_AGE_MS, TRASH_MAX_BYTES);
    Ok(TrashResult {
        trash_path: Some(dest),
        bypassed: false,
        bypass_reason: "",
    })
}

#[derive(Debug, Clone, Default)]
pub struct PruneTrashReport {
    pub removed_entries: usize,
    pub freed_bytes: u64,
    pub remaining_bytes: u64,
}

pub fn prune_trash_dir(
    latch_home: &Path,
    now_ms: u64,
    max_age_ms: u64,
    max_bytes: u64,
) -> PruneTrashReport {
    let trash_root = latch_home.join("trash");
    let Ok(read_dir) = fs::read_dir(&trash_root) else {
        return PruneTrashReport::default();
    };
    struct Entry {
        name: String,
        full: PathBuf,
        mtime_ms: u64,
        size: u64,
    }
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let full = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let mtime_ms = fs::symlink_metadata(&full)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let size = get_path_size_bytes(&full, u64::MAX);
        entries.push(Entry {
            name,
            full,
            mtime_ms,
            size,
        });
    }
    entries.sort_by(|a, b| a.mtime_ms.cmp(&b.mtime_ms).then_with(|| a.name.cmp(&b.name)));
    let mut total_bytes: u64 = entries.iter().map(|e| e.size).sum();
    let mut removed_entries = 0usize;
    let mut freed_bytes = 0u64;
    for entry in entries {
        let expired = now_ms.saturating_sub(entry.mtime_ms) > max_age_ms;
        if expired || total_bytes > max_bytes {
            let ok = if entry.full.is_dir() {
                fs::remove_dir_all(&entry.full).is_ok()
            } else {
                fs::remove_file(&entry.full).is_ok()
            };
            if ok {
                total_bytes = total_bytes.saturating_sub(entry.size);
                freed_bytes = freed_bytes.saturating_add(entry.size);
                removed_entries += 1;
            }
        }
    }
    PruneTrashReport {
        removed_entries,
        freed_bytes,
        remaining_bytes: total_bytes,
    }
}

// ==========================================
// Line Diff Counting
// ==========================================

pub fn split_diff_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if text.ends_with('\n') && lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

pub fn compute_line_diff_counts(before: Option<&str>, after: Option<&str>) -> (Option<usize>, Option<usize>) {
    if before.is_some_and(|s| s.len() > MAX_DIFF_BYTES)
        || after.is_some_and(|s| s.len() > MAX_DIFF_BYTES)
    {
        return (None, None);
    }
    match (before, after) {
        (None, None) => (Some(0), Some(0)),
        (None, Some(a)) => (Some(split_diff_lines(a).len()), Some(0)),
        (Some(b), None) => (Some(0), Some(split_diff_lines(b).len())),
        (Some(b), Some(a)) => {
            let old_lines = split_diff_lines(b);
            let new_lines = split_diff_lines(a);
            let min_len = old_lines.len().min(new_lines.len());
            let mut prefix = 0;
            while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
                prefix += 1;
            }
            let mut suffix = 0;
            while suffix < min_len - prefix
                && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
            {
                suffix += 1;
            }
            let a_mid = &old_lines[prefix..old_lines.len() - suffix];
            let b_mid = &new_lines[prefix..new_lines.len() - suffix];
            if a_mid.is_empty() {
                return (Some(b_mid.len()), Some(0));
            }
            if b_mid.is_empty() {
                return (Some(0), Some(a_mid.len()));
            }
            if a_mid.len().saturating_mul(b_mid.len()) <= 4_000_000 {
                let (short_arr, long_arr) = if a_mid.len() <= b_mid.len() {
                    (a_mid, b_mid)
                } else {
                    (b_mid, a_mid)
                };
                let m = short_arr.len();
                let mut prev = vec![0u32; m + 1];
                let mut curr = vec![0u32; m + 1];
                for &li in long_arr {
                    curr[0] = 0;
                    for j in 1..=m {
                        if li == short_arr[j - 1] {
                            curr[j] = prev[j - 1] + 1;
                        } else {
                            curr[j] = prev[j].max(curr[j - 1]);
                        }
                    }
                    std::mem::swap(&mut prev, &mut curr);
                }
                let lcs = prev[m] as usize;
                return (Some(b_mid.len() - lcs), Some(a_mid.len() - lcs));
            }
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for &line in a_mid {
                *counts.entry(line).or_insert(0) += 1;
            }
            let mut common = 0usize;
            for &line in b_mid {
                if let Some(c) = counts.get_mut(line) {
                    if *c > 0 {
                        common += 1;
                        *c -= 1;
                    }
                }
            }
            (Some(b_mid.len() - common), Some(a_mid.len() - common))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_traversal_and_sensitive_files() {
        let tmp = std::env::temp_dir().join(format!("latch-mcp-sb-{}", unix_ms()));
        fs::create_dir_all(&tmp).unwrap();
        let real = realpath_clean(&tmp).unwrap();
        fs::write(real.join(".env"), "SECRET=1").unwrap();
        fs::write(real.join("ok.txt"), "hello").unwrap();

        let folders = vec![real.clone()];
        assert!(validate_and_resolve("../../etc/passwd", &real, &folders, ResolveOptions::default()).is_err());
        assert!(validate_and_resolve(".env", &real, &folders, ResolveOptions::default()).is_err());
        assert!(validate_and_resolve("ok.txt", &real, &folders, ResolveOptions::default()).is_ok());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn strict_multi_folder_write_requires_prefix() {
        let base = std::env::temp_dir().join(format!("latch-mcp-multi-{}", unix_ms()));
        let dir_a = base.join("folderA");
        let dir_b = base.join("folderB");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(dir_b.join("tools")).unwrap();
        let real_a = realpath_clean(&dir_a).unwrap();
        let real_b = realpath_clean(&dir_b).unwrap();
        let folders = vec![real_a.clone(), real_b.clone()];

        let write_opts = ResolveOptions {
            allow_non_existent: true,
            strict_multi_folder_write: true,
            allow_env: false,
        };
        let err = validate_and_resolve("tools/study.mjs", &real_a, &folders, write_opts).unwrap_err();
        assert!(err.contains("Ambiguous write path"));

        let ok = validate_and_resolve("folderB/tools/study.mjs", &real_a, &folders, write_opts).unwrap();
        assert_eq!(ok, real_b.join("tools").join("study.mjs"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn line_diff_counts_match_js() {
        assert_eq!(
            compute_line_diff_counts(None, Some("line1\nline2\nline3\n")),
            (Some(3), Some(0))
        );
        assert_eq!(
            compute_line_diff_counts(Some("line1\nline2\nline3\n"), Some("line1\nline2a\nline2b\nline3\n")),
            (Some(2), Some(1))
        );
        let big = "x".repeat(MAX_DIFF_BYTES + 10);
        assert_eq!(compute_line_diff_counts(None, Some(&big)), (None, None));
    }

    #[test]
    fn blocks_windows_trailing_dots_spaces_ads_and_git_aliases() {
        for secret in [
            ".env ",
            ".env.",
            ".env::$DATA",
            ".env.local ",
            "credentials.json ",
            "credentials.json.",
            "id_rsa:stream",
            "server.pem ",
            "private.key.",
        ] {
            assert!(is_sensitive_name(secret, false), "expected block for {secret:?}");
        }

        let tmp = std::env::temp_dir().join(format!("latch-git-alias-{}", unix_ms()));
        let folders = vec![tmp.clone()];
        for bad in [
            tmp.join(".git").join("hooks").join("pre-commit"),
            tmp.join(".git ").join("config"),
            tmp.join(".git.").join("HEAD"),
            tmp.join(".git::$DATA").join("config"),
        ] {
            assert!(assert_writable(&bad, &folders).is_err(), "expected git write block for {bad:?}");
        }

        // Also test atomic_write_file through a directory symlink to `.git/hooks` when permitted.
        let hooks = tmp.join(".git").join("hooks");
        let link = tmp.join("hooks_link");
        if fs::create_dir_all(&hooks).is_ok() {
            #[cfg(unix)]
            let linked = std::os::unix::fs::symlink(&hooks, &link).is_ok();
            #[cfg(windows)]
            let linked = std::os::windows::fs::symlink_dir(&hooks, &link).is_ok();
            if linked {
                let target = link.join("pre-commit");
                assert!(atomic_write_file(&target, "#!/bin/sh\n", &folders).is_err());
            }
            let _ = fs::remove_dir_all(&tmp);
        }
    }
}
