use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use gpui_kit::assets::AllAssets;
use gpui_kit::{App, AssetSource, Global, Result, SharedString};
use latch_core::AssetResolver;

pub const LATCH_LOGO_SVG_PATH: &str = "latch/logo.svg";
pub const LATCH_LOGO_PNG_PATH: &str = "latch/logo.png";

/// Composite GPUI `AssetSource` serving Latch's embedded logo, dynamically uploaded
/// custom brand icons, and the complete bundled Lucide icon catalog from `gpui-kit`.
#[derive(Clone)]
pub struct LatchAssets {
    resolver: Arc<AssetResolver>,
    dynamic: Arc<RwLock<HashMap<String, Vec<u8>>>>,
}

impl Global for LatchAssets {}

impl LatchAssets {
    pub fn new(resolver: Arc<AssetResolver>) -> Self {
        Self {
            resolver,
            dynamic: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Register a runtime asset (e.g. a user-uploaded SVG/PNG brand icon) under a virtual path.
    pub fn register_bytes(&self, path: impl Into<String>, bytes: Vec<u8>) {
        if let Ok(mut guard) = self.dynamic.write() {
            guard.insert(path.into(), bytes);
        }
    }

    /// Resolve a `settings.brand_icon` data URI to a renderable GPUI `img(...)` asset path,
    /// caching decoded bytes under a deterministic hashed virtual path, or falling back to
    /// Latch's full-color default PNG logo.
    pub fn brand_icon_source(&self, data_uri: &str) -> SharedString {
        let trimmed = data_uri.trim();
        if trimmed.is_empty() {
            return SharedString::from(LATCH_LOGO_PNG_PATH);
        }
        let Some((subtype, bytes)) = decode_data_uri_image(trimmed) else {
            return SharedString::from(LATCH_LOGO_PNG_PATH);
        };
        let ext = match subtype.as_str() {
            "svg+xml" | "svg" => "svg",
            "png" => "png",
            "webp" => "webp",
            "jpeg" | "jpg" => "jpg",
            "gif" => "gif",
            _ => return SharedString::from(LATCH_LOGO_PNG_PATH),
        };
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = format!("latch/custom-brand-{:016x}.{ext}", hasher.finish());
        let already = self
            .dynamic
            .read()
            .ok()
            .is_some_and(|g| g.contains_key(&key));
        if !already {
            self.register_bytes(key.clone(), bytes);
        }
        SharedString::from(key)
    }
}

impl AssetSource for LatchAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }

        if let Ok(guard) = self.dynamic.read() {
            if let Some(bytes) = guard.get(path) {
                return Ok(Some(Cow::Owned(bytes.clone())));
            }
        }

        match path {
            LATCH_LOGO_SVG_PATH | "images/latch_logo.svg" => {
                let res = self.resolver.resolve("/images/latch_logo.svg");
                if res.status == 200 {
                    return Ok(Some(res.body));
                }
            }
            LATCH_LOGO_PNG_PATH | "images/latch_logo.png" => {
                return Ok(Some(self.resolver.logo_png_bytes()));
            }
            _ => {}
        }

        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = AllAssets.list(path).unwrap_or_default();
        for builtin in [LATCH_LOGO_SVG_PATH, LATCH_LOGO_PNG_PATH] {
            if builtin.starts_with(path) {
                items.push(SharedString::from(builtin));
            }
        }
        if let Ok(guard) = self.dynamic.read() {
            for key in guard.keys() {
                if key.starts_with(path) {
                    items.push(SharedString::from(key.clone()));
                }
            }
        }
        Ok(items)
    }
}

/// Build the default `data:image/svg+xml;base64,...` URI expected by `InstanceManager`
/// for MCP server branding / favicon endpoints.
pub fn default_brand_icon_data_uri(assets: &AssetResolver) -> String {
    let res = assets.resolve("/images/latch_logo.svg");
    if res.status == 200 && !res.body.is_empty() {
        let b64 = base64::engine::general_purpose::STANDARD.encode(res.body.as_ref());
        return format!("data:image/svg+xml;base64,{b64}");
    }
    String::new()
}

/// Decode a `data:image/<ext>;base64,...` URI into `(mime_subtype, raw_bytes)` for native rendering.
pub fn decode_data_uri_image(uri: &str) -> Option<(String, Vec<u8>)> {
    let rest = uri.trim().strip_prefix("data:image/")?;
    let (header, payload) = rest.split_once(',')?;
    let subtype = header.strip_suffix(";base64")?.to_ascii_lowercase();
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()?;
    Some((subtype, bytes))
}
