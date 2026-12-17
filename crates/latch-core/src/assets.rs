use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Embedded fallback copies of core UI/brand files so a standalone `latch-desktop.exe`
/// can render `ui/index.html` and `ui/toast.html` verbatim even outside the repo.
const EMBED_INDEX_HTML: &[u8] = include_bytes!("../../../ui/index.html");
const EMBED_STYLES_CSS: &[u8] = include_bytes!("../../../ui/styles.css");
const EMBED_APP_JS: &[u8] = include_bytes!("../../../ui/app.js");
const EMBED_MD_DIFF_JS: &[u8] = include_bytes!("../../../ui/md-diff.js");
const EMBED_TOAST_HTML: &[u8] = include_bytes!("../../../ui/toast.html");
const EMBED_MOBILE_HTML: &[u8] = include_bytes!("../../../ui/mobile.html");
const EMBED_LOGO_SVG: &[u8] = include_bytes!("../../../images/latch_logo.svg");
const EMBED_LOGO_PNG: &[u8] = include_bytes!("../../../images/latch_logo.png");

#[derive(Debug, Clone)]
pub struct AssetResponse {
    pub status: u16,
    pub mime: &'static str,
    pub body: Cow<'static, [u8]>,
}

#[derive(Debug, Clone)]
pub struct AssetResolver {
    disk_root: Option<PathBuf>,
}

impl AssetResolver {
    /// Discover the Latch repo root on disk if available (for live dev reload),
    /// falling back gracefully to embedded assets when running standalone.
    /// In release builds, disk loading is disabled unless `LATCH_ASSET_ROOT` is explicitly set
    /// so an untrusted working directory cannot hijack the desktop WebView UI.
    pub fn discover() -> Self {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_root) = std::env::var("LATCH_ASSET_ROOT") {
            if !env_root.trim().is_empty() {
                candidates.push(PathBuf::from(env_root));
            }
        }
        #[cfg(debug_assertions)]
        {
            if let Ok(cwd) = std::env::current_dir() {
                candidates.push(cwd.clone());
                if let Some(parent) = cwd.parent() {
                    candidates.push(parent.to_path_buf());
                }
            }
            if let Ok(exe) = std::env::current_exe() {
                for ancestor in exe.ancestors().take(6) {
                    candidates.push(ancestor.to_path_buf());
                }
            }
            // Compile-time repo root (crates/latch-core -> ../..)
            let manifest_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..");
            candidates.push(manifest_root);
        }

        let disk_root = candidates
            .into_iter()
            .find(|p| p.join("ui").join("index.html").is_file());
        Self { disk_root }
    }

    pub fn with_disk_root(disk_root: Option<PathBuf>) -> Self {
        Self { disk_root }
    }

    pub fn disk_root(&self) -> Option<&Path> {
        self.disk_root.as_deref()
    }

    pub fn logo_png_bytes(&self) -> Cow<'static, [u8]> {
        if let Some(root) = &self.disk_root {
            if let Ok(bytes) = fs::read(root.join("images").join("latch_logo.png")) {
                return Cow::Owned(bytes);
            }
        }
        Cow::Borrowed(EMBED_LOGO_PNG)
    }

    /// Resolve a custom-protocol request path (e.g. `/ui/index.html`, `/images/latch_logo.svg`)
    /// with strict path normalization and traversal rejection.
    pub fn resolve(&self, raw_uri_path: &str) -> AssetResponse {
        let clean = match normalize_uri_path(raw_uri_path) {
            Some(p) => p,
            None => {
                return AssetResponse {
                    status: 400,
                    mime: "text/plain; charset=utf-8",
                    body: Cow::Borrowed(b"Invalid asset path"),
                }
            }
        };

        let rel = if clean.is_empty() || clean == "/" {
            "ui/index.html".to_string()
        } else {
            clean
        };

        // Allow only `ui/*` and `images/*`
        if !(rel.starts_with("ui/") || rel.starts_with("images/")) {
            return AssetResponse {
                status: 403,
                mime: "text/plain; charset=utf-8",
                body: Cow::Borrowed(b"Forbidden asset path"),
            };
        }

        let mime = mime_for_path(&rel);

        if let Some(root) = &self.disk_root {
            let full = root.join(&rel);
            if full.is_file() {
                let inside = fs::canonicalize(root)
                    .ok()
                    .zip(fs::canonicalize(&full).ok())
                    .map(|(cr, cf)| cf.starts_with(&cr))
                    .unwrap_or(false);
                if inside {
                    if let Ok(bytes) = fs::read(&full) {
                        return AssetResponse {
                            status: 200,
                            mime,
                            body: Cow::Owned(bytes),
                        };
                    }
                }
            }
        }

        if let Some(embedded) = lookup_embedded(&rel) {
            return AssetResponse {
                status: 200,
                mime,
                body: Cow::Borrowed(embedded),
            };
        }

        AssetResponse {
            status: 404,
            mime: "text/plain; charset=utf-8",
            body: Cow::Borrowed(b"Asset not found"),
        }
    }
}

fn lookup_embedded(rel: &str) -> Option<&'static [u8]> {
    match rel {
        "ui/index.html" => Some(EMBED_INDEX_HTML),
        "ui/styles.css" => Some(EMBED_STYLES_CSS),
        "ui/app.js" => Some(EMBED_APP_JS),
        "ui/md-diff.js" => Some(EMBED_MD_DIFF_JS),
        "ui/toast.html" => Some(EMBED_TOAST_HTML),
        "ui/mobile.html" => Some(EMBED_MOBILE_HTML),
        "images/latch_logo.svg" => Some(EMBED_LOGO_SVG),
        "images/latch_logo.png" => Some(EMBED_LOGO_PNG),
        _ => None,
    }
}

fn normalize_uri_path(raw: &str) -> Option<String> {
    let without_query = raw.split(['?', '#']).next().unwrap_or("");
    let trimmed = without_query.trim_start_matches('/');
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(os) => parts.push(os.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn mime_for_path(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".html") || lower.ends_with(".htm") {
        "text/html; charset=utf-8"
    } else if lower.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".json") {
        "application/json; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_core_ui_and_relative_logo() {
        let resolver = AssetResolver::with_disk_root(None);

        let idx = resolver.resolve("/ui/index.html");
        assert_eq!(idx.status, 200);
        assert_eq!(idx.mime, "text/html; charset=utf-8");
        assert!(std::str::from_utf8(&idx.body)
            .unwrap()
            .contains("Latch"));

        let logo = resolver.resolve("/ui/../images/latch_logo.svg");
        assert_eq!(logo.status, 200);
        assert_eq!(logo.mime, "image/svg+xml");

        let toast = resolver.resolve("/ui/toast.html?v=1");
        assert_eq!(toast.status, 200);
        assert!(std::str::from_utf8(&toast.body)
            .unwrap()
            .contains("toastApi"));
    }

    #[test]
    fn rejects_traversal_and_outside_paths() {
        let resolver = AssetResolver::with_disk_root(None);
        assert_eq!(resolver.resolve("/../../etc/passwd").status, 400);
        assert_eq!(resolver.resolve("/package.json").status, 403);
        assert_eq!(resolver.resolve("/ui/does-not-exist.js").status, 404);
    }
}
