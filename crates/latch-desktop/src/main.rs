#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod win32_overlay;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, ResizeDirection, Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use latch_core::{
    discover_source_extension_dir, sync_chrome_extension, AssetResolver, CoreAction, CoreEvent,
    CoreState, DispatchOutcome, InstanceManager, LanControlHandle, NotifierHandle,
    NotifierUiCommand, NotifyRequest, DEFAULT_NOTIFIER_PORT,
};
use latch_protocol::{LatchInvokeRequest, ToastIpcMessage, ToastPayload};
use wry::http::header::CONTENT_TYPE;
use wry::http::{Request, Response};
use wry::{WebContext, WebView, WebViewBuilder};

#[cfg(target_os = "windows")]
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};

const LATCH_SHIM_JS: &str = include_str!("latch_shim.js");
const TOAST_SHIM_JS: &str = include_str!("toast_shim.js");
const TOAST_WIDTH_LOGICAL: f64 = 400.0;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebViewFailureKind {
    BrowserExited,
    RendererFailed,
    GpuExited,
}

struct RecoveryLimiter {
    window_start: Option<Instant>,
    count: u32,
}

impl RecoveryLimiter {
    const WINDOW: Duration = Duration::from_secs(30);
    const MAX_PER_WINDOW: u32 = 3;

    fn new() -> Self {
        Self {
            window_start: None,
            count: 0,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        match self.window_start {
            Some(start) if now.saturating_duration_since(start) < Self::WINDOW => {
                if self.count >= Self::MAX_PER_WINDOW {
                    return false;
                }
                self.count += 1;
                true
            }
            _ => {
                self.window_start = Some(now);
                self.count = 1;
                true
            }
        }
    }
}

#[derive(Debug)]
enum AppEvent {
    MainIpc(String),
    IpcReply(DispatchOutcome),
    CorePush(CoreEvent),
    ToastIpc(String),
    NotifierCmd(NotifierUiCommand),
    TrayClick,
    TrayMenu(MenuId),
    SendDemoToast,
    WebViewProcessFailed {
        is_main: bool,
        kind: WebViewFailureKind,
    },
    SmokeHttpDone {
        health_ok: bool,
        delivery_protocol: u64,
        dedup_matched: bool,
        rendered_ok: bool,
        toast_id: String,
    },
    SmokeTimeout,
}

#[derive(Default)]
struct SmokeTracker {
    enabled: bool,
    completed: bool,
    http_started: bool,
    got_settings: bool,
    got_instances: bool,
    got_archived: bool,
    toast_ready: bool,
    toast_resize_height: f64,
    toast_dpr: f64,
    toast_inner_width: f64,
    toast_inner_height: f64,
    toast_rendered_id: Option<String>,
    toast_sound_status: Option<String>,
    http_health_ok: bool,
    http_delivery_protocol: u64,
    http_dedup_matched: bool,
    http_rendered_ok: bool,
    http_toast_id: Option<String>,
    started_at: Option<Instant>,
}

impl SmokeTracker {
    fn is_passed(&self) -> bool {
        self.got_settings
            && self.got_instances
            && self.got_archived
            && self.toast_ready
            && self.toast_resize_height > 0.0
            && self.toast_rendered_id.is_some()
            && self.http_health_ok
            && self.http_delivery_protocol == 2
            && self.http_dedup_matched
            && self.http_rendered_ok
    }

    fn report_json(&self, notifier_port: u16) -> Value {
        let elapsed_ms = self
            .started_at
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0);
        let (l, t, r, b) = win32_overlay::primary_work_area();
        json!({
            "ok": self.is_passed(),
            "elapsedMs": elapsed_ms,
            "dashboardBoot": {
                "getSettings": self.got_settings,
                "listInstances": self.got_instances,
                "listArchived": self.got_archived
            },
            "notifierHttp": {
                "port": notifier_port,
                "healthOk": self.http_health_ok,
                "deliveryProtocol": self.http_delivery_protocol,
                "dedupMatched": self.http_dedup_matched,
                "renderedOk": self.http_rendered_ok,
                "toastId": self.http_toast_id
            },
            "toastOverlay": {
                "ready": self.toast_ready,
                "resizeHeight": self.toast_resize_height,
                "dpr": self.toast_dpr,
                "innerWidth": self.toast_inner_width,
                "innerHeight": self.toast_inner_height,
                "renderedId": self.toast_rendered_id,
                "soundStatus": self.toast_sound_status,
                "workArea": { "left": l, "top": t, "right": r, "bottom": b }
            }
        })
    }
}

struct TrayBundle {
    tray: TrayIcon,
    item_show: MenuItem,
    item_quit: MenuItem,
    id_show: MenuId,
    id_toast: MenuId,
    id_unload: MenuId,
    id_quit: MenuId,
}

impl TrayBundle {
    fn update_branding(&self, brand_title: &str) {
        let brand = if brand_title.trim().is_empty() {
            "Latch"
        } else {
            brand_title.trim()
        };
        self.item_show.set_text(format!("Show {brand}"));
        self.item_quit.set_text(format!("Quit {brand}"));
        let _ = self
            .tray
            .set_tooltip(Some(format!("{brand} — Workspace Manager")));
    }
}

fn load_window_icon(assets: &AssetResolver) -> Option<Icon> {
    let bytes = assets.logo_png_bytes();
    let decoded = image::load_from_memory(&bytes).ok()?.into_rgba8();
    let (w, h) = decoded.dimensions();
    Icon::from_rgba(decoded.into_raw(), w, h).ok()
}

fn load_tray_icon(assets: &AssetResolver) -> Option<tray_icon::Icon> {
    let bytes = assets.logo_png_bytes();
    let img = image::load_from_memory(&bytes).ok()?;
    let small = img.resize_exact(32, 32, image::imageops::FilterType::Lanczos3);
    let rgba = small.into_rgba8();
    let (w, h) = rgba.dimensions();
    tray_icon::Icon::from_rgba(rgba.into_raw(), w, h).ok()
}

fn default_brand_icon_data_uri(assets: &AssetResolver) -> String {
    let bytes = assets.logo_png_bytes();
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes.as_ref());
    format!("data:image/png;base64,{encoded}")
}

fn create_tray(assets: &AssetResolver, brand_title: &str) -> Option<TrayBundle> {
    let brand = if brand_title.trim().is_empty() {
        "Latch"
    } else {
        brand_title.trim()
    };
    let icon = load_tray_icon(assets)?;
    let menu = Menu::new();
    let item_show = MenuItem::new(format!("Show {brand}"), true, None);
    let item_toast = MenuItem::new("Send Test Toast", true, None);
    let item_unload = MenuItem::new("Unload Dashboard (Free RAM)", true, None);
    let sep = PredefinedMenuItem::separator();
    let item_quit = MenuItem::new(format!("Quit {brand}"), true, None);

    let id_show = item_show.id().clone();
    let id_toast = item_toast.id().clone();
    let id_unload = item_unload.id().clone();
    let id_quit = item_quit.id().clone();

    let _ = menu.append(&item_show);
    let _ = menu.append(&item_toast);
    let _ = menu.append(&item_unload);
    let _ = menu.append(&sep);
    let _ = menu.append(&item_quit);

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(format!("{brand} — Workspace Manager"))
        .with_icon(icon)
        .build()
        .ok()?;

    Some(TrayBundle {
        tray,
        item_show,
        item_quit,
        id_show,
        id_toast,
        id_unload,
        id_quit,
    })
}

fn resolve_webview_data_dir(smoke_test: bool) -> PathBuf {
    if smoke_test {
        let pid = std::process::id();
        return std::env::temp_dir().join(format!("latch-smoke-{pid}"));
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        if !local_app_data.trim().is_empty() {
            return PathBuf::from(local_app_data)
                .join("Latch")
                .join("webview2");
        }
    }
    std::env::temp_dir().join("latch-webview2")
}

fn build_protocol_handler(
    assets: Arc<AssetResolver>,
) -> impl Fn(wry::WebViewId, Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> + Send + Sync + 'static
{
    move |_webview_id, request| {
        let resolved = assets.resolve(request.uri().path());
        Response::builder()
            .status(resolved.status)
            .header(CONTENT_TYPE, resolved.mime)
            .header("Cache-Control", "no-store")
            .body(resolved.body)
            .unwrap_or_else(|_| {
                Response::builder()
                    .status(500)
                    .body(Cow::Borrowed(b"Protocol response error".as_slice()))
                    .unwrap()
            })
    }
}

fn split_utf8_chunks(input: &str, max_bytes: usize) -> Vec<&str> {
    if input.is_empty() {
        return Vec::new();
    }
    let chunk_cap = max_bytes.max(1);
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < input.len() {
        let mut end = (start + chunk_cap).min(input.len());
        while end > start && !input.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = (start + 1).min(input.len());
            while end < input.len() && !input.is_char_boundary(end) {
                end += 1;
            }
        }
        chunks.push(&input[start..end]);
        start = end;
    }
    chunks
}

fn remove_dir_with_retries(dir: &std::path::Path) {
    if !dir.exists() {
        return;
    }
    for attempt in 0..25 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(if attempt < 8 { 40 } else { 80 }));
    }
}

fn eval_json_call(webview: &WebView, fn_name: &str, payload: &Value) {
    static NEXT_CHUNK_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    const MAX_INLINE_BYTES: usize = 256 * 1024;
    const CHUNK_BYTES: usize = 128 * 1024;

    let Ok(inner) = serde_json::to_string(payload) else {
        return;
    };
    if inner.len() <= MAX_INLINE_BYTES {
        let Ok(escaped) = serde_json::to_string(&inner) else {
            return;
        };
        let safe = escaped
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        let script = format!("window.{fn_name} && window.{fn_name}({safe});");
        let _ = webview.evaluate_script(&script);
        return;
    }

    let chunk_id = NEXT_CHUNK_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for slice in split_utf8_chunks(&inner, CHUNK_BYTES) {
        if let Ok(escaped) = serde_json::to_string(slice) {
            let safe = escaped
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029");
            let script = format!("window.__latchChunk && window.__latchChunk({chunk_id},{safe});");
            let _ = webview.evaluate_script(&script);
        }
    }
    let end_script = format!("window.__latchChunkEnd && window.__latchChunkEnd({chunk_id},{fn_name:?});");
    let _ = webview.evaluate_script(&end_script);
}

fn send_toast_event(webview: &WebView, channel: &str, payload: Value) {
    eval_json_call(
        webview,
        "__latchToastEmit",
        &json!({ "channel": channel, "payload": payload }),
    );
}

fn send_main_event(webview: &WebView, channel: &str, payload: Value) {
    eval_json_call(
        webview,
        "__latchEmit",
        &json!({ "channel": channel, "payload": payload }),
    );
}

/// Handle native OS dialog channels off the GUI thread using `rfd`.
/// Returns `true` if the channel was handled here.
fn try_spawn_dialog_channel(req: &LatchInvokeRequest, proxy: &EventLoopProxy<AppEvent>) -> bool {
    let id = req.id;
    let channel = req.channel.clone();
    match channel.as_str() {
        "latch:pick-folder" => {
            let p = proxy.clone();
            std::thread::spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Project Folder for Latch Instance")
                    .pick_folder()
                    .map(|path| Value::String(path.to_string_lossy().into_owned()))
                    .unwrap_or(Value::Null);
                let _ = p.send_event(AppEvent::IpcReply(DispatchOutcome::ok(id, picked)));
            });
            true
        }
        "latch:pick-folders" => {
            let p = proxy.clone();
            std::thread::spawn(move || {
                let picked: Vec<Value> = rfd::FileDialog::new()
                    .set_title("Select Project Folder(s) for Latch Instance")
                    .pick_folders()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|path| Value::String(path.to_string_lossy().into_owned()))
                    .collect();
                let _ = p.send_event(AppEvent::IpcReply(DispatchOutcome::ok(
                    id,
                    Value::Array(picked),
                )));
            });
            true
        }
        "latch:pick-tailscale-exe" => {
            let p = proxy.clone();
            std::thread::spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select tailscale.exe")
                    .add_filter("Tailscale CLI", &["exe"])
                    .pick_file()
                    .map(|path| Value::String(path.to_string_lossy().into_owned()))
                    .unwrap_or(Value::Null);
                let _ = p.send_event(AppEvent::IpcReply(DispatchOutcome::ok(id, picked)));
            });
            true
        }
        "latch:pick-brand-icon" => {
            let p = proxy.clone();
            std::thread::spawn(move || {
                let outcome = match rfd::FileDialog::new()
                    .set_title("Choose Custom Brand Icon (SVG / PNG / WebP)")
                    .add_filter("Images", &["svg", "png", "webp", "jpg", "jpeg"])
                    .pick_file()
                {
                    None => DispatchOutcome::ok(id, Value::Null),
                    Some(file) => match std::fs::read(&file) {
                        Err(e) => DispatchOutcome::err(id, format!("Failed to read icon: {e}")),
                        Ok(bytes) if bytes.len() > 350 * 1024 => {
                            DispatchOutcome::err(id, "Icon file must be under 350 KB.")
                        }
                        Ok(bytes) => {
                            let ext = file
                                .extension()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let mime = match ext.as_str() {
                                "svg" => "image/svg+xml",
                                "png" => "image/png",
                                "webp" => "image/webp",
                                _ => "image/jpeg",
                            };
                            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                            DispatchOutcome::ok(id, json!(format!("data:{mime};base64,{b64}")))
                        }
                    },
                };
                let _ = p.send_event(AppEvent::IpcReply(outcome));
            });
            true
        }
        _ => false,
    }
}

fn is_allowed_webview_url(url: &str, scheme: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let custom_prefix = format!("{scheme}://localhost/");
    let custom_root = format!("{scheme}://localhost");
    let win_http_prefix = format!("http://{scheme}.localhost/");
    let win_http_root = format!("http://{scheme}.localhost");
    let win_https_prefix = format!("https://{scheme}.localhost/");
    let win_https_root = format!("https://{scheme}.localhost");
    lower.starts_with(&custom_prefix)
        || lower == custom_root
        || lower.starts_with(&win_http_prefix)
        || lower == win_http_root
        || lower.starts_with(&win_https_prefix)
        || lower == win_https_root
}

#[cfg(target_os = "windows")]
fn attach_webview_process_failed_handler(
    webview: &WebView,
    is_main: bool,
    proxy: EventLoopProxy<AppEvent>,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND,
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    };
    use webview2_com::ProcessFailedEventHandler;
    use wry::WebViewExtWindows;

    let core_wv = webview.webview();
    let mut token: i64 = 0;
    let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        unsafe {
            let _ = args.ProcessFailedKind(&mut kind);
        }
        let mapped = if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
            Some(WebViewFailureKind::BrowserExited)
        } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
        {
            Some(WebViewFailureKind::RendererFailed)
        } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED {
            Some(WebViewFailureKind::GpuExited)
        } else {
            None
        };
        if let Some(failure_kind) = mapped {
            let _ = proxy.send_event(AppEvent::WebViewProcessFailed {
                is_main,
                kind: failure_kind,
            });
        }
        Ok(())
    }));
    unsafe {
        let _ = core_wv.add_ProcessFailed(&handler, &mut token);
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_webview_process_failed_handler(
    _webview: &WebView,
    _is_main: bool,
    _proxy: EventLoopProxy<AppEvent>,
) {
}

#[cfg(target_os = "windows")]
fn refresh_webview_compositor(webview: &WebView, force_rebind: bool, move_focus: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
    use wry::{MemoryUsageLevel, WebViewExtWindows};
    // Keep WebView2 at Normal memory usage so resuming from tray/minimize is instantaneous.
    let _ = webview.set_memory_usage_level(MemoryUsageLevel::Normal);
    let ctrl = webview.controller();
    unsafe {
        if force_rebind {
            let _ = ctrl.SetIsVisible(false);
        }
        let _ = ctrl.SetIsVisible(true);
        let _ = ctrl.NotifyParentWindowPositionChanged();
        if move_focus {
            let _ = ctrl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn refresh_webview_compositor(_webview: &WebView, _force_rebind: bool, _move_focus: bool) {}

fn build_main_window_and_webview(
    event_loop: &tao::event_loop::EventLoopWindowTarget<AppEvent>,
    proxy: EventLoopProxy<AppEvent>,
    web_context: &mut WebContext,
    assets: Arc<AssetResolver>,
    core: &CoreState,
    visible: bool,
) -> (Window, WebView) {
    let settings = core.instances().get_settings_struct();
    let title = format!("{} — Workspace Manager", settings.brand_title);
    let is_light = core.resolved_theme() == "light";
    let bg_rgba = if is_light {
        (243, 243, 243, 255)
    } else {
        (24, 24, 24, 255)
    };

    let mut wb = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .with_decorations(false)
        .with_visible(visible);

    #[cfg(target_os = "windows")]
    {
        wb = wb.with_undecorated_shadow(true);
    }

    if let Some(icon) = load_window_icon(&assets) {
        wb = wb.with_window_icon(Some(icon));
    }

    let window = wb.build(event_loop).expect("failed to build main window");

    #[cfg(target_os = "windows")]
    win32_overlay::configure_main_window_chrome(window.hwnd(), !is_light);

    let proxy_for_ipc = proxy.clone();
    let webview = WebViewBuilder::new_with_web_context(web_context)
        .with_background_color(bg_rgba)
        .with_autoplay(true)
        .with_devtools(cfg!(debug_assertions))
        .with_initialization_script(LATCH_SHIM_JS)
        .with_custom_protocol("latch".into(), build_protocol_handler(assets))
        .with_navigation_handler(|url| is_allowed_webview_url(&url, "latch"))
        .with_ipc_handler(move |req| {
            let origin_uri = req.uri().to_string();
            if !is_allowed_webview_url(&origin_uri, "latch") {
                return;
            }
            let _ = proxy_for_ipc.send_event(AppEvent::MainIpc(req.into_body()));
        })
        .with_url("latch://localhost/ui/index.html")
        .build(&window)
        .expect("failed to build main WebView2");

    attach_webview_process_failed_handler(&webview, true, proxy);

    (window, webview)
}

fn configure_lean_webview_env() {
    #[cfg(target_os = "windows")]
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-background-networking --disable-extensions --disable-sync --disable-translate --disable-default-apps --disable-component-update --disable-features=msSmartScreenProtection,Translate,OptimizationHints,MediaRouter --js-flags=--max-old-space-size=384",
        );
    }
}

fn ensure_web_context<'a>(
    slot: &'a mut Option<WebContext>,
    data_dir: &PathBuf,
) -> &'a mut WebContext {
    slot.get_or_insert_with(|| {
        let _ = std::fs::create_dir_all(data_dir);
        WebContext::new(Some(data_dir.clone()))
    })
}

fn build_toast_window_and_webview(
    event_loop: &tao::event_loop::EventLoopWindowTarget<AppEvent>,
    proxy: EventLoopProxy<AppEvent>,
    web_context: &mut WebContext,
    assets: Arc<AssetResolver>,
) -> (Window, WebView) {
    let mut wb = WindowBuilder::new()
        .with_title("Latch Toast Overlay")
        .with_inner_size(LogicalSize::new(TOAST_WIDTH_LOGICAL, 150.0))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_focused(false)
        .with_visible(false);

    #[cfg(target_os = "windows")]
    {
        wb = wb
            .with_skip_taskbar(true)
            .with_undecorated_shadow(false)
            .with_no_redirection_bitmap(false);
    }

    let window = wb.build(event_loop).expect("failed to build toast window");

    #[cfg(target_os = "windows")]
    win32_overlay::configure_toast_window(window.hwnd());

    let proxy_for_ipc = proxy.clone();
    let webview = WebViewBuilder::new_with_web_context(web_context)
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_autoplay(true)
        .with_devtools(cfg!(debug_assertions))
        .with_initialization_script(TOAST_SHIM_JS)
        .with_custom_protocol("latchtoast".into(), build_protocol_handler(assets))
        .with_navigation_handler(|url| is_allowed_webview_url(&url, "latchtoast"))
        .with_ipc_handler(move |req| {
            let origin_uri = req.uri().to_string();
            if !is_allowed_webview_url(&origin_uri, "latchtoast") {
                return;
            }
            let _ = proxy_for_ipc.send_event(AppEvent::ToastIpc(req.into_body()));
        })
        .with_url("latchtoast://localhost/ui/toast.html")
        .build(&window)
        .expect("failed to build toast WebView2");

    attach_webview_process_failed_handler(&webview, false, proxy);
    let _ = webview.zoom(1.0);

    (window, webview)
}

fn parse_u16_flag(args: &[String], flag: &str) -> Option<u16> {
    for (idx, a) in args.iter().enumerate() {
        if a == flag {
            return args.get(idx + 1).and_then(|v| v.parse::<u16>().ok());
        }
        if let Some(rest) = a.strip_prefix(&format!("{flag}=")) {
            return rest.parse::<u16>().ok();
        }
    }
    None
}

async fn smoke_http_request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Option<(u16, Value)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let bytes = body.unwrap_or("").as_bytes();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    );
    stream.write_all(req.as_bytes()).await.ok()?;
    if !bytes.is_empty() {
        stream.write_all(bytes).await.ok()?;
    }
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.ok()?;
    let text = String::from_utf8_lossy(&resp);
    let (head, body_part) = text.split_once("\r\n\r\n")?;
    let status = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    let json = serde_json::from_str(body_part).unwrap_or(Value::Null);
    Some((status, json))
}

fn spawn_smoke_http_probe(rt: &tokio::runtime::Runtime, port: u16, proxy: EventLoopProxy<AppEvent>) {
    rt.spawn(async move {
        let health = smoke_http_request(port, "GET", "/health", None).await;
        let (health_ok, delivery_protocol) = match health {
            Some((200, v)) => (
                v.get("ok").and_then(Value::as_bool).unwrap_or(false),
                v.get("deliveryProtocol").and_then(Value::as_u64).unwrap_or(0),
            ),
            _ => (false, 0),
        };

        let body = serde_json::to_string(&json!({
            "eventId": "smoke-http-dedup-1",
            "kind": "done",
            "platform": "SmokeTest",
            "badge": "DONE",
            "title": "Rust HTTP Notifier Smoke",
            "message": "End-to-end /notify + ui/toast.html render ACK.",
            "soundEnabled": false,
            "durationMs": 4500,
            "force": true
        }))
        .unwrap_or_default();

        let (r1, r2) = tokio::join!(
            smoke_http_request(port, "POST", "/notify", Some(&body)),
            smoke_http_request(port, "POST", "/notify", Some(&body)),
        );

        let (rendered_ok, dedup_matched, toast_id) = match (r1, r2) {
            (Some((200, a)), Some((200, b))) => {
                let id_a = a.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let id_b = b.get("id").and_then(Value::as_str).unwrap_or("");
                let ok_a = a.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let ren_a = a.get("rendered").and_then(Value::as_bool).unwrap_or(false);
                (ok_a && ren_a, !id_a.is_empty() && id_a == id_b, id_a)
            }
            _ => (false, false, String::new()),
        };

        let _ = proxy.send_event(AppEvent::SmokeHttpDone {
            health_ok,
            delivery_protocol,
            dedup_matched,
            rendered_ok,
            toast_id,
        });
    });
}

fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();

    if cli_args.first().map(String::as_str) == Some("--mcp-server") {
        let code = latch_mcp::run_mcp_server_cli(&cli_args[1..]);
        std::process::exit(code);
    }

    let smoke_test = cli_args.iter().any(|a| a == "--smoke-test");
    configure_lean_webview_env();
    let demo_toast = cli_args.iter().any(|a| a == "--demo-toast");
    let start_in_tray = cli_args.iter().any(|a| a == "--start-in-tray");
    let no_auto_resume = cli_args.iter().any(|a| a == "--no-auto-resume");
    let allow_multiple = cli_args.iter().any(|a| a == "--allow-multiple");
    let notifier_target_port = parse_u16_flag(&cli_args, "--notifier-port")
        .unwrap_or(if smoke_test { 0 } else { DEFAULT_NOTIFIER_PORT });

    let mut _single_instance: Option<win32_overlay::SingleInstanceGuard> =
        if !smoke_test && !allow_multiple {
            match win32_overlay::acquire_single_instance("Local\\LatchDesktopSingleton") {
                Some(guard) => Some(guard),
                None => std::process::exit(0),
            }
        } else {
            None
        };

    let assets = Arc::new(AssetResolver::discover());
    let default_icon = default_brand_icon_data_uri(&assets);
    let ext_source_dir = discover_source_extension_dir(assets.disk_root());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start tokio runtime");

    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    if let Some(guard) = _single_instance.as_mut() {
        let p_show = proxy.clone();
        guard.start_show_listener(move || {
            let _ = p_show.send_event(AppEvent::TrayClick);
        });
    }

    let smoke_home_dir = if smoke_test {
        let dir = std::env::temp_dir().join(format!("latch-smoke-home-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Some(dir)
    } else {
        None
    };

    let proxy_for_core = proxy.clone();
    let instance_manager = InstanceManager::new(
        rt.handle().clone(),
        smoke_home_dir.clone(),
        assets.disk_root(),
        default_icon,
        Some(Arc::new(move |evt| {
            let _ = proxy_for_core.send_event(AppEvent::CorePush(evt));
        })),
    );
    let lan_control = LanControlHandle::new(
        rt.handle().clone(),
        instance_manager.clone(),
        Arc::clone(&assets),
        None,
    );
    let core = CoreState::new(
        instance_manager.clone(),
        Some(lan_control.clone()),
        ext_source_dir.clone(),
    );

    if !smoke_test {
        let _ = sync_chrome_extension(instance_manager.latch_home(), ext_source_dir.as_deref());
        let _ = rt.block_on(lan_control.sync_from_settings());
    }

    let proxy_for_notifier = proxy.clone();
    let (notifier, notifier_port, notifier_shutdown) = rt
        .block_on(NotifierHandle::start(
            notifier_target_port,
            instance_manager.get_settings_struct(),
            Some(Arc::new(move |cmd| {
                let _ = proxy_for_notifier.send_event(AppEvent::NotifierCmd(cmd));
            })),
        ))
        .expect("failed to start desktop notifier HTTP server");
    instance_manager.set_notifier(notifier.clone());
    let mut notifier_shutdown = Some(notifier_shutdown);

    let initial_settings = instance_manager.get_settings_struct();
    let mut tray_bundle = if !smoke_test && (start_in_tray || initial_settings.minimize_to_tray) {
        create_tray(&assets, &initial_settings.brand_title)
    } else {
        None
    };
    if !smoke_test {
        let p_tray = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                let _ = p_tray.send_event(AppEvent::TrayClick);
            }
        }));

        let p_menu = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = p_menu.send_event(AppEvent::TrayMenu(event.id));
        })));
    }

    let data_dir = resolve_webview_data_dir(smoke_test);
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context: Option<WebContext> = None;

    let mut main_slot: Option<(Window, WebView)> = if start_in_tray && !smoke_test {
        None
    } else {
        let ctx = ensure_web_context(&mut web_context, &data_dir);
        Some(build_main_window_and_webview(
            &event_loop,
            proxy.clone(),
            ctx,
            Arc::clone(&assets),
            &core,
            !smoke_test,
        ))
    };

    // Toast overlay WebView2 is created lazily on first notification to save idle RAM;
    // eager creation is only used for --smoke-test so the smoke probe fires immediately.
    let mut toast_slot: Option<(Window, WebView)> = if smoke_test {
        let ctx = ensure_web_context(&mut web_context, &data_dir);
        Some(build_toast_window_and_webview(
            &event_loop,
            proxy.clone(),
            ctx,
            Arc::clone(&assets),
        ))
    } else {
        None
    };

    let mut main_booted = false;
    let mut main_list_req_id: Option<u64> = None;
    let mut main_was_minimized = false;
    let mut main_was_maximized = false;
    let mut main_recovery = RecoveryLimiter::new();
    let mut pending_focus_instance: Option<(String, String)> = None;
    let mut toast_ready = false;
    let mut pending_toasts: Vec<ToastPayload> = Vec::new();
    let mut smoke = SmokeTracker {
        enabled: smoke_test,
        started_at: Some(Instant::now()),
        ..SmokeTracker::default()
    };

    if !no_auto_resume && !smoke_test {
        instance_manager.start_all_on_boot();
    }

    // Reconcile running commands after OS sleep/hibernate so dead child processes don't stay stuck as "running".
    if !smoke_test {
        let mgr_wake = instance_manager.clone();
        rt.spawn(async move {
            let mut last_wall = std::time::SystemTime::now();
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let now_wall = std::time::SystemTime::now();
                let jumped = now_wall
                    .duration_since(last_wall)
                    .map(|d| d >= Duration::from_secs(15))
                    .unwrap_or(false);
                last_wall = now_wall;
                if jumped {
                    mgr_wake.reconcile_commands(None);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    mgr_wake.reconcile_commands(None);
                    last_wall = std::time::SystemTime::now();
                }
            }
        });
    }

    if demo_toast {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            let _ = p.send_event(AppEvent::SendDemoToast);
        });
    }

    if smoke_test {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            let _ = p.send_event(AppEvent::SmokeTimeout);
        });
    }

    let cleanup_data_dir = if smoke_test { Some(data_dir.clone()) } else { None };
    let cleanup_smoke_home = smoke_home_dir;
    let mut is_quitting = false;

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        let ensure_main_visible = |main_slot: &mut Option<(Window, WebView)>,
                                   main_booted: &mut bool,
                                   main_list_req_id: &mut Option<u64>,
                                   main_was_minimized: &mut bool,
                                   web_context: &mut Option<WebContext>,
                                   core: &CoreState| {
            if let Some((win, wv)) = main_slot.as_ref() {
                *main_was_minimized = false;
                win.set_minimized(false);
                win.set_visible(true);
                #[cfg(target_os = "windows")]
                win32_overlay::bring_window_to_front(win.hwnd());
                win.set_focus();
                refresh_webview_compositor(wv, false, true);
            } else {
                *main_booted = false;
                *main_list_req_id = None;
                *main_was_minimized = false;
                let ctx = ensure_web_context(web_context, &data_dir);
                *main_slot = Some(build_main_window_and_webview(
                    target,
                    proxy.clone(),
                    ctx,
                    Arc::clone(&assets),
                    core,
                    true,
                ));
                if let Some((win, wv)) = main_slot.as_ref() {
                    #[cfg(target_os = "windows")]
                    win32_overlay::bring_window_to_front(win.hwnd());
                    win.set_focus();
                    refresh_webview_compositor(wv, false, true);
                }
            }
        };

        let release_idle_web_context = |main_slot: &Option<(Window, WebView)>,
                                        toast_slot: &Option<(Window, WebView)>,
                                        web_context: &mut Option<WebContext>| {
            if main_slot.is_none() && toast_slot.is_none() {
                *web_context = None;
                win32_overlay::trim_process_working_set();
            }
        };

        let dispatch_show_toast = |payload: ToastPayload,
                                   toast_slot: &mut Option<(Window, WebView)>,
                                   toast_ready: &mut bool,
                                   pending_toasts: &mut Vec<ToastPayload>,
                                   web_context: &mut Option<WebContext>,
                                   core: &CoreState| {
            if toast_slot.is_none() {
                let ctx = ensure_web_context(web_context, &data_dir);
                *toast_slot = Some(build_toast_window_and_webview(
                    target,
                    proxy.clone(),
                    ctx,
                    Arc::clone(&assets),
                ));
                *toast_ready = false;
            }
            if *toast_ready {
                if let Some((_, toast_webview)) = toast_slot.as_ref() {
                    send_toast_event(
                        toast_webview,
                        "toast:theme",
                        json!(core.resolved_theme()),
                    );
                    send_toast_event(
                        toast_webview,
                        "toast:show",
                        serde_json::to_value(&payload).unwrap_or_default(),
                    );
                }
            } else {
                pending_toasts.push(payload);
            }
        };

        let shutdown_and_exit = |notifier_shutdown: &mut Option<tokio::sync::oneshot::Sender<()>>,
                                 control_flow: &mut ControlFlow| {
            let _keep_guard_alive = &_single_instance;
            rt.block_on(lan_control.destroy());
            rt.block_on(instance_manager.shutdown());
            if let Some(tx) = notifier_shutdown.take() {
                let _ = tx.send(());
            }
            if let Some(dir) = &cleanup_data_dir {
                remove_dir_with_retries(dir);
            }
            if let Some(dir) = &cleanup_smoke_home {
                remove_dir_with_retries(dir);
            }
            *control_flow = ControlFlow::Exit;
        };

        let finish_smoke_if_ready = |smoke: &mut SmokeTracker,
                                     main_slot: &mut Option<(Window, WebView)>,
                                     toast_slot: &mut Option<(Window, WebView)>,
                                     web_context: &mut Option<WebContext>,
                                     notifier_shutdown: &mut Option<tokio::sync::oneshot::Sender<()>>,
                                     control_flow: &mut ControlFlow| {
            if smoke.enabled && !smoke.completed && smoke.is_passed() {
                smoke.completed = true;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&smoke.report_json(notifier_port))
                        .unwrap_or_default()
                );
                #[cfg(target_os = "windows")]
                if let Some((tw, _)) = toast_slot.as_ref() {
                    win32_overlay::hide_toast_window(tw.hwnd());
                }
                // Release WebView2 controllers before deleting the temporary smoke profile dir.
                *main_slot = None;
                *toast_slot = None;
                *web_context = None;
                shutdown_and_exit(notifier_shutdown, control_flow);
            }
        };

        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let is_main = main_slot
                    .as_ref()
                    .map(|(w, _)| w.id() == window_id)
                    .unwrap_or(false);
                if is_main {
                    let s = instance_manager.get_settings_struct();
                    if !is_quitting && s.minimize_to_tray {
                        if tray_bundle.is_none() && !smoke.enabled {
                            tray_bundle = create_tray(&assets, &s.brand_title);
                        }
                        if tray_bundle.is_some() {
                            if let Some((win, _)) = main_slot.as_ref() {
                                win.set_visible(false);
                            }
                            return;
                        }
                    }
                    is_quitting = true;
                    main_slot = None;
                    main_booted = false;
                    main_list_req_id = None;
                    main_was_minimized = false;
                    toast_slot = None;
                    web_context = None;
                    shutdown_and_exit(&mut notifier_shutdown, control_flow);
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(size),
                ..
            } => {
                if let Some((win, wv)) = main_slot.as_ref() {
                    if win.id() == window_id {
                        let is_max = win.is_maximized();
                        if is_max != main_was_maximized {
                            main_was_maximized = is_max;
                            send_main_event(wv, "latch:window-state", json!({ "maximized": is_max }));
                        }
                        if win.is_minimized() || (size.width == 0 && size.height == 0) {
                            main_was_minimized = true;
                        } else if main_was_minimized {
                            main_was_minimized = false;
                            refresh_webview_compositor(wv, false, true);
                        }
                    }
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Focused(true),
                ..
            } => {
                if let Some((win, wv)) = main_slot.as_ref() {
                    if win.id() == window_id {
                        main_was_minimized = false;
                        refresh_webview_compositor(wv, false, false);
                    }
                }
            }
            Event::UserEvent(AppEvent::WebViewProcessFailed { is_main, kind }) => {
                if is_quitting {
                    return;
                }
                match kind {
                    WebViewFailureKind::BrowserExited => {
                        let active_slot = if is_main {
                            main_slot.is_some()
                        } else {
                            toast_slot.is_some()
                        };
                        if !active_slot {
                            return;
                        }
                        let main_was_open = main_slot.is_some();
                        let was_minimized = main_slot
                            .as_ref()
                            .map(|(w, _)| w.is_minimized())
                            .unwrap_or(false);
                        main_slot = None;
                        main_booted = false;
                        main_list_req_id = None;
                        main_was_minimized = false;
                        toast_slot = None;
                        toast_ready = false;
                        web_context = None;
                        if main_was_open
                            && (!was_minimized || tray_bundle.is_none())
                            && main_recovery.allow(Instant::now())
                        {
                            let ctx = ensure_web_context(&mut web_context, &data_dir);
                            main_slot = Some(build_main_window_and_webview(
                                target,
                                proxy.clone(),
                                ctx,
                                Arc::clone(&assets),
                                &core,
                                true,
                            ));
                        } else {
                            win32_overlay::trim_process_working_set();
                        }
                    }
                    WebViewFailureKind::RendererFailed => {
                        if is_main {
                            if main_slot.is_some() && main_recovery.allow(Instant::now()) {
                                main_booted = false;
                                main_list_req_id = None;
                                let reloaded = main_slot
                                    .as_ref()
                                    .map(|(_, wv)| {
                                        wv.load_url("latch://localhost/ui/index.html").is_ok()
                                    })
                                    .unwrap_or(false);
                                if !reloaded {
                                    let was_minimized = main_slot
                                        .as_ref()
                                        .map(|(w, _)| w.is_minimized())
                                        .unwrap_or(false);
                                    main_slot = None;
                                    main_was_minimized = false;
                                    if !was_minimized || tray_bundle.is_none() {
                                        let ctx = ensure_web_context(&mut web_context, &data_dir);
                                        main_slot = Some(build_main_window_and_webview(
                                            target,
                                            proxy.clone(),
                                            ctx,
                                            Arc::clone(&assets),
                                            &core,
                                            true,
                                        ));
                                    } else {
                                        release_idle_web_context(
                                            &main_slot,
                                            &toast_slot,
                                            &mut web_context,
                                        );
                                    }
                                }
                            }
                        } else {
                            toast_slot = None;
                            toast_ready = false;
                            if !pending_toasts.is_empty() {
                                let ctx = ensure_web_context(&mut web_context, &data_dir);
                                toast_slot = Some(build_toast_window_and_webview(
                                    target,
                                    proxy.clone(),
                                    ctx,
                                    Arc::clone(&assets),
                                ));
                            } else {
                                release_idle_web_context(&main_slot, &toast_slot, &mut web_context);
                            }
                        }
                    }
                    WebViewFailureKind::GpuExited => {
                        if is_main {
                            if let Some((win, wv)) = main_slot.as_ref() {
                                if !win.is_minimized() {
                                    refresh_webview_compositor(wv, true, false);
                                }
                            }
                        }
                    }
                }
            }
            Event::UserEvent(AppEvent::TrayClick) => {
                ensure_main_visible(
                    &mut main_slot,
                    &mut main_booted,
                    &mut main_list_req_id,
                    &mut main_was_minimized,
                    &mut web_context,
                    &core,
                );
            }
            Event::UserEvent(AppEvent::TrayMenu(menu_id)) => {
                if let Some(tb) = &tray_bundle {
                    if menu_id == tb.id_show {
                        ensure_main_visible(
                            &mut main_slot,
                            &mut main_booted,
                            &mut main_list_req_id,
                            &mut main_was_minimized,
                            &mut web_context,
                            &core,
                        );
                    } else if menu_id == tb.id_toast {
                        let brand = instance_manager.get_settings_struct().brand_title;
                        let brand_clean = if brand.trim().is_empty() {
                            "Latch".to_string()
                        } else {
                            brand
                        };
                        let _ = notifier.notify(NotifyRequest {
                            kind: Some("approval".to_string()),
                            platform: Some(brand_clean.clone()),
                            badge: Some("APPROVAL".to_string()),
                            title: Some("Approval Needed Preview".to_string()),
                            message: Some(
                                "Desktop toast notification preview (port 3789)."
                                    .to_string(),
                            ),
                            cta_text: Some(format!("Click to focus {brand_clean}")),
                            focus_main_window: Some(true),
                            force: Some(true),
                            ..NotifyRequest::default()
                        });
                    } else if menu_id == tb.id_unload {
                        main_slot = None;
                        main_booted = false;
                        main_list_req_id = None;
                        main_was_minimized = false;
                        release_idle_web_context(&main_slot, &toast_slot, &mut web_context);
                    } else if menu_id == tb.id_quit {
                        is_quitting = true;
                        main_slot = None;
                        main_booted = false;
                        main_list_req_id = None;
                        main_was_minimized = false;
                        toast_slot = None;
                        web_context = None;
                        shutdown_and_exit(&mut notifier_shutdown, control_flow);
                    }
                }
            }
            Event::UserEvent(AppEvent::SendDemoToast) => {
                let brand = instance_manager.get_settings_struct().brand_title;
                let brand_clean = if brand.trim().is_empty() {
                    "Latch".to_string()
                } else {
                    brand
                };
                let _ = notifier.notify(NotifyRequest {
                    kind: Some("approval".to_string()),
                    platform: Some(brand_clean.clone()),
                    badge: Some("APPROVAL".to_string()),
                    title: Some("Approval Needed Preview".to_string()),
                    message: Some(
                        "Desktop notification preview served via Latch port-3789 notifier."
                            .to_string(),
                    ),
                    cta_text: Some(format!("Click to focus {brand_clean}")),
                    sound_enabled: Some(true),
                    focus_main_window: Some(true),
                    force: Some(true),
                    ..NotifyRequest::default()
                });
            }
            Event::UserEvent(AppEvent::CorePush(core_evt)) => {
                lan_control.broadcast_core_event(&core_evt);
                if let Some((_, wv)) = main_slot.as_ref() {
                    match core_evt {
                        CoreEvent::InstanceUpdated(val) => {
                            send_main_event(wv, "latch:instance-updated", val);
                        }
                        CoreEvent::InstanceLog { instance_id, entry } => {
                            send_main_event(
                                wv,
                                "latch:instance-log",
                                json!({ "instanceId": instance_id, "entry": entry }),
                            );
                        }
                        CoreEvent::CommandOutput {
                            instance_id,
                            cmd_id,
                            chunk,
                            output_length,
                        } => {
                            send_main_event(
                                wv,
                                "latch:instance-cmd-output",
                                json!({
                                    "instanceId": instance_id,
                                    "cmdId": cmd_id,
                                    "chunk": chunk,
                                    "outputLength": output_length
                                }),
                            );
                        }
                        CoreEvent::InstanceDeleted(inst_id) => {
                            send_main_event(wv, "latch:instance-deleted", json!(inst_id));
                        }
                        CoreEvent::ArchiveUpdated(items) => {
                            send_main_event(wv, "latch:archive-updated", Value::Array(items));
                        }
                        CoreEvent::LinkRegenerated(info) => {
                            send_main_event(wv, "latch:link-regenerated", info);
                        }
                        CoreEvent::GlobalStatus(msg) => {
                            send_main_event(wv, "latch:global-status", json!(msg));
                        }
                        CoreEvent::FocusInstance {
                            instance_id,
                            approval_id,
                        } => {
                            send_main_event(
                                wv,
                                "latch:focus-instance",
                                json!({ "instanceId": instance_id, "approvalId": approval_id }),
                            );
                        }
                    }
                }
            }
            Event::UserEvent(AppEvent::NotifierCmd(cmd)) => match cmd {
                NotifierUiCommand::ShowToast(payload) => {
                    dispatch_show_toast(
                        *payload,
                        &mut toast_slot,
                        &mut toast_ready,
                        &mut pending_toasts,
                        &mut web_context,
                        &core,
                    );
                }
                NotifierUiCommand::DismissToast(id) => {
                    if toast_ready {
                        if let Some((_, toast_webview)) = toast_slot.as_ref() {
                            send_toast_event(toast_webview, "toast:dismiss", json!(id));
                        }
                    } else {
                        pending_toasts.retain(|p| p.id != id);
                    }
                }
                NotifierUiCommand::FocusMainWindow => {
                    ensure_main_visible(
                        &mut main_slot,
                        &mut main_booted,
                        &mut main_list_req_id,
                        &mut main_was_minimized,
                        &mut web_context,
                        &core,
                    );
                }
                NotifierUiCommand::FocusInternalApproval {
                    instance_id,
                    approval_id,
                } => {
                    ensure_main_visible(
                        &mut main_slot,
                        &mut main_booted,
                        &mut main_list_req_id,
                        &mut main_was_minimized,
                        &mut web_context,
                        &core,
                    );
                    if main_booted {
                        if let Some((_, wv)) = main_slot.as_ref() {
                            send_main_event(
                                wv,
                                "latch:focus-instance",
                                json!({ "instanceId": instance_id, "approvalId": approval_id }),
                            );
                        }
                    } else {
                        pending_focus_instance = Some((instance_id, approval_id));
                    }
                }
                NotifierUiCommand::FocusBrowserWindow {
                    browser_process,
                    tab_title,
                    platform,
                } => {
                    win32_overlay::focus_browser_window(&browser_process, &tab_title, &platform);
                }
            },
            Event::UserEvent(AppEvent::MainIpc(raw)) => {
                let Ok(req) = serde_json::from_str::<LatchInvokeRequest>(&raw) else {
                    return;
                };
                if req.channel == "latch:list" {
                    main_list_req_id = Some(req.id);
                }
                if smoke.enabled {
                    match req.channel.as_str() {
                        "latch:get-settings" => smoke.got_settings = true,
                        "latch:list" => smoke.got_instances = true,
                        "latch:list-archived-conversations" => smoke.got_archived = true,
                        _ => {}
                    }
                }
                if try_spawn_dialog_channel(&req, &proxy) {
                    return;
                }
                match req.channel.as_str() {
                    "latch:window-minimize" => {
                        if let Some((win, wv)) = main_slot.as_ref() {
                            win.set_minimized(true);
                            let resp = json!({ "id": req.id, "ok": true, "result": true });
                            eval_json_call(wv, "__latchResolve", &resp);
                        }
                        return;
                    }
                    "latch:window-toggle-maximize" => {
                        if let Some((win, wv)) = main_slot.as_ref() {
                            let next = !win.is_maximized();
                            win.set_maximized(next);
                            main_was_maximized = next;
                            let resp = json!({ "id": req.id, "ok": true, "result": { "maximized": next } });
                            eval_json_call(wv, "__latchResolve", &resp);
                            send_main_event(wv, "latch:window-state", json!({ "maximized": next }));
                        }
                        return;
                    }
                    "latch:window-get-state" => {
                        if let Some((win, wv)) = main_slot.as_ref() {
                            let is_max = win.is_maximized();
                            main_was_maximized = is_max;
                            let resp = json!({ "id": req.id, "ok": true, "result": { "maximized": is_max } });
                            eval_json_call(wv, "__latchResolve", &resp);
                        }
                        return;
                    }
                    "latch:window-start-drag" => {
                        if let Some((win, wv)) = main_slot.as_ref() {
                            let _ = win.drag_window();
                            let resp = json!({ "id": req.id, "ok": true, "result": true });
                            eval_json_call(wv, "__latchResolve", &resp);
                        }
                        return;
                    }
                    "latch:window-start-resize" => {
                        if let Some((win, wv)) = main_slot.as_ref() {
                            let dir_str = req
                                .args
                                .first()
                                .and_then(Value::as_str)
                                .unwrap_or("n");
                            let dir = match dir_str {
                                "n" => Some(ResizeDirection::North),
                                "s" => Some(ResizeDirection::South),
                                "e" => Some(ResizeDirection::East),
                                "w" => Some(ResizeDirection::West),
                                "ne" => Some(ResizeDirection::NorthEast),
                                "nw" => Some(ResizeDirection::NorthWest),
                                "se" => Some(ResizeDirection::SouthEast),
                                "sw" => Some(ResizeDirection::SouthWest),
                                _ => None,
                            };
                            if let Some(d) = dir {
                                let _ = win.drag_resize_window(d);
                            }
                            let resp = json!({ "id": req.id, "ok": true, "result": true });
                            eval_json_call(wv, "__latchResolve", &resp);
                        }
                        return;
                    }
                    "latch:window-close" => {
                        let s = instance_manager.get_settings_struct();
                        if !is_quitting && s.minimize_to_tray {
                            if tray_bundle.is_none() && !smoke.enabled {
                                tray_bundle = create_tray(&assets, &s.brand_title);
                            }
                            if tray_bundle.is_some() {
                                if let Some((win, wv)) = main_slot.as_ref() {
                                    let resp = json!({ "id": req.id, "ok": true, "result": true });
                                    eval_json_call(wv, "__latchResolve", &resp);
                                    win.set_visible(false);
                                }
                                return;
                            }
                        }
                        is_quitting = true;
                        main_slot = None;
                        main_booted = false;
                        main_list_req_id = None;
                        main_was_minimized = false;
                        main_was_maximized = false;
                        toast_slot = None;
                        web_context = None;
                        shutdown_and_exit(&mut notifier_shutdown, control_flow);
                        return;
                    }
                    _ => {}
                }
                let core_clone = core.clone();
                let proxy_clone = proxy.clone();
                rt.spawn(async move {
                    let outcome = core_clone.dispatch_async(req).await;
                    let _ = proxy_clone.send_event(AppEvent::IpcReply(outcome));
                });
            }
            Event::UserEvent(AppEvent::IpcReply(outcome)) => {
                if let Some((_, main_webview)) = main_slot.as_ref() {
                    if let Ok(resp_val) = serde_json::to_value(&outcome.response) {
                        eval_json_call(main_webview, "__latchResolve", &resp_val);
                    }
                    if main_list_req_id == Some(outcome.response.id) {
                        main_booted = true;
                        main_list_req_id = None;
                        if let Some((instance_id, approval_id)) = pending_focus_instance.take() {
                            send_main_event(
                                main_webview,
                                "latch:focus-instance",
                                json!({ "instanceId": instance_id, "approvalId": approval_id }),
                            );
                        }
                    }
                    if let CoreAction::SetZoom(factor) = outcome.action {
                        let _ = main_webview.zoom(factor);
                    }
                }
                match outcome.action {
                    CoreAction::None | CoreAction::SetZoom(_) => {}
                    CoreAction::SettingsUpdated {
                        theme,
                        theme_changed,
                        brand_title,
                        minimize_to_tray,
                    } => {
                        if let Some((win, _)) = main_slot.as_ref() {
                            win.set_title(&format!("{brand_title} — Workspace Manager"));
                        }
                        if !smoke.enabled {
                            if minimize_to_tray {
                                if let Some(tb) = tray_bundle.as_ref() {
                                    tb.update_branding(&brand_title);
                                } else {
                                    tray_bundle = create_tray(&assets, &brand_title);
                                }
                            } else {
                                let main_visible = main_slot
                                    .as_ref()
                                    .map(|(w, _)| w.is_visible())
                                    .unwrap_or(false);
                                if main_visible {
                                    tray_bundle = None;
                                } else if let Some(tb) = tray_bundle.as_ref() {
                                    tb.update_branding(&brand_title);
                                }
                            }
                        }
                        if theme_changed {
                            #[cfg(target_os = "windows")]
                            if let Some((win, _)) = main_slot.as_ref() {
                                win32_overlay::configure_main_window_chrome(
                                    win.hwnd(),
                                    theme != "light",
                                );
                            }
                            if toast_ready {
                                if let Some((_, toast_webview)) = toast_slot.as_ref() {
                                    send_toast_event(toast_webview, "toast:theme", json!(theme));
                                }
                            }
                        }
                    }
                    CoreAction::ShowToast(payload) => {
                        dispatch_show_toast(
                            *payload,
                            &mut toast_slot,
                            &mut toast_ready,
                            &mut pending_toasts,
                            &mut web_context,
                            &core,
                        );
                    }
                }
                finish_smoke_if_ready(
                    &mut smoke,
                    &mut main_slot,
                    &mut toast_slot,
                    &mut web_context,
                    &mut notifier_shutdown,
                    control_flow,
                );
            }
            Event::UserEvent(AppEvent::ToastIpc(raw)) => {
                let Ok(msg) = serde_json::from_str::<ToastIpcMessage>(&raw) else {
                    return;
                };
                match msg {
                    ToastIpcMessage::Ready => {
                        if let Some((_, toast_webview)) = toast_slot.as_ref() {
                            toast_ready = true;
                            let _ = toast_webview.zoom(1.0);
                            send_toast_event(
                                toast_webview,
                                "toast:theme",
                                json!(core.resolved_theme()),
                            );
                            for payload in pending_toasts.drain(..) {
                                send_toast_event(
                                    toast_webview,
                                    "toast:show",
                                    serde_json::to_value(&payload).unwrap_or_default(),
                                );
                            }
                            if smoke.enabled && !smoke.http_started {
                                smoke.toast_ready = true;
                                smoke.http_started = true;
                                spawn_smoke_http_probe(&rt, notifier_port, proxy.clone());
                            }
                        }
                    }
                    ToastIpcMessage::Resize {
                        height,
                        dpr,
                        inner_width,
                        inner_height,
                    } => {
                        if smoke.enabled && height > smoke.toast_resize_height {
                            smoke.toast_resize_height = height;
                            smoke.toast_dpr = dpr.unwrap_or(0.0);
                            smoke.toast_inner_width = inner_width.unwrap_or(0.0);
                            smoke.toast_inner_height = inner_height.unwrap_or(0.0);
                        }
                        if let Some((toast_window, _)) = toast_slot.as_ref() {
                            #[cfg(target_os = "windows")]
                            {
                                if height <= 0.0 {
                                    win32_overlay::hide_toast_window(toast_window.hwnd());
                                } else {
                                    let win_scale = toast_window.scale_factor();
                                    let phys_w = (TOAST_WIDTH_LOGICAL * win_scale).round();
                                    let css_to_phys = match inner_width {
                                        Some(iw) if iw > 50.0 => (phys_w / iw).clamp(0.5, 4.0),
                                        _ => dpr.unwrap_or(win_scale).clamp(0.5, 4.0),
                                    };
                                    let height_logical_adj = height * (css_to_phys / win_scale);
                                    win32_overlay::position_toast_bottom_right(
                                        toast_window.hwnd(),
                                        TOAST_WIDTH_LOGICAL,
                                        height_logical_adj,
                                        win_scale,
                                    );
                                }
                            }
                            #[cfg(not(target_os = "windows"))]
                            {
                                let _ = (dpr, inner_width, inner_height);
                                if height <= 0.0 {
                                    toast_window.set_visible(false);
                                } else {
                                    let scale = toast_window.scale_factor();
                                    let clamped_h = height.clamp(60.0, 900.0);
                                    toast_window.set_inner_size(LogicalSize::new(
                                        TOAST_WIDTH_LOGICAL,
                                        clamped_h,
                                    ));
                                    if let Some(monitor) = toast_window.primary_monitor() {
                                        let m_pos = monitor.position();
                                        let m_size = monitor.size();
                                        let phys_w = (TOAST_WIDTH_LOGICAL * scale).round() as i32;
                                        let phys_h = (clamped_h * scale).round() as i32;
                                        let margin = (16.0 * scale).round() as i32;
                                        let x = m_pos.x + (m_size.width as i32) - phys_w - margin;
                                        let y = m_pos.y + (m_size.height as i32) - phys_h - (margin * 3);
                                        toast_window.set_outer_position(tao::dpi::PhysicalPosition::new(x, y));
                                    }
                                    toast_window.set_visible(true);
                                }
                            }
                        }
                    }
                    ToastIpcMessage::Rendered { id, sound_status } => {
                        let ss = if sound_status.is_empty() {
                            "unknown".to_string()
                        } else {
                            sound_status
                        };
                        notifier.confirm_render(&id, true, Some(ss.clone()), None);
                        if smoke.enabled {
                            smoke.toast_rendered_id = Some(id);
                            smoke.toast_sound_status = Some(ss);
                            finish_smoke_if_ready(
                                &mut smoke,
                                &mut main_slot,
                                &mut toast_slot,
                                &mut web_context,
                                &mut notifier_shutdown,
                                control_flow,
                            );
                        }
                    }
                    ToastIpcMessage::Clicked { id } => {
                        // Only internal Latch approval toasts restore the main window
                        // (via NotifierUiCommand::FocusInternalApproval); browser chat
                        // toasts stay in tray and focus the originating browser tab.
                        notifier.handle_clicked(&id);
                    }
                    ToastIpcMessage::Closed { id, reason } => {
                        notifier.handle_closed(&id, &reason);
                    }
                }
            }
            Event::UserEvent(AppEvent::SmokeHttpDone {
                health_ok,
                delivery_protocol,
                dedup_matched,
                rendered_ok,
                toast_id,
            }) => {
                if smoke.enabled {
                    smoke.http_health_ok = health_ok;
                    smoke.http_delivery_protocol = delivery_protocol;
                    smoke.http_dedup_matched = dedup_matched;
                    smoke.http_rendered_ok = rendered_ok;
                    smoke.http_toast_id = Some(toast_id);
                    finish_smoke_if_ready(
                        &mut smoke,
                        &mut main_slot,
                        &mut toast_slot,
                        &mut web_context,
                        &mut notifier_shutdown,
                        control_flow,
                    );
                }
            }
            Event::UserEvent(AppEvent::SmokeTimeout) if smoke.enabled => {
                eprintln!(
                    "{}",
                    serde_json::to_string_pretty(&smoke.report_json(notifier_port))
                        .unwrap_or_default()
                );
                main_slot = None;
                toast_slot = None;
                web_context = None;
                shutdown_and_exit(&mut notifier_shutdown, control_flow);
                std::process::exit(1);
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_origin_lock_allows_only_internal_schemes() {
        assert!(is_allowed_webview_url("latch://localhost/ui/index.html", "latch"));
        assert!(is_allowed_webview_url("http://latch.localhost/ui/index.html", "latch"));
        assert!(is_allowed_webview_url("https://latch.localhost/ui/index.html", "latch"));
        assert!(!is_allowed_webview_url("https://evil.example.com/", "latch"));
        assert!(!is_allowed_webview_url("file:///C:/Windows/win.ini", "latch"));
        assert!(!is_allowed_webview_url("javascript:alert(1)", "latch"));
        assert!(!is_allowed_webview_url("latchtoast://localhost/ui/toast.html", "latch"));
        assert!(is_allowed_webview_url("latchtoast://localhost/ui/toast.html", "latchtoast"));
    }

    #[test]
    fn recovery_limiter_caps_burst_and_resets_after_window() {
        let mut lim = RecoveryLimiter::new();
        let t0 = Instant::now();
        assert!(lim.allow(t0));
        assert!(lim.allow(t0 + Duration::from_secs(1)));
        assert!(lim.allow(t0 + Duration::from_secs(2)));
        assert!(!lim.allow(t0 + Duration::from_secs(3)));
        assert!(lim.allow(t0 + Duration::from_secs(31)));
    }

    #[test]
    fn utf8_chunk_splitter_and_shims_support_large_payloads() {
        let sample = "alpha-🚀-日本語-omega-🔥-1234567890";
        for cap in [1usize, 3, 5, 11, 64] {
            let chunks = split_utf8_chunks(sample, cap);
            assert!(!chunks.is_empty());
            assert_eq!(chunks.concat(), sample);
            if cap >= 4 {
                assert!(chunks.iter().all(|c| c.len() <= cap));
            }
        }
        assert!(split_utf8_chunks("", 16).is_empty());

        for shim in [LATCH_SHIM_JS, TOAST_SHIM_JS] {
            assert!(shim.contains("window.__latchChunk"));
            assert!(shim.contains("window.__latchChunkEnd"));
        }
        assert!(TOAST_SHIM_JS.contains("__latchToastEmit"));
    }
}
