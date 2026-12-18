use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, Rgba, Window, WindowAppearance, px, rgb, rgba};

/// Exact Latch Neutral Charcoal (Dark) & Day (Light) design tokens ported from `ui/styles.css`.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct LatchPalette {
    pub is_dark: bool,
    pub titlebar_bg: Hsla,
    pub bg: Hsla,
    pub sidebar_bg: Hsla,
    pub right_bg: Hsla,
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub surface_hover: Hsla,
    pub input_bg: Hsla,
    pub console_bg: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_fg: Hsla,
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub selected_bg: Hsla,
    pub selected_border: Hsla,
    pub green: Hsla,
    pub green_soft: Hsla,
    pub green_border: Hsla,
    pub amber: Hsla,
    pub amber_soft: Hsla,
    pub amber_border: Hsla,
    pub orange: Hsla,
    pub orange_soft: Hsla,
    pub orange_border: Hsla,
    pub red: Hsla,
    pub red_soft: Hsla,
    pub red_border: Hsla,
    pub rose: Hsla,
    pub scroll_thumb: Hsla,
    pub scroll_thumb_hover: Hsla,
}

impl Global for LatchPalette {}

fn hsla_rgba(hex: u32, alpha: f32) -> Hsla {
    let base: Rgba = rgb(hex);
    Hsla::from(Rgba {
        r: base.r,
        g: base.g,
        b: base.b,
        a: alpha,
    })
}

impl LatchPalette {
    pub fn dark() -> Self {
        Self {
            is_dark: true,
            titlebar_bg: rgb(0x181818).into(),
            bg: rgb(0x111111).into(),
            sidebar_bg: rgb(0x181818).into(),
            right_bg: rgb(0x151515).into(),
            surface: rgb(0x1b1b1b).into(),
            surface_2: rgb(0x242424).into(),
            surface_hover: rgb(0x2c2c2c).into(),
            input_bg: rgb(0x1e1e1e).into(),
            console_bg: rgb(0x0d0d0d).into(),
            border: hsla_rgba(0xffffff, 0.08),
            border_strong: hsla_rgba(0xffffff, 0.16),
            text: rgb(0xececec).into(),
            text_2: rgb(0xb4b4b4).into(),
            muted: rgb(0x848484).into(),
            accent: rgb(0x3b82f6).into(),
            accent_hover: rgb(0x2563eb).into(),
            accent_fg: rgb(0xffffff).into(),
            accent_soft: hsla_rgba(0x3b82f6, 0.14),
            accent_border: hsla_rgba(0x3b82f6, 0.42),
            selected_bg: hsla_rgba(0xffffff, 0.085),
            selected_border: hsla_rgba(0xffffff, 0.24),
            green: rgb(0x22c55e).into(),
            green_soft: hsla_rgba(0x22c55e, 0.12),
            green_border: hsla_rgba(0x22c55e, 0.28),
            amber: rgb(0xf59e0b).into(),
            amber_soft: hsla_rgba(0xf59e0b, 0.12),
            amber_border: hsla_rgba(0xf59e0b, 0.30),
            orange: rgb(0xf97316).into(),
            orange_soft: hsla_rgba(0xf97316, 0.15),
            orange_border: hsla_rgba(0xf97316, 0.42),
            red: rgb(0xef4444).into(),
            red_soft: hsla_rgba(0xef4444, 0.12),
            red_border: hsla_rgba(0xef4444, 0.30),
            rose: rgb(0xfb7185).into(),
            scroll_thumb: hsla_rgba(0xffffff, 0.14),
            scroll_thumb_hover: hsla_rgba(0xffffff, 0.26),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            titlebar_bg: rgb(0xf3f3f3).into(),
            bg: rgb(0xffffff).into(),
            sidebar_bg: rgb(0xf3f3f3).into(),
            right_bg: rgb(0xfafafa).into(),
            surface: rgb(0xffffff).into(),
            surface_2: rgb(0xececec).into(),
            surface_hover: rgb(0xe5e5e5).into(),
            input_bg: rgb(0xffffff).into(),
            console_bg: rgb(0x111111).into(),
            border: hsla_rgba(0x000000, 0.085),
            border_strong: hsla_rgba(0x000000, 0.17),
            text: rgb(0x0d0d0d).into(),
            text_2: rgb(0x424242).into(),
            muted: rgb(0x6e6e6e).into(),
            accent: rgb(0x2563eb).into(),
            accent_hover: rgb(0x1d4ed8).into(),
            accent_fg: rgb(0xffffff).into(),
            accent_soft: hsla_rgba(0x2563eb, 0.08),
            accent_border: hsla_rgba(0x2563eb, 0.36),
            selected_bg: hsla_rgba(0x000000, 0.055),
            selected_border: hsla_rgba(0x000000, 0.24),
            green: rgb(0x16a34a).into(),
            green_soft: hsla_rgba(0x16a34a, 0.10),
            green_border: hsla_rgba(0x16a34a, 0.26),
            amber: rgb(0xd97706).into(),
            amber_soft: hsla_rgba(0xd97706, 0.10),
            amber_border: hsla_rgba(0xd97706, 0.26),
            orange: rgb(0xea580c).into(),
            orange_soft: hsla_rgba(0xea580c, 0.11),
            orange_border: hsla_rgba(0xea580c, 0.36),
            red: rgb(0xdc2626).into(),
            red_soft: hsla_rgba(0xdc2626, 0.09),
            red_border: hsla_rgba(0xdc2626, 0.26),
            rose: rgb(0xf43f5e).into(),
            scroll_thumb: hsla_rgba(0x000000, 0.15),
            scroll_thumb_hover: hsla_rgba(0x000000, 0.28),
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }
}

/// Resolve `"dark"`, `"light"`, or `"system"` to a concrete `is_dark` flag.
pub fn resolve_is_dark(setting: &str, appearance: WindowAppearance) -> bool {
    match setting.trim().to_ascii_lowercase().as_str() {
        "light" => false,
        "dark" => true,
        _ => matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    }
}

/// Apply Latch's exact palette to both `LatchPalette` and `gpui-component`'s global `Theme`.
pub fn apply_latch_theme(theme_setting: &str, window: Option<&mut Window>, cx: &mut App) -> bool {
    let appearance = window
        .as_ref()
        .map(|w| w.appearance())
        .unwrap_or_else(|| cx.window_appearance());
    let is_dark = resolve_is_dark(theme_setting, appearance);
    let p = if is_dark {
        LatchPalette::dark()
    } else {
        LatchPalette::light()
    };

    cx.set_global(p);

    let mode = if is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };

    // First switch base mode so registered light/dark defaults load cleanly...
    Theme::change(mode, None, cx);

    // ...then project Latch's exact Neutral Charcoal / Day colors onto gpui-component's Theme.
    Theme::update(cx, |theme| {
        theme.radius = px(7.0);
        theme.radius_lg = px(10.0);
        theme.font_size = px(18.8);
        theme.mono_font_size = px(17.5);
        theme.focus_ring = false;
        theme.scrollbar_mode = ScrollbarMode::Always;

        let c = &mut theme.colors;
        c.background = p.bg;
        c.foreground = p.text;
        c.border = p.border;
        c.title_bar = p.titlebar_bg;
        c.title_bar_border = p.border;
        c.sidebar = p.sidebar_bg;
        c.sidebar_foreground = p.text;
        c.sidebar_border = p.border;
        c.sidebar_accent = p.selected_bg;
        c.sidebar_accent_foreground = p.text;
        c.sidebar_primary = p.accent;
        c.sidebar_primary_foreground = p.accent_fg;

        c.primary = p.accent;
        c.primary_hover = p.accent_hover;
        c.primary_active = p.accent_hover;
        c.primary_foreground = p.accent_fg;
        c.button_primary = p.accent;
        c.button_primary_hover = p.accent_hover;
        c.button_primary_active = p.accent_hover;
        c.button_primary_foreground = p.accent_fg;

        c.secondary = p.surface_2;
        c.secondary_hover = p.surface_hover;
        c.secondary_active = p.surface_hover;
        c.secondary_foreground = p.text;
        c.button = p.surface_2;
        c.button_hover = p.surface_hover;
        c.button_active = p.surface_hover;
        c.button_foreground = p.text;
        c.button_secondary = p.surface_2;
        c.button_secondary_hover = p.surface_hover;
        c.button_secondary_active = p.surface_hover;
        c.button_secondary_foreground = p.text;

        c.accent = p.selected_bg;
        c.accent_foreground = p.text;
        c.muted = p.surface;
        c.muted_foreground = p.muted;
        c.input = p.input_bg;
        c.popover = p.surface;
        c.popover_foreground = p.text;
        c.group_box = p.surface;
        c.group_box_foreground = p.text;

        c.list = p.bg;
        c.list_hover = p.surface_hover;
        c.list_active = p.selected_bg;
        c.list_active_border = p.selected_border;
        c.list_head = p.surface;
        c.list_even = p.surface;

        c.tab_bar = p.bg;
        c.tab = rgba(0x00000000).into();
        c.tab_active = p.surface_2;
        c.tab_foreground = p.muted;
        c.tab_active_foreground = p.text;

        c.danger = p.red;
        c.danger_foreground = p.accent_fg;
        c.button_danger = p.red;
        c.button_danger_foreground = p.accent_fg;
        c.success = p.green;
        c.success_foreground = p.accent_fg;
        c.warning = p.amber;
        c.warning_foreground = p.accent_fg;
        c.info = p.accent;
        c.info_foreground = p.accent_fg;

        c.scrollbar = rgba(0x00000000).into();
        c.scrollbar_thumb = p.scroll_thumb;
        c.scrollbar_thumb_hover = p.scroll_thumb_hover;
        c.link = p.accent;
        c.link_hover = p.accent_hover;
        c.selection = p.accent_soft;
        c.ring = p.selected_border;
        c.window_border = p.border_strong;
    });

    if let Some(win) = window {
        apply_win32_chrome(win, is_dark);
    }

    is_dark
}

/// Apply `AppSettings.ui_scale` (clamped `85..=130`) to the GPUI window rem size and
/// `gpui-component` typography. Uses a 23.4px base rem at 100% (+30% uplift over 18px)
/// so GPUI DirectWrite text is crisp and comfortably readable on Windows desktops.
pub fn apply_ui_scale(ui_scale: u32, window: &mut Window, cx: &mut App) {
    let clamped = ui_scale.clamp(85, 130) as f32;
    let factor = clamped / 100.0;
    let rem_px = 23.4 * factor;
    window.set_rem_size(px(rem_px));
    Theme::update(cx, |theme| {
        theme.font_size = px(18.8 * factor);
        theme.mono_font_size = px(17.5 * factor);
    });
}

/// Extract the native Win32 HWND from a GPUI window (when on Windows).
#[cfg(target_os = "windows")]
pub fn raw_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn raw_hwnd(_window: &Window) -> Option<isize> {
    None
}

/// Paint Windows 11 DWM border & caption colors so neutral gray borders match Latch's theme.
pub fn apply_win32_chrome(window: &Window, is_dark: bool) {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = raw_hwnd(window) {
        crate::win32_overlay::configure_main_window_chrome(hwnd, is_dark);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, is_dark);
}
