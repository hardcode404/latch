use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, ease_out_quint, img, point, prelude::FluentBuilder as _, px, relative, rgb, rgba, size,
    Animation, AnimationExt as _, App, AppContext, Bounds, Context, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Rgba, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions,
};
use latch_protocol::ToastPayload;

use crate::assets::LatchAssets;
use crate::bridge::CoreBridge;
use crate::state::AppStore;
use crate::theme::raw_hwnd;

pub const TOAST_WINDOW_WIDTH: f64 = 440.0;
pub const TOAST_WINDOW_MAX_HEIGHT: f64 = 640.0;
const MAX_EXPANDED_TOASTS: usize = 2;

/// Monotonic generation guard ensuring deferred `SetWindowPos` calls never race with a newer
/// resize, hide, or window teardown.
static TOAST_LAYOUT_GEN: AtomicU64 = AtomicU64::new(0);

/// Invalidate any queued deferred toast positioning/show task (called before teardown).
pub fn invalidate_pending_toast_layout() {
    TOAST_LAYOUT_GEN.fetch_add(1, Ordering::SeqCst);
}

fn hsla_rgba(hex: u32, alpha: f32) -> Hsla {
    let base: Rgba = rgb(hex);
    Hsla::from(Rgba {
        r: base.r,
        g: base.g,
        b: base.b,
        a: alpha,
    })
}

#[derive(Clone, Copy)]
struct ToastThemeColors {
    card_bg: Hsla,
    card_hover_bg: Hsla,
    card_border: Hsla,
    card_hover_border: Hsla,
    text: Hsla,
    muted: Hsla,
    surface_pill: Hsla,
    snippet_bg: Hsla,
    close_hover: Hsla,
    cta: Hsla,
    progress_track: Hsla,
    accent_approval: Hsla,
    accent_internal: Hsla,
    accent_done: Hsla,
    accent_info: Hsla,
}

impl ToastThemeColors {
    fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                card_bg: hsla_rgba(0x19191b, 0.98),
                card_hover_bg: hsla_rgba(0x232327, 0.99),
                card_border: hsla_rgba(0xffffff, 0.14),
                card_hover_border: hsla_rgba(0x60a5fa, 0.82),
                text: rgb(0xf4f4f5).into(),
                muted: rgb(0xa6a6b0).into(),
                surface_pill: hsla_rgba(0xffffff, 0.09),
                snippet_bg: hsla_rgba(0xffffff, 0.055),
                close_hover: hsla_rgba(0xffffff, 0.16),
                cta: rgb(0x60a5fa).into(),
                progress_track: hsla_rgba(0xffffff, 0.10),
                accent_approval: rgb(0xf59e0b).into(),
                accent_internal: rgb(0xfb7185).into(),
                accent_done: rgb(0x22c55e).into(),
                accent_info: rgb(0x3b82f6).into(),
            }
        } else {
            Self {
                card_bg: hsla_rgba(0xffffff, 0.99),
                card_hover_bg: hsla_rgba(0xf8fafc, 0.99),
                card_border: hsla_rgba(0x94a3b8, 0.58),
                card_hover_border: hsla_rgba(0x3b82f6, 0.82),
                text: rgb(0x0f172a).into(),
                muted: rgb(0x475569).into(),
                surface_pill: hsla_rgba(0x0f172a, 0.07),
                snippet_bg: hsla_rgba(0x0f172a, 0.05),
                close_hover: hsla_rgba(0x0f172a, 0.10),
                cta: rgb(0x2563eb).into(),
                progress_track: hsla_rgba(0x0f172a, 0.10),
                accent_approval: rgb(0xd97706).into(),
                accent_internal: rgb(0xf43f5e).into(),
                accent_done: rgb(0x16a34a).into(),
                accent_info: rgb(0x2563eb).into(),
            }
        }
    }

    fn accent_for_kind(&self, kind: &str) -> Hsla {
        match kind {
            "internal-approval" => self.accent_internal,
            "done" => self.accent_done,
            "info" => self.accent_info,
            _ => self.accent_approval,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveDesktopToast {
    pub payload: ToastPayload,
    pub created_at: Instant,
    pub duration_ms: u64,
    pub remaining_ms: u64,
    pub last_tick: Instant,
    pub paused: bool,
    pub minimized: bool,
}

impl ActiveDesktopToast {
    fn new(payload: ToastPayload) -> Self {
        let now = Instant::now();
        let duration_ms = payload.duration_ms.clamp(3_000, 30_000);
        Self {
            payload,
            created_at: now,
            duration_ms,
            remaining_ms: duration_ms,
            last_tick: now,
            paused: false,
            minimized: false,
        }
    }

    fn age_short(&self) -> String {
        let diff_sec = self.created_at.elapsed().as_secs();
        if diff_sec < 60 {
            "now".to_string()
        } else if diff_sec < 3600 {
            format!("{}m", diff_sec / 60)
        } else {
            format!("{}h", diff_sec / 3600)
        }
    }

    fn progress_fraction(&self) -> f32 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (self.remaining_ms as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
    }

    fn estimated_height(&self) -> f64 {
        if self.minimized {
            return 46.0;
        }
        // Base header + footer + vertical padding + inset rounded progress bar + border
        let mut h = 92.0;
        let msg = self.payload.message.trim();
        if !msg.is_empty() {
            let wrapped_lines: usize = msg
                .lines()
                .map(|line| {
                    let chars = line.trim().chars().count();
                    if chars == 0 {
                        1
                    } else {
                        chars.div_ceil(48)
                    }
                })
                .sum();
            let lines = (wrapped_lines as f64).clamp(1.0, 5.0);
            h += lines * 20.0 + 4.0;
        }
        let extra = self.extra_snippet();
        if !extra.is_empty() {
            h += 36.0;
        }
        h
    }

    fn extra_snippet(&self) -> &str {
        let s = self.payload.snippet.trim();
        if !s.is_empty() {
            return s;
        }
        self.payload.detail.trim()
    }
}

struct PendingRenderAck {
    toast_id: String,
    play_sound: bool,
    sound_preset: String,
    volume: u8,
    kind: String,
}

/// Reactive state backing the native transparent desktop toast overlay stack.
pub struct ToastOverlayState {
    pub toasts: Vec<ActiveDesktopToast>,
    ticker_running: bool,
    pub window_opening: bool,
    pub window_configured: bool,
    pub smoke_mode: bool,
    pending_window_acks: Vec<PendingRenderAck>,
}

impl ToastOverlayState {
    pub fn new(smoke_mode: bool) -> Self {
        Self {
            toasts: Vec::new(),
            ticker_running: false,
            window_opening: false,
            window_configured: false,
            smoke_mode,
            pending_window_acks: Vec::new(),
        }
    }

    pub fn push_toast(&mut self, payload: ToastPayload, cx: &mut Context<Self>) -> bool {
        if payload.id.is_empty() || self.toasts.iter().any(|t| t.payload.id == payload.id) {
            return false;
        }
        self.toasts.push(ActiveDesktopToast::new(payload));
        self.enforce_expanded_limit();
        self.ensure_ticker(cx);
        cx.notify();
        true
    }

    pub fn remove_toast(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.payload.id != id);
        if self.toasts.len() != before {
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn clear_all(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let ids: Vec<String> = self.toasts.iter().map(|t| t.payload.id.clone()).collect();
        self.toasts.clear();
        cx.notify();
        ids
    }

    pub fn set_hovered(&mut self, id: &str, hovered: bool, cx: &mut Context<Self>) {
        if let Some(entry) = self.toasts.iter_mut().find(|t| t.payload.id == id) {
            if entry.minimized || entry.paused == hovered {
                return;
            }
            let now = Instant::now();
            if hovered {
                let elapsed = now.duration_since(entry.last_tick).as_millis() as u64;
                entry.remaining_ms = entry.remaining_ms.saturating_sub(elapsed).max(2_000);
                entry.paused = true;
            } else {
                entry.paused = false;
                entry.remaining_ms = entry.remaining_ms.min(4_500);
                entry.last_tick = now;
            }
            cx.notify();
        }
    }

    fn enforce_expanded_limit(&mut self) {
        let expanded_indices: Vec<usize> = self
            .toasts
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.minimized)
            .map(|(i, _)| i)
            .collect();
        if expanded_indices.len() > MAX_EXPANDED_TOASTS {
            let to_minimize = expanded_indices.len() - MAX_EXPANDED_TOASTS;
            for &idx in &expanded_indices[..to_minimize] {
                self.toasts[idx].minimized = true;
                self.toasts[idx].paused = false;
            }
        }
    }

    pub fn compute_desired_height(&self) -> f64 {
        if self.toasts.is_empty() {
            return 0.0;
        }
        let mut h = 16.0; // top + bottom outer padding
        if self.toasts.len() >= 2 {
            h += 36.0; // Clear all toolbar + gap
        }
        for (i, t) in self.toasts.iter().enumerate() {
            h += t.estimated_height();
            if i + 1 < self.toasts.len() {
                h += 8.0;
            }
        }
        h.clamp(56.0, TOAST_WINDOW_MAX_HEIGHT)
    }

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker_running || self.toasts.is_empty() {
            return;
        }
        self.ticker_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                let sleep_ms = this
                    .read_with(cx, |s, _| {
                        if s.toasts.is_empty() {
                            None
                        } else if s.toasts.iter().any(|t| !t.minimized) {
                            Some(33u64)
                        } else {
                            Some(15_000u64)
                        }
                    })
                    .ok()
                    .flatten();

                let Some(ms) = sleep_ms else {
                    let _ = this.update(cx, |s, _| {
                        s.ticker_running = false;
                    });
                    break;
                };

                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;

                let tick_res = this.update(cx, |s, cx| {
                    let now = Instant::now();
                    let mut expired_ids = Vec::new();
                    let mut layout_changed = false;

                    for entry in s.toasts.iter_mut() {
                        if entry.minimized {
                            continue;
                        }
                        if entry.paused {
                            entry.last_tick = now;
                            continue;
                        }
                        let elapsed = now.duration_since(entry.last_tick).as_millis() as u64;
                        entry.last_tick = now;
                        if elapsed >= entry.remaining_ms {
                            entry.remaining_ms = 0;
                            if entry.payload.pin_on_timeout {
                                entry.minimized = true;
                                layout_changed = true;
                            } else {
                                expired_ids.push(entry.payload.id.clone());
                                layout_changed = true;
                            }
                        } else {
                            entry.remaining_ms -= elapsed;
                        }
                    }

                    if !expired_ids.is_empty() {
                        s.toasts
                            .retain(|t| !expired_ids.iter().any(|id| id == &t.payload.id));
                    }
                    let is_empty = s.toasts.is_empty();
                    if is_empty {
                        s.ticker_running = false;
                    }
                    cx.notify();
                    (expired_ids, layout_changed, is_empty)
                });

                let Ok((expired_ids, layout_changed, is_empty)) = tick_res else {
                    break;
                };

                if !expired_ids.is_empty() || layout_changed || is_empty {
                    cx.update(|cx| {
                        let bridge = CoreBridge::global(cx).clone();
                        for id in expired_ids {
                            bridge.notifier.handle_closed(&id, "expired");
                        }
                        sync_or_hide_toast_window(cx);
                    });
                }

                if is_empty {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Native GPUI View rendering the transparent floating toast notification stack.
pub struct ToastOverlayView {
    store: Entity<AppStore>,
    toast_state: Entity<ToastOverlayState>,
}

impl ToastOverlayView {
    pub fn new(
        store: Entity<AppStore>,
        toast_state: Entity<ToastOverlayState>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&toast_state, |_, _, cx| cx.notify()).detach();
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, toast_state }
    }
}

impl Render for ToastOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_dark, logo_src) = {
            let snap = self.store.read(cx);
            (
                snap.resolved_is_dark,
                LatchAssets::global(cx).brand_icon_source(&snap.settings.brand_icon),
            )
        };
        let colors = ToastThemeColors::for_mode(is_dark);
        let toasts = self.toast_state.read(cx).toasts.clone();
        let show_clear_all = toasts.len() >= 2;
        let state_clear = self.toast_state.clone();

        let cards: Vec<gpui_kit::AnyElement> = toasts
            .into_iter()
            .map(|entry| {
                let id = entry.payload.id.clone();
                let kind = entry.payload.kind.clone();
                let accent = colors.accent_for_kind(&kind);
                let pill_text = if !entry.payload.badge.trim().is_empty() {
                    entry.payload.badge.trim().to_ascii_uppercase()
                } else if !entry.payload.platform.trim().is_empty() {
                    entry.payload.platform.trim().to_ascii_uppercase()
                } else {
                    "LATCH".to_string()
                };
                let title_text = if entry.payload.title.trim().is_empty() {
                    "Approval Needed".to_string()
                } else {
                    entry.payload.title.clone()
                };
                let msg_text = entry.payload.message.trim().to_string();
                let snippet_text = entry.extra_snippet().to_string();
                let cta_text = if entry.payload.cta_text.trim().is_empty() {
                    if kind == "internal-approval" {
                        "Click to review in Latch".to_string()
                    } else {
                        "Click to jump to tab".to_string()
                    }
                } else {
                    entry.payload.cta_text.clone()
                };
                let brand_text = if entry.payload.brand_title.trim().is_empty() {
                    "Latch".to_string()
                } else {
                    entry.payload.brand_title.clone()
                };
                let age_text = entry.age_short();
                let minimized = entry.minimized;
                let progress = entry.progress_fraction();
                let logo_card = logo_src.clone();

                let state_click = self.toast_state.clone();
                let id_click = id.clone();

                let state_close = self.toast_state.clone();
                let id_close = id.clone();

                let state_hover = self.toast_state.clone();
                let id_hover = id.clone();

                let card = div()
                    .id(SharedString::from(format!("desktop-toast-{id}")))
                    .relative()
                    .w_full()
                    .flex_shrink_0()
                    .rounded(px(if minimized { 12.0 } else { 14.0 }))
                    .bg(colors.card_bg)
                    .border_1()
                    .border_color(colors.card_border)
                    .shadow_md()
                    .hover(move |s| {
                        s.bg(colors.card_hover_bg)
                            .border_color(colors.card_hover_border)
                    })
                    .active(|s| s.opacity(0.92))
                    .cursor_pointer()
                    .on_hover(move |hovered, _, cx| {
                        state_hover.update(cx, |s, cx| s.set_hovered(&id_hover, *hovered, cx));
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        let is_empty = state_click.update(cx, |s, cx| {
                            s.remove_toast(&id_click, cx);
                            s.toasts.is_empty()
                        });
                        if is_empty {
                            invalidate_pending_toast_layout();
                            #[cfg(target_os = "windows")]
                            if let Some(hwnd) = raw_hwnd(window) {
                                crate::win32_overlay::hide_toast_window(hwnd);
                            }
                        }
                        cx.defer(sync_or_hide_toast_window);
                        CoreBridge::global(cx).notifier.handle_clicked(&id_click);
                    })
                    .child(
                        div()
                            .w_full()
                            .px(px(if minimized { 10.0 } else { 14.0 }))
                            .pt(px(if minimized { 8.0 } else { 12.0 }))
                            .pb(px(if minimized { 8.0 } else { 10.0 }))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                // Header row: logo + badge pill + title | age + close
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .w(px(if minimized { 20.0 } else { 22.0 }))
                                                    .h(px(if minimized { 20.0 } else { 22.0 }))
                                                    .rounded(px(6.0))
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .child(
                                                        img(logo_card)
                                                            .w(px(if minimized {
                                                                20.0
                                                            } else {
                                                                22.0
                                                            }))
                                                            .h(px(if minimized {
                                                                20.0
                                                            } else {
                                                                22.0
                                                            })),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .px(px(if minimized { 7.0 } else { 8.0 }))
                                                    .py(px(2.0))
                                                    .rounded(px(999.0))
                                                    .bg(colors.surface_pill)
                                                    .text_size(px(if minimized {
                                                        11.0
                                                    } else {
                                                        11.5
                                                    }))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(accent)
                                                    .flex_shrink_0()
                                                    .child(pill_text),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(if minimized {
                                                        14.0
                                                    } else {
                                                        15.5
                                                    }))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(colors.text)
                                                    .child(title_text),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .flex_shrink_0()
                                            .when(minimized, |this| {
                                                this.child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(colors.muted)
                                                        .px(px(2.0))
                                                        .child(age_text),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "desktop-toast-close-{id}"
                                                    )))
                                                    .w(px(26.0))
                                                    .h(px(26.0))
                                                    .rounded(px(8.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_color(colors.muted)
                                                    .hover(move |s| {
                                                        s.bg(colors.close_hover)
                                                            .text_color(colors.text)
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        move |_, window, cx| {
                                                            cx.stop_propagation();
                                                            let is_empty =
                                                                state_close.update(cx, |s, cx| {
                                                                    s.remove_toast(&id_close, cx);
                                                                    s.toasts.is_empty()
                                                                });
                                                            if is_empty {
                                                                invalidate_pending_toast_layout();
                                                                #[cfg(target_os = "windows")]
                                                                if let Some(hwnd) = raw_hwnd(window)
                                                                {
                                                                    crate::win32_overlay::hide_toast_window(hwnd);
                                                                }
                                                            }
                                                            cx.defer(sync_or_hide_toast_window);
                                                            CoreBridge::global(cx)
                                                                .notifier
                                                                .handle_closed(
                                                                    &id_close,
                                                                    "dismissed",
                                                                );
                                                        },
                                                    )
                                                    .child(Icon::new(IconName::X).size(px(15.0))),
                                            ),
                                    ),
                            )
                            .when(!minimized, |this| {
                                this.when(!msg_text.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .w_full()
                                            .text_size(px(14.0))
                                            .line_height(px(20.0))
                                            .text_color(colors.muted)
                                            .child(msg_text),
                                    )
                                })
                                .when(!snippet_text.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .w_full()
                                            .px(px(9.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .bg(colors.snippet_bg)
                                            .border_1()
                                            .border_color(colors.card_border)
                                            .text_size(px(12.5))
                                            .text_color(colors.text)
                                            .truncate()
                                            .child(snippet_text),
                                    )
                                })
                                .child(
                                    div()
                                        .w_full()
                                        .pt(px(2.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(px(12.5))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors.cta)
                                                .child(cta_text),
                                        )
                                        .child(
                                            div()
                                                .text_color(colors.muted)
                                                .child(brand_text),
                                        ),
                                )
                                .child(
                                    // Inset rounded countdown track so bottom corners stay uniformly rounded
                                    div()
                                        .w_full()
                                        .mt(px(2.0))
                                        .h(px(3.5))
                                        .rounded(px(999.0))
                                        .bg(colors.progress_track)
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(progress))
                                                .rounded(px(999.0))
                                                .bg(accent),
                                        ),
                                )
                            }),
                    );

                card.with_animation(
                    SharedString::from(format!("toast-enter-{id}")),
                    Animation::new(Duration::from_millis(190)).with_easing(ease_out_quint()),
                    |el, delta| el.opacity(0.15 + 0.85 * delta).mt(px((1.0 - delta) * 8.0)),
                )
                .into_any_element()
            })
            .collect();

        div()
            .size_full()
            .font_family(cx.theme().font_family.clone())
            .bg(rgba(0x00000000))
            .p(px(7.0))
            .flex()
            .flex_col()
            .justify_end()
            .gap(px(8.0))
            .when(show_clear_all, |this| {
                this.child(
                    div()
                        .w_full()
                        .px(px(2.0))
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .id("btn-toast-clear-all")
                                .px(px(12.0))
                                .py(px(4.5))
                                .rounded(px(999.0))
                                .bg(colors.card_bg)
                                .border_1()
                                .border_color(colors.card_border)
                                .hover(move |s| {
                                    s.bg(colors.card_hover_bg)
                                        .border_color(colors.card_hover_border)
                                        .text_color(colors.text)
                                })
                                .active(|s| s.opacity(0.88))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.muted)
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cx.stop_propagation();
                                    let ids = state_clear.update(cx, |s, cx| s.clear_all(cx));
                                    invalidate_pending_toast_layout();
                                    #[cfg(target_os = "windows")]
                                    if let Some(hwnd) = raw_hwnd(window) {
                                        crate::win32_overlay::hide_toast_window(hwnd);
                                    }
                                    cx.defer(sync_or_hide_toast_window);
                                    let notifier = CoreBridge::global(cx).notifier.clone();
                                    for id in ids {
                                        notifier.handle_closed(&id, "dismissed");
                                    }
                                })
                                .child("Clear all"),
                        ),
                )
            })
            .child(
                div()
                    .id("desktop-toast-cards-scroll")
                    .w_full()
                    .max_h(px(if show_clear_all {
                        (TOAST_WINDOW_MAX_HEIGHT as f32) - 54.0
                    } else {
                        (TOAST_WINDOW_MAX_HEIGHT as f32) - 14.0
                    }))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(cards),
            )
    }
}

/// Ensure the native transparent toast window is opened, sized, positioned bottom-right
/// (without stealing focus), or destroyed cleanly when the stack is empty so no leftover
/// overlay HWND ever remains on the desktop.
///
/// IMPORTANT: Win32 `SetWindowPos` synchronously sends `WM_SIZE` / `WM_MOVE` / `WM_SHOWWINDOW`,
/// which re-enter GPUI via `AsyncApp::update_window` (`app.try_borrow_mut()`). Calling
/// `SetWindowPos` while `&mut App` is borrowed fails that borrow silently and leaves GPUI's
/// `window.viewport_size` stuck at `CW_USEDEFAULT`, pushing bottom-aligned toasts off the
/// swapchain. Therefore all Win32 positioning/show calls MUST run in a foreground `cx.spawn`
/// task *outside* any `AppCell` borrow, guarded by `TOAST_LAYOUT_GEN`.
pub fn sync_or_hide_toast_window(cx: &mut App) {
    let bridge = CoreBridge::global(cx).clone();
    let (desired_height, smoke_mode, already_configured) = {
        let s = bridge.toast_state.read(cx);
        (
            s.compute_desired_height(),
            s.smoke_mode,
            s.window_configured,
        )
    };

    let layout_gen = TOAST_LAYOUT_GEN.fetch_add(1, Ordering::SeqCst) + 1;

    if let Some(handle) = bridge.get_toast_window() {
        if smoke_mode || desired_height <= 0.0 {
            let _ = handle.update(cx, |_, window, _| {
                #[cfg(target_os = "windows")]
                if let Some(hwnd) = raw_hwnd(window) {
                    crate::win32_overlay::hide_toast_window(hwnd);
                }
                window.remove_window();
            });
            bridge.clear_toast_window();
            bridge.toast_state.update(cx, |s, _| {
                s.window_configured = false;
            });
            return;
        }

        let need_cfg = !already_configured;
        let win_info = handle.update(cx, |_, window, _| {
            #[cfg(target_os = "windows")]
            let hwnd = raw_hwnd(window);
            #[cfg(not(target_os = "windows"))]
            let hwnd: Option<isize> = None;
            (hwnd, window.scale_factor() as f64)
        });

        match win_info {
            Ok((hwnd_opt, scale)) => {
                if need_cfg {
                    bridge.toast_state.update(cx, |s, _| {
                        s.window_configured = true;
                    });
                }
                cx.spawn(async move |async_cx| {
                    if TOAST_LAYOUT_GEN.load(Ordering::SeqCst) != layout_gen {
                        return;
                    }
                    #[cfg(target_os = "windows")]
                    if let Some(hwnd) = hwnd_opt {
                        if need_cfg {
                            crate::win32_overlay::configure_toast_window(hwnd);
                        }
                        crate::win32_overlay::position_toast_bottom_right(
                            hwnd,
                            TOAST_WINDOW_WIDTH,
                            desired_height,
                            scale,
                        );
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = (hwnd_opt, need_cfg, scale);
                        let _ = handle.update(async_cx, |_, window, _| {
                            window.resize(size(
                                px(TOAST_WINDOW_WIDTH as f32),
                                px(desired_height as f32),
                            ));
                        });
                    }
                    if TOAST_LAYOUT_GEN.load(Ordering::SeqCst) != layout_gen {
                        return;
                    }
                    let _ = handle.update(async_cx, |_, window, _| {
                        window.refresh();
                    });
                })
                .detach();
                return;
            }
            Err(_) => {
                bridge.clear_toast_window();
                bridge.toast_state.update(cx, |s, _| {
                    s.window_configured = false;
                });
            }
        }
    }

    if desired_height <= 0.0 || smoke_mode {
        return;
    }

    if bridge.toast_state.read(cx).window_opening {
        return;
    }
    bridge.toast_state.update(cx, |s, _| {
        s.window_opening = true;
    });

    let (work_left, work_top, work_right, work_bottom) = crate::win32_overlay::primary_work_area();
    let dpi_scale = crate::win32_overlay::primary_scale_factor().max(1.0) as f32;
    let work_left_l = (work_left as f32) / dpi_scale;
    let work_top_l = (work_top as f32) / dpi_scale;
    let work_right_l = (work_right as f32) / dpi_scale;
    let work_bottom_l = (work_bottom as f32) / dpi_scale;
    let w = TOAST_WINDOW_WIDTH as f32;
    let h = desired_height as f32;
    let origin_x = (work_right_l - w - 10.0).max(work_left_l);
    let origin_y = (work_bottom_l - h - 10.0).max(work_top_l);

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(origin_x), px(origin_y)),
            size(px(w), px(h)),
        ))),
        titlebar: None,
        focus: false,
        show: cfg!(not(target_os = "windows")),
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..WindowOptions::default()
    };

    let store = bridge.store.clone();
    let toast_state = bridge.toast_state.clone();
    let bridge_for_win = bridge.clone();

    // Open directly via `cx.open_window` (bypassing `gpui_kit::open_window`'s `gpui_base::Root`
    // wrapper) so `gpui-component`'s `WindowStateHost` plugin never paints an opaque
    // `theme.tokens.background` rectangle over the transparent DirectComposition swapchain.
    let open_task = cx.open_window(options, move |_window, cx| {
        cx.new(|cx| ToastOverlayView::new(store, toast_state, cx))
    });

    cx.spawn(async move |cx| {
        let res = open_task.await;
        cx.update(|cx| {
            let pending_acks = bridge_for_win.toast_state.update(cx, |s, _| {
                s.window_opening = false;
                std::mem::take(&mut s.pending_window_acks)
            });
            match res {
                Ok(handle) => {
                    bridge_for_win.set_toast_window(handle.into());
                    // Apply pure WS_POPUP + disable DWM border/accent and position outside AppCell borrow.
                    sync_or_hide_toast_window(cx);
                    let live_ids: Vec<String> = bridge_for_win.toast_state.update(cx, |s, cx| {
                        cx.notify();
                        s.toasts.iter().map(|t| t.payload.id.clone()).collect()
                    });
                    for ack in pending_acks {
                        if live_ids.iter().any(|id| id == &ack.toast_id) {
                            dispatch_render_ack(&bridge_for_win, ack);
                        }
                    }
                }
                Err(_) => {
                    if !pending_acks.is_empty() {
                        bridge_for_win.toast_state.update(cx, |s, cx| {
                            for ack in &pending_acks {
                                s.toasts.retain(|t| t.payload.id != ack.toast_id);
                            }
                            cx.notify();
                        });
                        for ack in pending_acks {
                            bridge_for_win.notifier.confirm_render(
                                &ack.toast_id,
                                false,
                                None,
                                Some("toast-window-open-failed".to_string()),
                            );
                        }
                    }
                }
            }
        });
    })
    .detach();
}

fn dispatch_render_ack(bridge: &CoreBridge, ack: PendingRenderAck) {
    let notifier = bridge.notifier.clone();
    let audio = bridge.audio.clone();
    if ack.play_sound {
        bridge.rt.spawn_blocking(move || {
            let status = audio.play_chime(&ack.sound_preset, ack.volume, &ack.kind);
            notifier.confirm_render(&ack.toast_id, true, Some(status.to_string()), None);
        });
    } else {
        notifier.confirm_render(&ack.toast_id, true, Some("disabled".to_string()), None);
    }
}

/// Handle a `NotifierUiCommand::ShowToast` end-to-end:
/// 1. Push onto the native GPUI toast stack and open/reposition the transparent overlay window.
/// 2. Only once the overlay window exists (or immediately in `--smoke-test`), synthesize & play
///    the requested audio chime on the dedicated `AudioEngine` worker thread.
/// 3. Report accurate render + sound confirmation back to `NotifierHandle::confirm_render`.
pub fn handle_show_desktop_toast(payload: ToastPayload, cx: &mut App) {
    let bridge = CoreBridge::global(cx).clone();
    let ack = PendingRenderAck {
        toast_id: payload.id.clone(),
        play_sound: payload.play_sound,
        sound_preset: payload.sound_preset.clone(),
        volume: payload.volume,
        kind: payload.kind.clone(),
    };

    if ack.toast_id.trim().is_empty() {
        return;
    }

    let inserted = bridge
        .toast_state
        .update(cx, |s, cx| s.push_toast(payload, cx));
    if !inserted {
        return;
    }

    if bridge.toast_state.read(cx).smoke_mode {
        dispatch_render_ack(&bridge, ack);
        return;
    }

    sync_or_hide_toast_window(cx);

    let window_ready = bridge.get_toast_window().is_some();
    let window_opening = bridge.toast_state.read(cx).window_opening;
    if window_ready {
        dispatch_render_ack(&bridge, ack);
    } else if window_opening {
        bridge.toast_state.update(cx, |s, _| {
            s.pending_window_acks.push(ack);
        });
    } else {
        bridge
            .toast_state
            .update(cx, |s, cx| s.remove_toast(&ack.toast_id, cx));
        bridge.notifier.confirm_render(
            &ack.toast_id,
            false,
            None,
            Some("toast-window-unavailable".to_string()),
        );
    }
}

/// Handle a `NotifierUiCommand::DismissToast` by removing the card and shrinking/hiding the overlay.
pub fn handle_dismiss_desktop_toast(id: &str, cx: &mut App) {
    let bridge = CoreBridge::global(cx).clone();
    let removed = bridge.toast_state.update(cx, |s, cx| s.remove_toast(id, cx));
    if removed {
        sync_or_hide_toast_window(cx);
    }
}
