use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, CACHE_CONTROL, CONTENT_TYPE, ORIGIN, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, options, post};
use axum::Router;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use latch_protocol::{AppSettings, ToastPayload};

pub const DEFAULT_NOTIFIER_PORT: u16 = 3789;
const MAX_BODY_BYTES: usize = 32 * 1024;
const EVENT_WAIT_TIMEOUT_MS: u64 = 28_000;
const RENDER_ACK_TIMEOUT_MS: u64 = 4_500;
const DELIVERY_CACHE_TTL_MS: u64 = 30 * 60 * 1000;
const MAX_DELIVERY_CACHE: usize = 500;
const PINNED_RECORD_TTL_MS: u64 = 4 * 60 * 60 * 1000;

static NEXT_TOAST_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn sanitize_preset(raw: &str, fallback: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "marimba" | "cadence" | "kalimba" | "ripple" | "bowl" => {
            raw.trim().to_ascii_lowercase()
        }
        _ => fallback.to_string(),
    }
}

pub fn sanitize_kind(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "approval" => "approval".to_string(),
        "internal-approval" => "internal-approval".to_string(),
        "done" => "done".to_string(),
        "info" => "info".to_string(),
        _ => "approval".to_string(),
    }
}

pub fn sanitize_browser_process(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "msedge" | "edge" => "msedge".to_string(),
        "brave" => "brave".to_string(),
        "vivaldi" => "vivaldi".to_string(),
        "opera" => "opera".to_string(),
        _ => "chrome".to_string(),
    }
}

#[derive(Debug, Clone)]
pub enum NotifierUiCommand {
    ShowToast(Box<ToastPayload>),
    DismissToast(String),
    FocusMainWindow,
    FocusInternalApproval {
        instance_id: String,
        approval_id: String,
    },
    FocusBrowserWindow {
        browser_process: String,
        tab_title: String,
        platform: String,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyRequest {
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub cta_text: Option<String>,
    #[serde(default)]
    pub sound_preset: Option<String>,
    #[serde(default)]
    pub sound_enabled: Option<bool>,
    #[serde(default)]
    pub volume: Option<f64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub pin_on_timeout: Option<bool>,
    #[serde(default)]
    pub has_tab_target: Option<bool>,
    #[serde(default)]
    pub browser_process: Option<String>,
    #[serde(default)]
    pub tab_title: Option<String>,
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub approval_id: Option<String>,
    #[serde(default)]
    pub focus_main_window: Option<bool>,
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderOutcome {
    pub rendered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastEventOutcome {
    pub clicked: bool,
    pub reason: String,
}

struct ToastRecord {
    kind: String,
    platform: String,
    tab_title: String,
    browser_process: String,
    has_tab_target: bool,
    focus_main_window: bool,
    instance_id: String,
    approval_id: String,
    approval_key: String,
    event_id: String,
    settled: bool,
    result: Option<ToastEventOutcome>,
    waiters: Vec<oneshot::Sender<ToastEventOutcome>>,
    render_result: Option<RenderOutcome>,
    render_waiters: Vec<oneshot::Sender<RenderOutcome>>,
}

struct DeliveryEntry {
    at_ms: u64,
    base_result: Value,
    toast_id: String,
    render_result: Option<RenderOutcome>,
}

type UiSink = Arc<dyn Fn(NotifierUiCommand) + Send + Sync>;

struct NotifierInner {
    rt_handle: tokio::runtime::Handle,
    settings: Mutex<AppSettings>,
    port: Mutex<Option<u16>>,
    has_ui: bool,
    ui_sink: Option<UiSink>,
    state: Mutex<NotifierState>,
}

#[derive(Default)]
struct NotifierState {
    records: HashMap<String, ToastRecord>,
    approval_toast_map: HashMap<String, String>,
    delivery_records: HashMap<String, DeliveryEntry>,
    delivery_order: VecDeque<String>,
}

#[derive(Clone)]
pub struct NotifierHandle {
    inner: Arc<NotifierInner>,
}

impl NotifierHandle {
    /// Start the loopback HTTP notifier server on `127.0.0.1:<target_port>`.
    /// If `target_port` is occupied and non-zero, falls back to an ephemeral loopback port.
    /// Pass `ui_sink = None` for headless HTTP unit tests (record-only mode).
    pub async fn start(
        target_port: u16,
        initial_settings: AppSettings,
        ui_sink: Option<UiSink>,
    ) -> Result<(Self, u16, oneshot::Sender<()>), String> {
        let listener = match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], target_port))).await {
            Ok(l) => l,
            Err(_) if target_port != 0 => {
                TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                    .await
                    .map_err(|e| format!("Failed to bind notifier fallback port: {e}"))?
            }
            Err(e) => return Err(format!("Failed to bind notifier port {target_port}: {e}")),
        };
        let bound_port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read bound port: {e}"))?
            .port();

        let handle = Self {
            inner: Arc::new(NotifierInner {
                rt_handle: tokio::runtime::Handle::current(),
                settings: Mutex::new(initial_settings),
                port: Mutex::new(Some(bound_port)),
                has_ui: ui_sink.is_some(),
                ui_sink,
                state: Mutex::new(NotifierState::default()),
            }),
        };

        let app = Router::new()
            .route("/health", get(http_health).options(http_options))
            .route("/notify", post(http_notify).options(http_options))
            .route("/events/{id}", get(http_events).options(http_options))
            .route("/dismiss/{id}", post(http_dismiss).options(http_options))
            .fallback(options(http_options).get(http_not_found).post(http_not_found))
            .with_state(handle.clone());

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Ok((handle, bound_port, shutdown_tx))
    }

    pub fn update_settings(&self, settings: AppSettings) {
        if let Ok(mut guard) = self.inner.settings.lock() {
            *guard = settings;
        }
    }

    pub fn has_ui(&self) -> bool {
        self.inner.has_ui
    }

    pub fn port(&self) -> u16 {
        self.inner
            .port
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(DEFAULT_NOTIFIER_PORT)
    }

    pub fn status_json(&self) -> Value {
        let s = self
            .inner
            .settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let active_port = self.inner.port.lock().ok().and_then(|g| *g);
        let p = active_port.unwrap_or(DEFAULT_NOTIFIER_PORT);
        json!({
            "running": active_port.is_some(),
            "port": p,
            "url": active_port.map(|port| format!("http://127.0.0.1:{port}")),
            "enabled": s.desktop_notifications_enabled,
            "soundEnabled": s.desktop_notification_sound,
            "preset": sanitize_preset(&s.desktop_notification_preset, "marimba"),
            "donePreset": sanitize_preset(&s.desktop_notification_done_preset, "cadence"),
            "volume": s.desktop_notification_volume,
            "notifyInternalApprovals": s.notify_internal_approvals,
            "runtime": "rust-axum-gpui"
        })
    }

    pub fn health_json(&self) -> Value {
        let s = self
            .inner
            .settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let p = self.port();
        json!({
            "ok": true,
            "app": if s.brand_title.trim().is_empty() { "Latch" } else { s.brand_title.as_str() },
            "deliveryProtocol": 2,
            "port": p,
            "enabled": s.desktop_notifications_enabled,
            "soundEnabled": s.desktop_notification_sound,
            "preset": sanitize_preset(&s.desktop_notification_preset, "marimba"),
            "donePreset": sanitize_preset(&s.desktop_notification_done_preset, "cadence"),
            "volume": s.desktop_notification_volume
        })
    }

    /// Create a toast record, handle `eventId` deduplication, and enqueue UI display.
    pub fn notify(&self, req: NotifyRequest) -> Value {
        let settings = self
            .inner
            .settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let force = req.force.unwrap_or(false);
        if !force && !settings.desktop_notifications_enabled {
            return json!({ "ok": false, "skipped": "disabled" });
        }

        let event_id = req
            .event_id
            .unwrap_or_default()
            .chars()
            .take(128)
            .collect::<String>();
        let now = unix_ms();
        let active_port = self.port();

        let kind = sanitize_kind(req.kind.as_deref().unwrap_or("approval"));
        let play_sound = match req.sound_enabled {
            Some(v) => v && (force || settings.desktop_notification_sound),
            None => force || settings.desktop_notification_sound,
        };
        let default_preset = if kind == "done" {
            sanitize_preset(&settings.desktop_notification_done_preset, "cadence")
        } else {
            sanitize_preset(&settings.desktop_notification_preset, "marimba")
        };
        let sound_preset = req
            .sound_preset
            .as_deref()
            .map(|p| sanitize_preset(p, &default_preset))
            .unwrap_or(default_preset);

        let raw_vol = match req.volume {
            Some(v) if v.is_finite() => {
                if (0.0..=1.0).contains(&v) {
                    (v * 100.0).round()
                } else {
                    v.round()
                }
            }
            _ => settings.desktop_notification_volume as f64,
        };
        let volume = raw_vol.clamp(10.0, 100.0) as u8;
        let duration_ms = req
            .duration_ms
            .unwrap_or(if kind == "done" { 7500 } else { 12000 })
            .clamp(3000, 30000);
        let pin_on_timeout = req.pin_on_timeout.unwrap_or(true);

        let brand_title = if settings.brand_title.trim().is_empty() {
            "Latch".to_string()
        } else {
            settings.brand_title.clone()
        };
        let platform = clamp_str(req.platform.as_deref().unwrap_or(&brand_title), 32);
        let badge = clamp_str(
            req.badge
                .as_deref()
                .or(req.platform.as_deref())
                .unwrap_or(&brand_title),
            24,
        );
        let title = clamp_str(req.title.as_deref().unwrap_or("Approval Needed"), 90);
        let message = clamp_str(req.message.as_deref().unwrap_or(""), 260);
        let default_cta = if kind == "internal-approval" {
            "Click to review in Latch"
        } else {
            "Click to jump to tab"
        };
        let cta_text = clamp_str(req.cta_text.as_deref().unwrap_or(default_cta), 60);

        let instance_id = req.instance_id.unwrap_or_default();
        let approval_id = req.approval_id.unwrap_or_default();
        let approval_key = if !instance_id.is_empty() && !approval_id.is_empty() {
            format!("{instance_id}:{approval_id}")
        } else {
            String::new()
        };
        let tab_title = clamp_str(req.tab_title.as_deref().unwrap_or(""), 120);
        let browser_process =
            sanitize_browser_process(req.browser_process.as_deref().unwrap_or("chrome"));
        let has_tab_target = req.has_tab_target.unwrap_or(false);
        let focus_main_window = req.focus_main_window.unwrap_or(false);

        // Atomically check `event_id` deduplication and insert the new record under a single lock
        // so concurrent HTTP `/notify` requests with the same `eventId` never race.
        let (id, payload, base_result) = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let expired: Vec<String> = st
                .delivery_records
                .iter()
                .filter(|(_, entry)| now.saturating_sub(entry.at_ms) > DELIVERY_CACHE_TTL_MS)
                .map(|(k, _)| k.clone())
                .collect();
            if !expired.is_empty() {
                for k in expired {
                    st.delivery_records.remove(&k);
                }
                let state = &mut *st;
                state
                    .delivery_order
                    .retain(|k| state.delivery_records.contains_key(k));
            }
            if !event_id.is_empty() {
                if let Some(existing) = st.delivery_records.get(&event_id) {
                    return existing.base_result.clone();
                }
            }

            let seq = NEXT_TOAST_SEQ.fetch_add(1, Ordering::Relaxed);
            let id = format!("latch-toast-{now}-{seq:06x}");
            let payload = ToastPayload {
                id: id.clone(),
                kind: kind.clone(),
                platform: platform.clone(),
                title,
                message,
                cta_text,
                brand_title,
                icon: settings.brand_icon.clone(),
                detail: String::new(),
                snippet: String::new(),
                badge,
                play_sound,
                sound_preset,
                volume,
                duration_ms,
                pin_on_timeout,
            };
            let base_result = json!({
                "ok": true,
                "id": id,
                "port": active_port,
                "payload": payload
            });
            let record = ToastRecord {
                kind,
                platform,
                tab_title,
                browser_process,
                has_tab_target,
                focus_main_window,
                instance_id,
                approval_id,
                approval_key: approval_key.clone(),
                event_id: event_id.clone(),
                settled: false,
                result: None,
                waiters: Vec::new(),
                render_result: None,
                render_waiters: Vec::new(),
            };

            st.records.insert(id.clone(), record);
            if !approval_key.is_empty() {
                st.approval_toast_map.insert(approval_key, id.clone());
            }
            if !event_id.is_empty() {
                st.delivery_records.insert(
                    event_id.clone(),
                    DeliveryEntry {
                        at_ms: now,
                        base_result: base_result.clone(),
                        toast_id: id.clone(),
                        render_result: None,
                    },
                );
                st.delivery_order.push_back(event_id);
                while st.delivery_records.len() > MAX_DELIVERY_CACHE {
                    if let Some(oldest) = st.delivery_order.pop_front() {
                        st.delivery_records.remove(&oldest);
                    } else {
                        break;
                    }
                }
            }
            (id, payload, base_result)
        };

        // Schedule TTL expiry cleanup
        let ttl_ms = if pin_on_timeout {
            PINNED_RECORD_TTL_MS
        } else {
            duration_ms + 6000
        };
        let handle_for_ttl = self.clone();
        let id_for_ttl = id.clone();
        self.inner.rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(ttl_ms)).await;
            handle_for_ttl.expire_toast(&id_for_ttl);
        });

        if self.inner.has_ui {
            // Render-ACK watchdog (4500ms)
            let handle_for_ack = self.clone();
            let id_for_ack = id.clone();
            self.inner.rt_handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(RENDER_ACK_TIMEOUT_MS)).await;
                let timed_out = handle_for_ack.confirm_render(
                    &id_for_ack,
                    false,
                    None,
                    Some("renderer-ack-timeout".to_string()),
                );
                if timed_out {
                    handle_for_ack.dismiss(&id_for_ack);
                }
            });

            self.emit_ui(NotifierUiCommand::ShowToast(Box::new(payload)));
        }

        base_result
    }

    /// Resolve a pending render-confirmation check for `id`.
    /// Returns `true` if this call actually set the render result (first writer wins).
    pub fn confirm_render(
        &self,
        id: &str,
        rendered: bool,
        sound_status: Option<String>,
        error: Option<String>,
    ) -> bool {
        let outcome = RenderOutcome {
            rendered,
            sound_status,
            error,
        };
        let waiters = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(rec) = st.records.get_mut(id) else {
                return false;
            };
            if rec.render_result.is_some() {
                return false;
            }
            rec.render_result = Some(outcome.clone());
            let event_id = rec.event_id.clone();
            let waiters = std::mem::take(&mut rec.render_waiters);
            if !event_id.is_empty() {
                let matches = st
                    .delivery_records
                    .get(&event_id)
                    .map(|e| e.toast_id == id)
                    .unwrap_or(false);
                if matches {
                    if rendered {
                        if let Some(entry) = st.delivery_records.get_mut(&event_id) {
                            entry.render_result = Some(outcome.clone());
                        }
                    } else {
                        st.delivery_records.remove(&event_id);
                    }
                }
            }
            waiters
        };

        for tx in waiters {
            let _ = tx.send(outcome.clone());
        }
        true
    }

    pub async fn wait_for_rendered(&self, id: &str, event_id: &str) -> RenderOutcome {
        let rx = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !event_id.is_empty() {
                if let Some(entry) = st.delivery_records.get(event_id) {
                    if entry.toast_id == id {
                        if let Some(res) = &entry.render_result {
                            return res.clone();
                        }
                    }
                }
            }
            let Some(rec) = st.records.get_mut(id) else {
                return RenderOutcome {
                    rendered: false,
                    sound_status: None,
                    error: Some("toast-missing".to_string()),
                };
            };
            if let Some(res) = &rec.render_result {
                return res.clone();
            }
            let (tx, rx) = oneshot::channel();
            rec.render_waiters.push(tx);
            rx
        };

        rx.await.unwrap_or(RenderOutcome {
            rendered: false,
            sound_status: None,
            error: Some("renderer-unavailable".to_string()),
        })
    }

    pub fn handle_clicked(&self, id: &str) {
        let ui_cmd = {
            let st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(rec) = st.records.get(id) else {
                return;
            };
            if rec.settled {
                return;
            }
            if rec.kind == "internal-approval" && !rec.instance_id.is_empty() {
                Some(NotifierUiCommand::FocusInternalApproval {
                    instance_id: rec.instance_id.clone(),
                    approval_id: rec.approval_id.clone(),
                })
            } else if rec.has_tab_target {
                Some(NotifierUiCommand::FocusBrowserWindow {
                    browser_process: rec.browser_process.clone(),
                    tab_title: rec.tab_title.clone(),
                    platform: rec.platform.clone(),
                })
            } else if rec.focus_main_window {
                Some(NotifierUiCommand::FocusMainWindow)
            } else {
                None
            }
        };

        if self.inner.has_ui {
            self.confirm_render(id, true, Some("unknown".to_string()), None);
        }
        self.settle_record(
            id,
            ToastEventOutcome {
                clicked: true,
                reason: "clicked".to_string(),
            },
        );

        if let Some(cmd) = ui_cmd {
            match cmd {
                NotifierUiCommand::FocusBrowserWindow { .. } => {
                    // Delay 95ms so the Chrome extension receives { clicked: true } and activates the tab first.
                    let handle = self.clone();
                    self.inner.rt_handle.spawn(async move {
                        tokio::time::sleep(Duration::from_millis(95)).await;
                        handle.emit_ui(cmd);
                    });
                }
                other => self.emit_ui(other),
            }
        }
    }

    pub fn handle_closed(&self, id: &str, reason: &str) {
        let clean = if reason.trim().is_empty() {
            "dismissed".to_string()
        } else {
            reason.to_string()
        };
        self.settle_record(
            id,
            ToastEventOutcome {
                clicked: false,
                reason: clean,
            },
        );
    }

    pub fn dismiss(&self, id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        self.emit_ui(NotifierUiCommand::DismissToast(id.to_string()));
        let exists = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records
            .contains_key(id);
        if exists {
            self.settle_record(
                id,
                ToastEventOutcome {
                    clicked: false,
                    reason: "dismissed".to_string(),
                },
            );
            true
        } else {
            false
        }
    }

    pub fn dismiss_approval(&self, instance_id: &str, approval_id: &str) -> bool {
        let key = format!("{instance_id}:{approval_id}");
        let toast_id = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.approval_toast_map.remove(&key)
        };
        match toast_id {
            Some(id) => self.dismiss(&id),
            None => false,
        }
    }

    pub async fn wait_for_event(&self, id: &str, timeout_ms: u64) -> Value {
        let rx = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(rec) = st.records.get_mut(id) else {
                return json!({
                    "ok": true,
                    "id": id,
                    "clicked": false,
                    "reason": "not-found"
                });
            };
            if rec.settled {
                let res = rec.result.clone().unwrap_or(ToastEventOutcome {
                    clicked: false,
                    reason: "settled".to_string(),
                });
                return json!({
                    "ok": true,
                    "id": id,
                    "clicked": res.clicked,
                    "reason": res.reason
                });
            }
            let (tx, rx) = oneshot::channel();
            rec.waiters.push(tx);
            rx
        };

        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(res)) => json!({
                "ok": true,
                "id": id,
                "clicked": res.clicked,
                "reason": res.reason
            }),
            _ => json!({
                "ok": true,
                "id": id,
                "clicked": false,
                "reason": "timeout"
            }),
        }
    }

    fn expire_toast(&self, id: &str) {
        let still_active = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records
            .get(id)
            .map(|r| !r.settled)
            .unwrap_or(false);
        if still_active {
            self.emit_ui(NotifierUiCommand::DismissToast(id.to_string()));
            self.settle_record(
                id,
                ToastEventOutcome {
                    clicked: false,
                    reason: "expired".to_string(),
                },
            );
        }
    }

    fn settle_record(&self, id: &str, outcome: ToastEventOutcome) {
        let (waiters, need_render_fail) = {
            let mut st = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(rec) = st.records.get_mut(id) else {
                return;
            };
            if rec.settled {
                return;
            }
            rec.settled = true;
            rec.result = Some(outcome.clone());
            let need_render_fail = rec.render_result.is_none();
            let approval_key = rec.approval_key.clone();
            let waiters = std::mem::take(&mut rec.waiters);
            if !approval_key.is_empty()
                && st
                    .approval_toast_map
                    .get(&approval_key)
                    .map(|v| v == id)
                    .unwrap_or(false)
            {
                st.approval_toast_map.remove(&approval_key);
            }
            (waiters, need_render_fail)
        };

        if need_render_fail {
            let err_reason = if outcome.reason.is_empty() {
                "dismissed-before-render".to_string()
            } else {
                outcome.reason.clone()
            };
            self.confirm_render(id, false, None, Some(err_reason));
        }

        for tx in waiters {
            let _ = tx.send(outcome.clone());
        }

        // Remove settled record after 15 seconds
        let inner = Arc::clone(&self.inner);
        let id_owned = id.to_string();
        self.inner.rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if let Ok(mut st) = inner.state.lock() {
                st.records.remove(&id_owned);
            }
        });
    }

    fn emit_ui(&self, cmd: NotifierUiCommand) {
        if let Some(sink) = &self.inner.ui_sink {
            sink(cmd);
        }
    }
}

fn is_allowed_notifier_origin(origin: &str) -> bool {
    let o = origin.trim();
    if o.is_empty() {
        return true;
    }
    let lower = o.to_ascii_lowercase();
    if lower.starts_with("chrome-extension://") || lower.starts_with("moz-extension://") {
        let rest = lower.split("://").nth(1).unwrap_or("");
        return !rest.is_empty()
            && !rest.contains('/')
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    }
    if let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    {
        if rest.contains('/') || rest.contains('@') {
            return false;
        }
        let host = if let Some(after) = rest.strip_prefix("[::1]") {
            if after.is_empty() || after.starts_with(':') {
                "[::1]"
            } else {
                ""
            }
        } else {
            rest.split(':').next().unwrap_or("")
        };
        return matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    }
    false
}

fn check_notifier_origin(req_headers: &HeaderMap) -> Result<(), Response> {
    if let Some(raw) = req_headers.get(ORIGIN).and_then(|v| v.to_str().ok()) {
        if !is_allowed_notifier_origin(raw) {
            return Err(json_response(
                req_headers,
                StatusCode::FORBIDDEN,
                json!({ "ok": false, "error": "Forbidden origin" }),
            ));
        }
    }
    Ok(())
}

fn cors_headers(req_headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    let req_origin = req_headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !req_origin.is_empty() && is_allowed_notifier_origin(req_origin) {
        if let Ok(v) = HeaderValue::from_str(req_origin) {
            out.insert(ACCESS_CONTROL_ALLOW_ORIGIN, v);
        }
        out.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        out.insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Content-Type"),
        );
        if req_origin.to_ascii_lowercase().starts_with("chrome-extension://")
            || req_origin.to_ascii_lowercase().starts_with("moz-extension://")
        {
            out.insert(
                HeaderName::from_static("access-control-allow-private-network"),
                HeaderValue::from_static("true"),
            );
        }
        out.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    }
    out.insert(VARY, HeaderValue::from_static("Origin"));
    out.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out
}

fn json_response(req_headers: &HeaderMap, status: StatusCode, payload: Value) -> Response {
    let mut headers = cors_headers(req_headers);
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    (status, headers, body).into_response()
}

async fn http_options(req_headers: HeaderMap) -> Response {
    if let Err(resp) = check_notifier_origin(&req_headers) {
        return resp;
    }
    (StatusCode::NO_CONTENT, cors_headers(&req_headers)).into_response()
}

async fn http_health(State(notifier): State<NotifierHandle>, req_headers: HeaderMap) -> Response {
    if let Err(resp) = check_notifier_origin(&req_headers) {
        return resp;
    }
    json_response(&req_headers, StatusCode::OK, notifier.health_json())
}

async fn http_notify(
    State(notifier): State<NotifierHandle>,
    req_headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_notifier_origin(&req_headers) {
        return resp;
    }
    if body.len() > MAX_BODY_BYTES {
        return json_response(
            &req_headers,
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Payload too large" }),
        );
    }
    let req: NotifyRequest = if body.is_empty() {
        NotifyRequest::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(_) => {
                return json_response(
                    &req_headers,
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "Invalid JSON body" }),
                );
            }
        }
    };

    let event_id = req
        .event_id
        .as_deref()
        .unwrap_or("")
        .chars()
        .take(128)
        .collect::<String>();
    let mut result = notifier.notify(req);

    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if ok && notifier.inner.has_ui {
        let toast_id = result
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let rendered = notifier.wait_for_rendered(&toast_id, &event_id).await;
        if let Some(obj) = result.as_object_mut() {
            obj.insert("rendered".to_string(), json!(rendered.rendered));
            if let Some(ss) = rendered.sound_status {
                obj.insert("soundStatus".to_string(), json!(ss));
            }
            if let Some(err) = rendered.error {
                obj.insert("error".to_string(), json!(err));
            }
            obj.insert("ok".to_string(), json!(rendered.rendered));
        }
    }

    json_response(&req_headers, StatusCode::OK, result)
}

async fn http_events(
    State(notifier): State<NotifierHandle>,
    AxumPath(id): AxumPath<String>,
    req_headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_notifier_origin(&req_headers) {
        return resp;
    }
    let outcome = notifier.wait_for_event(&id, EVENT_WAIT_TIMEOUT_MS).await;
    json_response(&req_headers, StatusCode::OK, outcome)
}

async fn http_dismiss(
    State(notifier): State<NotifierHandle>,
    AxumPath(id): AxumPath<String>,
    req_headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_notifier_origin(&req_headers) {
        return resp;
    }
    let dismissed = notifier.dismiss(&id);
    json_response(
        &req_headers,
        StatusCode::OK,
        json!({ "ok": true, "id": id, "dismissed": dismissed }),
    )
}

async fn http_not_found(req_headers: HeaderMap) -> Response {
    json_response(
        &req_headers,
        StatusCode::NOT_FOUND,
        json!({ "ok": false, "error": "Not found" }),
    )
}

fn clamp_str(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn raw_http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let body_bytes = body.unwrap_or("").as_bytes();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body_bytes.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        if !body_bytes.is_empty() {
            stream.write_all(body_bytes).await.unwrap();
        }
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        let text = String::from_utf8_lossy(&resp);
        let (head, body_part) = text.split_once("\r\n\r\n").unwrap();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let json = serde_json::from_str(body_part).unwrap_or(Value::Null);
        (status, json)
    }

    #[test]
    fn sanitizes_sound_presets() {
        assert_eq!(sanitize_preset("marimba", "cadence"), "marimba");
        assert_eq!(sanitize_preset("cadence", "marimba"), "cadence");
        assert_eq!(sanitize_preset("kalimba", "marimba"), "kalimba");
        assert_eq!(sanitize_preset("ripple", "marimba"), "ripple");
        assert_eq!(sanitize_preset("bowl", "marimba"), "bowl");
        assert_eq!(sanitize_preset("MARIMBA", "cadence"), "marimba");
        assert_eq!(sanitize_preset("unknown", "cadence"), "cadence");
    }

    #[tokio::test]
    async fn headless_http_health_notify_events_and_dismiss() {
        let settings = AppSettings {
            desktop_notification_volume: 90,
            ..AppSettings::default()
        };
        let (notifier, port, shutdown) = NotifierHandle::start(0, settings, None).await.unwrap();

        let (st, health) = raw_http(port, "GET", "/health", None).await;
        assert_eq!(st, 200);
        assert_eq!(health["ok"], true);
        assert_eq!(health["deliveryProtocol"], 2);
        assert_eq!(health["preset"], "marimba");
        assert_eq!(health["donePreset"], "cadence");
        assert_eq!(health["volume"], 90);

        // Done toast uses donePreset
        let (st, done_res) = raw_http(
            port,
            "POST",
            "/notify",
            Some(r#"{"kind":"done","platform":"Gemini","title":"Done","message":"Finished."}"#),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(done_res["ok"], true);
        assert_eq!(done_res["payload"]["soundPreset"], "cadence");

        // Click handoff over /events/:id
        let (_, n1) = raw_http(
            port,
            "POST",
            "/notify",
            Some(r#"{"kind":"approval","platform":"Gemini","title":"Approve","volume":0.85}"#),
        )
        .await;
        let id1 = n1["id"].as_str().unwrap().to_string();
        assert_eq!(n1["payload"]["volume"], 85);

        let n_click = notifier.clone();
        let id1_clone = id1.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            n_click.handle_clicked(&id1_clone);
        });
        let (_, ev1) = raw_http(port, "GET", &format!("/events/{id1}"), None).await;
        assert_eq!(ev1["ok"], true);
        assert_eq!(ev1["clicked"], true);

        // Dismiss endpoint settles /events/:id
        let (_, n2) = raw_http(
            port,
            "POST",
            "/notify",
            Some(r#"{"kind":"approval","platform":"Claude","title":"Approve"}"#),
        )
        .await;
        let id2 = n2["id"].as_str().unwrap().to_string();
        let ev2_path = format!("/events/{id2}");
        let dismiss_path = format!("/dismiss/{id2}");
        let ev2_fut = raw_http(port, "GET", &ev2_path, None);
        let dismiss_fut = async {
            tokio::time::sleep(Duration::from_millis(25)).await;
            raw_http(port, "POST", &dismiss_path, None).await
        };
        let ((_, ev2), (_, dis)) = tokio::join!(ev2_fut, dismiss_fut);
        assert_eq!(dis["dismissed"], true);
        assert_eq!(ev2["clicked"], false);
        assert_eq!(ev2["reason"], "dismissed");

        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn ui_mode_waits_for_render_ack_and_deduplicates_event_id() {
        let shows = Arc::new(AtomicU64::new(0));
        let shows_c = Arc::clone(&shows);
        let holder: Arc<Mutex<Option<NotifierHandle>>> = Arc::new(Mutex::new(None));
        let holder_c = Arc::clone(&holder);

        let sink: UiSink = Arc::new(move |cmd| {
            if let NotifierUiCommand::ShowToast(payload) = cmd {
                shows_c.fetch_add(1, Ordering::Relaxed);
                if let Some(h) = holder_c.lock().unwrap().clone() {
                    let id = payload.id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                        h.confirm_render(&id, true, Some("scheduled".to_string()), None);
                    });
                }
            }
        });

        let (notifier, port, shutdown) =
            NotifierHandle::start(0, AppSettings::default(), Some(sink))
                .await
                .unwrap();
        *holder.lock().unwrap() = Some(notifier.clone());

        let mut futs = Vec::new();
        for _ in 0..16 {
            futs.push(tokio::spawn(async move {
                raw_http(port, "POST", "/notify", Some(r#"{"eventId":"evt-1"}"#)).await
            }));
        }
        let mut results = Vec::new();
        for f in futs {
            results.push(f.await.unwrap().1);
        }
        let a = &results[0];
        assert_eq!(a["ok"], true);
        assert_eq!(a["rendered"], true);
        assert_eq!(a["soundStatus"], "scheduled");
        for r in &results[1..] {
            assert_eq!(r["ok"], true);
            assert_eq!(r["rendered"], true);
            assert_eq!(r["id"], a["id"]);
        }
        assert_eq!(shows.load(Ordering::Relaxed), 1);

        let (_, c) = raw_http(port, "POST", "/notify", Some(r#"{"eventId":"evt-2"}"#)).await;
        assert_ne!(c["id"], a["id"]);
        assert_eq!(shows.load(Ordering::Relaxed), 2);

        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn rejects_untrusted_web_origins_and_allows_extensions() {
        let local_ip = "127.0.0.1";
        let lan_ip = "192.168.1.10";
        assert!(is_allowed_notifier_origin(""));
        assert!(is_allowed_notifier_origin("chrome-extension://abcdefghijklmnop"));
        assert!(is_allowed_notifier_origin(&format!("http://{local_ip}:3790")));
        assert!(is_allowed_notifier_origin("http://localhost:3000"));
        assert!(!is_allowed_notifier_origin("https://evil.example.com"));
        assert!(!is_allowed_notifier_origin("https://localhost.evil.com"));
        assert!(!is_allowed_notifier_origin(&format!("http://{lan_ip}:3790")));

        let (_notifier, port, shutdown) = NotifierHandle::start(0, AppSettings::default(), None)
            .await
            .unwrap();

        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "POST /notify HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example.com\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        let text = String::from_utf8_lossy(&resp);
        assert!(text.starts_with("HTTP/1.1 403"), "{text}");
        assert!(!text.to_ascii_lowercase().contains("access-control-allow-origin"));

        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn click_routing_separates_browser_and_internal_approvals_and_prunes_delivery_order() {
        let cmds: Arc<Mutex<Vec<NotifierUiCommand>>> = Arc::new(Mutex::new(Vec::new()));
        let cmds_c = Arc::clone(&cmds);
        let sink: UiSink = Arc::new(move |cmd| {
            cmds_c.lock().unwrap().push(cmd);
        });
        let (notifier, _port, shutdown) =
            NotifierHandle::start(0, AppSettings::default(), Some(sink))
                .await
                .unwrap();

        // 1. Browser chat toast click -> FocusBrowserWindow, never FocusInternalApproval
        let b_res = notifier.notify(NotifyRequest {
            event_id: Some("evt-browser-1".to_string()),
            kind: Some("approval".to_string()),
            platform: Some("Gemini".to_string()),
            has_tab_target: Some(true),
            browser_process: Some("chrome".to_string()),
            tab_title: Some("Gemini Chat".to_string()),
            ..NotifyRequest::default()
        });
        let b_id = b_res["id"].as_str().unwrap().to_string();
        notifier.handle_clicked(&b_id);
        tokio::time::sleep(Duration::from_millis(160)).await;

        {
            let list = cmds.lock().unwrap();
            assert!(
                list.iter().any(|c| matches!(
                    c,
                    NotifierUiCommand::FocusBrowserWindow {
                        browser_process,
                        tab_title,
                        platform
                    } if browser_process == "chrome" && tab_title == "Gemini Chat" && platform == "Gemini"
                )),
                "browser toast click should emit FocusBrowserWindow"
            );
            assert!(
                !list
                    .iter()
                    .any(|c| matches!(c, NotifierUiCommand::FocusInternalApproval { .. })),
                "browser toast click must not emit FocusInternalApproval"
            );
        }

        // 2. Internal approval toast click -> FocusInternalApproval
        let i_res = notifier.notify(NotifyRequest {
            event_id: Some("evt-internal-1".to_string()),
            kind: Some("internal-approval".to_string()),
            instance_id: Some("inst-42".to_string()),
            approval_id: Some("apr-9".to_string()),
            ..NotifyRequest::default()
        });
        let i_id = i_res["id"].as_str().unwrap().to_string();
        notifier.handle_clicked(&i_id);

        {
            let list = cmds.lock().unwrap();
            assert!(
                list.iter().any(|c| matches!(
                    c,
                    NotifierUiCommand::FocusInternalApproval {
                        instance_id,
                        approval_id
                    } if instance_id == "inst-42" && approval_id == "apr-9"
                )),
                "internal-approval click should emit FocusInternalApproval"
            );
        }

        // 2b. Test/app toast with focus_main_window -> FocusMainWindow
        let m_res = notifier.notify(NotifyRequest {
            event_id: Some("evt-main-1".to_string()),
            kind: Some("approval".to_string()),
            focus_main_window: Some(true),
            force: Some(true),
            ..NotifyRequest::default()
        });
        let m_id = m_res["id"].as_str().unwrap().to_string();
        notifier.handle_clicked(&m_id);
        {
            let list = cmds.lock().unwrap();
            assert!(
                list.iter()
                    .any(|c| matches!(c, NotifierUiCommand::FocusMainWindow)),
                "focus_main_window toast click should emit FocusMainWindow"
            );
        }

        // 3. TTL expiry prunes both delivery_records AND delivery_order
        {
            let mut st = notifier.inner.state.lock().unwrap();
            if let Some(entry) = st.delivery_records.get_mut("evt-browser-1") {
                entry.at_ms = 0;
            }
        }
        let _ = notifier.notify(NotifyRequest {
            event_id: Some("evt-fresh-1".to_string()),
            kind: Some("info".to_string()),
            ..NotifyRequest::default()
        });
        {
            let st = notifier.inner.state.lock().unwrap();
            assert!(!st.delivery_records.contains_key("evt-browser-1"));
            assert!(
                !st.delivery_order.iter().any(|k| k == "evt-browser-1"),
                "expired event_id should be pruned from delivery_order"
            );
            assert!(st.delivery_records.contains_key("evt-fresh-1"));
            assert!(st.delivery_order.iter().any(|k| k == "evt-fresh-1"));
        }

        let _ = shutdown.send(());
    }
}
