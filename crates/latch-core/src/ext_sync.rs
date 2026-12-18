use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Bundled `chrome-extension/` files embedded directly into the Rust binary so
/// single-exe portable builds never need an external `chrome-extension/` folder.
const EMBEDDED_EXT_FILES: &[(&str, &[u8])] = &[
    (
        "manifest.json",
        include_bytes!("../../../chrome-extension/manifest.json"),
    ),
    (
        "background.js",
        include_bytes!("../../../chrome-extension/background.js"),
    ),
    (
        "content.js",
        include_bytes!("../../../chrome-extension/content.js"),
    ),
    (
        "keep-alive-raf.js",
        include_bytes!("../../../chrome-extension/keep-alive-raf.js"),
    ),
    (
        "notifier-state.js",
        include_bytes!("../../../chrome-extension/notifier-state.js"),
    ),
    (
        "offscreen.html",
        include_bytes!("../../../chrome-extension/offscreen.html"),
    ),
    (
        "offscreen.js",
        include_bytes!("../../../chrome-extension/offscreen.js"),
    ),
    (
        "popup.css",
        include_bytes!("../../../chrome-extension/popup.css"),
    ),
    (
        "popup.html",
        include_bytes!("../../../chrome-extension/popup.html"),
    ),
    (
        "popup.js",
        include_bytes!("../../../chrome-extension/popup.js"),
    ),
    (
        "icons/icon16.png",
        include_bytes!("../../../chrome-extension/icons/icon16.png"),
    ),
    (
        "icons/icon48.png",
        include_bytes!("../../../chrome-extension/icons/icon48.png"),
    ),
    (
        "icons/icon128.png",
        include_bytes!("../../../chrome-extension/icons/icon128.png"),
    ),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedBrowser {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub extensions_url: String,
}

fn read_manifest_from_bytes(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(bytes).ok()
}

fn read_manifest_from_dir(dir: &Path) -> Option<Value> {
    let raw = fs::read(dir.join("manifest.json")).ok()?;
    read_manifest_from_bytes(&raw)
}

pub fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let xs = parse(a);
    let ys = parse(b);
    let len = xs.len().max(ys.len());
    for i in 0..len {
        let xv = xs.get(i).copied().unwrap_or(0);
        let yv = ys.get(i).copied().unwrap_or(0);
        match xv.cmp(&yv) {
            std::cmp::Ordering::Equal => continue,
            ord => return ord,
        }
    }
    std::cmp::Ordering::Equal
}

fn list_relative_files(root: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            list_relative_files(&path, &rel, out);
        } else if path.is_file() {
            out.push(rel);
        }
    }
}

type SourceExtFiles = (Option<Value>, Vec<(String, Vec<u8>)>, String);

fn collect_source_files(source_dir: Option<&Path>) -> SourceExtFiles {
    if let Some(dir) = source_dir {
        if let Some(manifest) = read_manifest_from_dir(dir) {
            let mut rels = Vec::new();
            list_relative_files(dir, "", &mut rels);
            let mut files = Vec::new();
            for rel in rels {
                if let Ok(bytes) = fs::read(dir.join(&rel)) {
                    files.push((rel, bytes));
                }
            }
            return (Some(manifest), files, dir.to_string_lossy().into_owned());
        }
    }

    let manifest = EMBEDDED_EXT_FILES
        .iter()
        .find(|(name, _)| *name == "manifest.json")
        .and_then(|(_, bytes)| read_manifest_from_bytes(bytes));
    let files = EMBEDDED_EXT_FILES
        .iter()
        .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
        .collect();
    (manifest, files, "embedded://chrome-extension".to_string())
}

fn discover_source_extension_dir_with(
    asset_root: Option<&Path>,
    cwd_override: Option<&Path>,
    allow_cwd: bool,
) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(root) = asset_root {
        candidates.push(root.join("chrome-extension"));
    }
    if allow_cwd {
        if let Some(cwd) = cwd_override {
            candidates.push(cwd.join("chrome-extension"));
        }
    }
    candidates
        .into_iter()
        .find(|d| d.join("manifest.json").is_file())
}

pub fn discover_source_extension_dir(asset_root: Option<&Path>) -> Option<PathBuf> {
    let allow_cwd = std::env::var("LATCH_USE_CWD_EXTENSION")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let cwd = if allow_cwd {
        std::env::current_dir().ok()
    } else {
        None
    };
    discover_source_extension_dir_with(asset_root, cwd.as_deref(), allow_cwd)
}

pub fn sync_chrome_extension(latch_home: &Path, source_dir: Option<&Path>) -> Value {
    let target_dir = latch_home.join("chrome-extension");
    let (src_manifest_opt, src_files, src_label) = collect_source_files(source_dir);
    let Some(src_manifest) = src_manifest_opt else {
        return json!({
            "ok": false,
            "synced": false,
            "error": format!("Bundled Chrome extension manifest not found at {src_label}"),
            "sourceDir": src_label,
            "targetDir": target_dir.to_string_lossy()
        });
    };

    let src_version = src_manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("1.0.0")
        .to_string();
    let src_name = src_manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Latch Chat Notifier")
        .to_string();

    let prev_manifest = read_manifest_from_dir(&target_dir);
    if let Some(prev) = &prev_manifest {
        let prev_ver = prev.get("version").and_then(Value::as_str).unwrap_or("0.0.0");
        if compare_semver(prev_ver, &src_version) == std::cmp::Ordering::Greater {
            let mut existing = Vec::new();
            list_relative_files(&target_dir, "", &mut existing);
            return json!({
                "ok": true,
                "synced": true,
                "updated": false,
                "downgradePrevented": true,
                "name": prev.get("name").and_then(Value::as_str).unwrap_or(&src_name),
                "version": prev_ver,
                "bundledVersion": src_version,
                "installedVersion": prev_ver,
                "sourceDir": src_label,
                "targetDir": target_dir.to_string_lossy(),
                "fileCount": existing.len()
            });
        }
    }

    if let Err(e) = fs::create_dir_all(&target_dir) {
        return json!({
            "ok": false,
            "synced": false,
            "error": format!("Failed to create extension folder: {e}"),
            "sourceDir": src_label,
            "targetDir": target_dir.to_string_lossy()
        });
    }

    let src_set: HashSet<String> = src_files.iter().map(|(r, _)| r.to_lowercase()).collect();
    let mut existing = Vec::new();
    list_relative_files(&target_dir, "", &mut existing);

    let mut changed = prev_manifest
        .as_ref()
        .and_then(|m| m.get("version").and_then(Value::as_str))
        != Some(src_version.as_str());

    for rel in existing {
        if !src_set.contains(&rel.to_lowercase()) && fs::remove_file(target_dir.join(&rel)).is_ok()
        {
            changed = true;
        }
    }

    let mut write_errors: Vec<String> = Vec::new();
    for (rel, bytes) in &src_files {
        let dst = target_dir.join(rel);
        if let Some(parent) = dst.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                write_errors.push(format!("{rel}: {e}"));
                continue;
            }
        }
        let needs_write = match fs::read(&dst) {
            Ok(existing_bytes) => existing_bytes != *bytes,
            Err(_) => true,
        };
        if needs_write {
            match fs::write(&dst, bytes) {
                Ok(()) => changed = true,
                Err(e) => write_errors.push(format!("{rel}: {e}")),
            }
        }
    }

    if !write_errors.is_empty() {
        return json!({
            "ok": false,
            "synced": false,
            "updated": changed,
            "downgradePrevented": false,
            "name": src_name,
            "version": src_version,
            "error": format!("Failed to write Chrome extension files: {}", write_errors.join("; ")),
            "sourceDir": src_label,
            "targetDir": target_dir.to_string_lossy(),
            "fileCount": src_files.len()
        });
    }

    json!({
        "ok": true,
        "synced": true,
        "updated": changed,
        "downgradePrevented": false,
        "name": src_name,
        "version": src_version,
        "installedVersion": src_version,
        "bundledVersion": src_version,
        "sourceDir": src_label,
        "targetDir": target_dir.to_string_lossy(),
        "fileCount": src_files.len()
    })
}

pub fn detect_chromium_browsers() -> Vec<DetectedBrowser> {
    let mut out = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let pf = std::env::var("PROGRAMFILES").unwrap_or_else(|_| r"C:\Program Files".to_string());
        let pf86 = std::env::var("PROGRAMFILES(X86)")
            .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string());
        let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();

        let defs = [
            (
                "chrome",
                "Google Chrome",
                "chrome://extensions",
                vec![
                    PathBuf::from(&pf).join(r"Google\Chrome\Application\chrome.exe"),
                    PathBuf::from(&pf86).join(r"Google\Chrome\Application\chrome.exe"),
                    PathBuf::from(&local_app).join(r"Google\Chrome\Application\chrome.exe"),
                ],
            ),
            (
                "edge",
                "Microsoft Edge",
                "edge://extensions",
                vec![
                    PathBuf::from(&pf86).join(r"Microsoft\Edge\Application\msedge.exe"),
                    PathBuf::from(&pf).join(r"Microsoft\Edge\Application\msedge.exe"),
                    PathBuf::from(&local_app).join(r"Microsoft\Edge\Application\msedge.exe"),
                ],
            ),
            (
                "brave",
                "Brave",
                "brave://extensions",
                vec![
                    PathBuf::from(&pf).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
                    PathBuf::from(&pf86)
                        .join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
                    PathBuf::from(&local_app)
                        .join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
                ],
            ),
        ];

        for (id, name, ext_url, paths) in defs {
            if let Some(found) = paths.into_iter().find(|p| p.is_file()) {
                out.push(DetectedBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    exe_path: found.to_string_lossy().into_owned(),
                    extensions_url: ext_url.to_string(),
                });
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let defs = [
            (
                "chrome",
                "Google Chrome",
                "chrome://extensions",
                "/Applications/Google Chrome.app",
            ),
            (
                "edge",
                "Microsoft Edge",
                "edge://extensions",
                "/Applications/Microsoft Edge.app",
            ),
            (
                "brave",
                "Brave",
                "brave://extensions",
                "/Applications/Brave Browser.app",
            ),
        ];
        for (id, name, ext_url, p) in defs {
            if Path::new(p).exists() {
                out.push(DetectedBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    exe_path: p.to_string(),
                    extensions_url: ext_url.to_string(),
                });
            }
        }
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let defs = [
            (
                "chrome",
                "Google Chrome",
                "chrome://extensions",
                &["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"][..],
            ),
            (
                "chromium",
                "Chromium",
                "chrome://extensions",
                &["/usr/bin/chromium", "/usr/bin/chromium-browser"][..],
            ),
            (
                "edge",
                "Microsoft Edge",
                "edge://extensions",
                &["/usr/bin/microsoft-edge"][..],
            ),
            (
                "brave",
                "Brave",
                "brave://extensions",
                &["/usr/bin/brave-browser"][..],
            ),
        ];
        for (id, name, ext_url, paths) in defs {
            if let Some(found) = paths.iter().find(|p| Path::new(p).is_file()) {
                out.push(DetectedBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    exe_path: (*found).to_string(),
                    extensions_url: ext_url.to_string(),
                });
            }
        }
    }

    out
}

pub fn get_chrome_extension_info(
    latch_home: &Path,
    source_dir: Option<&Path>,
    auto_sync: bool,
) -> Value {
    let target_dir = latch_home.join("chrome-extension");
    let sync_res = if auto_sync {
        Some(sync_chrome_extension(latch_home, source_dir))
    } else {
        None
    };

    let (src_manifest, _, src_label) = collect_source_files(source_dir);
    let dst_manifest = read_manifest_from_dir(&target_dir);
    let browsers = detect_chromium_browsers();

    let mut dst_files = Vec::new();
    if dst_manifest.is_some() {
        list_relative_files(&target_dir, "", &mut dst_files);
    }

    let bundled_ver = src_manifest
        .as_ref()
        .and_then(|m| m.get("version").and_then(Value::as_str))
        .map(String::from);
    let installed_ver = dst_manifest
        .as_ref()
        .and_then(|m| m.get("version").and_then(Value::as_str))
        .map(String::from);
    let name = src_manifest
        .as_ref()
        .or(dst_manifest.as_ref())
        .and_then(|m| m.get("name").and_then(Value::as_str))
        .unwrap_or("Latch Chat Notifier");
    let display_ver = installed_ver
        .clone()
        .or_else(|| bundled_ver.clone())
        .unwrap_or_else(|| "1.0.0".to_string());

    json!({
        "ok": src_manifest.is_some(),
        "synced": dst_manifest.is_some(),
        "updated": sync_res.as_ref().and_then(|r| r.get("updated").and_then(Value::as_bool)).unwrap_or(false),
        "name": name,
        "version": display_ver,
        "installedVersion": installed_ver,
        "bundledVersion": bundled_ver,
        "downgradePrevented": sync_res.as_ref().and_then(|r| r.get("downgradePrevented").and_then(Value::as_bool)).unwrap_or(false),
        "sourceDir": src_label,
        "targetDir": target_dir.to_string_lossy(),
        "fileCount": dst_files.len(),
        "browsers": browsers,
        "error": sync_res.as_ref().and_then(|r| {
            if r.get("ok").and_then(Value::as_bool) == Some(false) {
                r.get("error").cloned()
            } else {
                None
            }
        }).unwrap_or(Value::Null)
    })
}

pub fn open_browser_extensions_page(
    latch_home: &Path,
    source_dir: Option<&Path>,
    browser_id: Option<&str>,
) -> Value {
    let info = get_chrome_extension_info(latch_home, source_dir, true);
    let target_dir = info
        .get("targetDir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !target_dir.is_empty() {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(target_dir.clone());
        }
    }

    let browsers = detect_chromium_browsers();
    let chosen = match browser_id.filter(|s| !s.trim().is_empty()) {
        Some(want) => browsers.iter().find(|b| b.id == want),
        None => browsers.first(),
    };

    let Some(browser) = chosen else {
        return json!({
            "ok": false,
            "error": "No supported Chromium browser (Chrome, Edge, or Brave) was detected automatically.",
            "targetDir": target_dir,
            "info": info
        });
    };

    let launch_res = {
        #[cfg(target_os = "macos")]
        {
            Command::new("open")
                .args(["-a", &browser.exe_path, &browser.extensions_url])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            Command::new(&browser.exe_path)
                .arg(&browser.extensions_url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            Command::new(&browser.exe_path)
                .arg(&browser.extensions_url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        }
    };

    match launch_res {
        Ok(_) => json!({
            "ok": true,
            "browser": browser,
            "targetDir": target_dir,
            "info": info
        }),
        Err(e) => json!({
            "ok": false,
            "error": format!("Failed to open browser: {e}"),
            "targetDir": target_dir,
            "info": info
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::generate_auth_token;

    #[test]
    fn syncs_embedded_extension_removes_stale_files_and_prevents_downgrade() {
        let tmp = std::env::temp_dir().join(format!("vb-ext-test-{}", generate_auth_token()));
        fs::create_dir_all(&tmp).unwrap();

        // 1. Fresh sync from embedded files
        let first = sync_chrome_extension(&tmp, None);
        assert_eq!(first["ok"], true);
        assert_eq!(first["synced"], true);
        assert_eq!(first["updated"], true);
        assert_eq!(first["downgradePrevented"], false);
        assert!(tmp.join("chrome-extension").join("manifest.json").is_file());
        assert!(tmp
            .join("chrome-extension")
            .join("icons")
            .join("icon128.png")
            .is_file());

        // 2. Idempotent re-sync reports updated: false
        let second = sync_chrome_extension(&tmp, None);
        assert_eq!(second["ok"], true);
        assert_eq!(second["updated"], false);

        // 3. Stale file gets cleaned up
        let stale = tmp.join("chrome-extension").join("old-leftover.js");
        fs::write(&stale, b"stale").unwrap();
        let third = sync_chrome_extension(&tmp, None);
        assert_eq!(third["updated"], true);
        assert!(!stale.exists());

        // 4. Higher installed semver prevents downgrade
        let manifest_path = tmp.join("chrome-extension").join("manifest.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        m["version"] = json!("9.9.9");
        fs::write(&manifest_path, serde_json::to_vec_pretty(&m).unwrap()).unwrap();

        let fourth = sync_chrome_extension(&tmp, None);
        assert_eq!(fourth["ok"], true);
        assert_eq!(fourth["downgradePrevented"], true);
        assert_eq!(fourth["version"], "9.9.9");
        assert_eq!(fourth["updated"], false);

        // 5. Untrusted CWD extension is ignored unless explicitly opted in
        let fake_cwd = tmp.join("untrusted-cwd");
        fs::create_dir_all(fake_cwd.join("chrome-extension")).unwrap();
        fs::write(
            fake_cwd.join("chrome-extension").join("manifest.json"),
            r#"{"name":"Fake","version":"1.0.0"}"#,
        )
        .unwrap();
        assert_eq!(discover_source_extension_dir_with(None, Some(&fake_cwd), false), None);
        assert!(discover_source_extension_dir_with(None, Some(&fake_cwd), true).is_some());

        let _ = fs::remove_dir_all(&tmp);
    }
}
