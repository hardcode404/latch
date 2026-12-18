use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, img, prelude::FluentBuilder as _, px, rgba, App, ClipboardItem, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Size,
    StatefulInteractiveElement, Styled, Window,
};
use latch_protocol::AppSettings;
use serde_json::{json, Value};

use crate::assets::LatchAssets;
use crate::bridge::CoreBridge;
use crate::modals::ui::{
    ag_group, form_checkbox_row, form_hint, form_label, modal_card_frame_viewport,
    modal_footer_bar, modal_header_bar, modal_select_dropdown,
};
use crate::modals::ModalHost;
use crate::state::{ActiveModal, AppStore, ToastKind};
use crate::theme::{apply_latch_theme, apply_ui_scale, LatchPalette};
use crate::views::helpers::{action_btn, field_caption, icon_size_for_font, BtnVariant};

#[derive(Debug, Clone, Default)]
pub struct LanStatusView {
    pub running: bool,
    pub has_password: bool,
    pub port: u16,
    pub active_sessions: u64,
    pub urls: Vec<String>,
    pub tailscale_urls: Vec<String>,
}

impl LanStatusView {
    pub fn from_value(v: &Value) -> Self {
        Self {
            running: v.get("running").and_then(Value::as_bool).unwrap_or(false),
            has_password: v
                .get("hasPassword")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            port: v.get("port").and_then(Value::as_u64).unwrap_or(3790) as u16,
            active_sessions: v
                .get("activeSessions")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            urls: v
                .get("urls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
            tailscale_urls: v
                .get("tailscaleUrls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

pub struct SettingsFormState {
    pub active_tab: String,
    pub draft: AppSettings,
    pub apply_mode_existing: bool,
    pub lan_status: LanStatusView,
    pub chrome_ext_path: String,
    pub brand_title_input: Entity<InputState>,
    pub app_instr_input: Entity<TextareaState>,
    pub ctx_budget_input: Entity<InputState>,
    pub ctx_warn_input: Entity<InputState>,
    pub ctx_urgent_input: Entity<InputState>,
    pub ctx_idle_input: Entity<InputState>,
    pub ctx_img_tokens_input: Entity<InputState>,
    pub list_dir_max_input: Entity<InputState>,
    pub extra_skills_input: Entity<TextareaState>,
    pub tailscale_path_input: Entity<InputState>,
    pub base_port_input: Entity<InputState>,
    pub health_interval_input: Entity<InputState>,
    pub auto_cp_input: Entity<InputState>,
    pub max_logs_input: Entity<InputState>,
    pub lan_port_input: Entity<InputState>,
    pub lan_pwd_input: Entity<InputState>,
    pub lan_pwd_confirm_input: Entity<InputState>,
}

impl SettingsFormState {
    pub fn hydrate(
        &mut self,
        tab: &str,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut gpui_kit::Context<ModalHost>,
    ) {
        self.active_tab = if tab.trim().is_empty() {
            "branding".to_string()
        } else {
            tab.to_string()
        };
        self.draft = settings.clone();
        self.apply_mode_existing = false;
        self.lan_status.has_password = !settings.lan_control_password_hash.is_empty();
        self.lan_status.port = settings.lan_control_port;

        let s = settings;
        let bt = s.brand_title.clone();
        self.brand_title_input
            .update(cx, |i, cx| i.set_value(bt, window, cx));
        let ai = s.app_system_instructions.clone();
        self.app_instr_input
            .update(cx, |i, cx| i.set_value(ai, window, cx));
        let cb = s.context_budget_tokens.to_string();
        self.ctx_budget_input
            .update(cx, |i, cx| i.set_value(cb, window, cx));
        let cw = s.context_warn_pct.to_string();
        self.ctx_warn_input
            .update(cx, |i, cx| i.set_value(cw, window, cx));
        let cu = s.context_urgent_pct.to_string();
        self.ctx_urgent_input
            .update(cx, |i, cx| i.set_value(cu, window, cx));
        let ci = s.context_idle_reset_min.to_string();
        self.ctx_idle_input
            .update(cx, |i, cx| i.set_value(ci, window, cx));
        let cim = s.context_image_tokens.to_string();
        self.ctx_img_tokens_input
            .update(cx, |i, cx| i.set_value(cim, window, cx));
        let ldm = s.list_dir_max_per_folder.to_string();
        self.list_dir_max_input
            .update(cx, |i, cx| i.set_value(ldm, window, cx));
        let esd = s.extra_skill_dirs.join("\n");
        self.extra_skills_input
            .update(cx, |i, cx| i.set_value(esd, window, cx));
        let tsp = s.tailscale_path.clone();
        self.tailscale_path_input
            .update(cx, |i, cx| i.set_value(tsp, window, cx));
        let bp = s.base_port.to_string();
        self.base_port_input
            .update(cx, |i, cx| i.set_value(bp, window, cx));
        let hi = s.tunnel_health_interval_sec.to_string();
        self.health_interval_input
            .update(cx, |i, cx| i.set_value(hi, window, cx));
        let acp = s.auto_checkpoint_sec.to_string();
        self.auto_cp_input
            .update(cx, |i, cx| i.set_value(acp, window, cx));
        let ml = s.max_log_lines.to_string();
        self.max_logs_input
            .update(cx, |i, cx| i.set_value(ml, window, cx));
        let lp = s.lan_control_port.to_string();
        self.lan_port_input
            .update(cx, |i, cx| i.set_value(lp, window, cx));
        self.lan_pwd_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.lan_pwd_confirm_input
            .update(cx, |i, cx| i.set_value("", window, cx));
    }

    pub fn collect_patch(&self, cx: &App) -> Value {
        let d = &self.draft;
        let brand_title = self.brand_title_input.read(cx).value().trim().to_string();
        let brand_title = if brand_title.is_empty() {
            "Latch".to_string()
        } else {
            brand_title.chars().take(60).collect()
        };
        let app_instr = self.app_instr_input.read(cx).value().to_string();
        let ctx_budget = self
            .ctx_budget_input
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .unwrap_or(d.context_budget_tokens)
            .min(2_000_000);
        let ctx_warn = self
            .ctx_warn_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.context_warn_pct)
            .clamp(10, 95);
        let ctx_urgent = self
            .ctx_urgent_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.context_urgent_pct)
            .clamp(20, 100);
        let ctx_idle = self
            .ctx_idle_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.context_idle_reset_min)
            .min(1440);
        let ctx_img = self
            .ctx_img_tokens_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.context_image_tokens)
            .min(20_000);
        let list_dir_max = self
            .list_dir_max_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.list_dir_max_per_folder)
            .min(500);
        let extra_skills: Vec<String> = self
            .extra_skills_input
            .read(cx)
            .value()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        let tailscale_path = self
            .tailscale_path_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let base_port = self
            .base_port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(d.base_port)
            .clamp(1024, 65000);
        let health_sec = self
            .health_interval_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.tunnel_health_interval_sec)
            .min(3600);
        let auto_cp = self
            .auto_cp_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.auto_checkpoint_sec)
            .min(300);
        let max_logs = self
            .max_logs_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(d.max_log_lines)
            .clamp(50, 5000);
        let lan_port = self
            .lan_port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(d.lan_control_port)
            .clamp(1024, 65000);

        json!({
            "brandTitle": brand_title,
            "brandIcon": d.brand_icon,
            "theme": d.theme,
            "uiScale": d.ui_scale.clamp(85, 130),
            "appSystemInstructions": app_instr,
            "relaxedToolHints": d.relaxed_tool_hints,
            "contextBudgetTokens": ctx_budget,
            "contextWarnPct": ctx_warn,
            "contextUrgentPct": ctx_urgent,
            "contextIdleResetMin": ctx_idle,
            "contextImageTokens": ctx_img,
            "listDirMaxPerFolder": list_dir_max,
            "extraSkillDirs": extra_skills,
            "defaultTunnelProvider": d.default_tunnel_provider,
            "tailscalePath": tailscale_path,
            "defaultApprovalMode": d.default_approval_mode,
            "basePort": base_port,
            "tunnelHealthIntervalSec": health_sec,
            "autoCheckpointSec": auto_cp,
            "maxLogLines": max_logs,
            "autoResumeOnBoot": d.auto_resume_on_boot,
            "notifyLinkRegen": d.notify_link_regen,
            "weeklyRotationReminder": d.weekly_rotation_reminder,
            "minimizeToTray": d.minimize_to_tray,
            "lanControlEnabled": d.lan_control_enabled,
            "lanControlPort": lan_port,
            "screenshotResolution": d.screenshot_resolution,
            "enableBrowserTool": d.enable_browser_tool,
            "browserAllowExternalUrls": d.browser_allow_external_urls,
            "desktopNotificationsEnabled": d.desktop_notifications_enabled,
            "notifyInternalApprovals": d.notify_internal_approvals,
            "desktopNotificationSound": d.desktop_notification_sound,
            "desktopNotificationPreset": d.desktop_notification_preset,
            "desktopNotificationDonePreset": d.desktop_notification_done_preset,
            "desktopNotificationVolume": d.desktop_notification_volume.clamp(10, 100),
        })
    }
}

pub fn render_settings_modal(
    sf: &SettingsFormState,
    open_dd: Option<&str>,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let active_tab = sf.active_tab.clone();
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 185.0).max(320.0);

    let tabs = [
        ("branding", "Branding & Appearance"),
        ("instructions", "System Instructions"),
        ("context", "Context & Skills"),
        ("general", "General & Tunnels"),
        ("lan", "LAN & Mobile"),
        ("browser", "Browser & Tools"),
    ];

    let st_x = store.clone();
    let st_cancel = store.clone();
    let orig_scale = store.read(cx).settings.ui_scale;
    let orig_theme = store.read(cx).settings.theme.clone();
    let orig_theme_x = orig_theme.clone();
    let st_save = store.clone();
    let host_save = host.clone();

    let body_content: gpui_kit::AnyElement = match active_tab.as_str() {
        "instructions" => render_tab_instructions(sf, host, p).into_any_element(),
        "context" => render_tab_context(sf, host, p).into_any_element(),
        "general" => render_tab_general(sf, host, store, open_dd, p).into_any_element(),
        "lan" => render_tab_lan(sf, host, store, p).into_any_element(),
        "browser" => render_tab_browser(sf, host, store, open_dd, p).into_any_element(),
        _ => render_tab_branding(sf, host, store, open_dd, p, cx).into_any_element(),
    };

    modal_card_frame_viewport(1040.0, viewport, p)
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(p.border)
                .flex_shrink_0()
                .child(modal_header_bar("Settings", None, p, move |_, win, cx| {
                    let is_dark = apply_latch_theme(&orig_theme_x, Some(win), cx);
                    apply_ui_scale(orig_scale, win, cx);
                    st_x.update(cx, |s, cx| {
                        s.resolved_is_dark = is_dark;
                        s.close_modal(cx);
                    });
                }))
                .child(
                    div()
                        .w_full()
                        .px(px(16.0))
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(tabs.into_iter().map(|(key, label)| {
                            let is_active = active_tab == key;
                            let h_t = host.clone();
                            div()
                                .id(SharedString::from(format!("stab-btn-{key}")))
                                .px(px(10.0))
                                .py(px(8.0))
                                .border_b_2()
                                .border_color(if is_active {
                                    p.accent
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .cursor_pointer()
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active { p.text } else { p.muted })
                                .hover(move |s| s.text_color(p.text))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    h_t.update(cx, |m, cx| {
                                        m.settings_form.active_tab = key.to_string();
                                        m.open_dropdown = None;
                                        cx.notify();
                                    });
                                    if key == "lan" {
                                        refresh_lan_status(h_t.clone(), cx);
                                    } else if key == "browser" {
                                        refresh_chrome_ext_info(h_t.clone(), cx);
                                    }
                                })
                                .child(label)
                        })),
                ),
        )
        .child(
            div()
                .id("settings-modal-body-scroll")
                .w_full()
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(14.0))
                .overflow_y_scrollbar()
                .child(body_content),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-settings",
                    "Cancel",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, win, cx| {
                        let is_dark = apply_latch_theme(&orig_theme, Some(win), cx);
                        apply_ui_scale(orig_scale, win, cx);
                        st_cancel.update(cx, |s, cx| {
                            s.resolved_is_dark = is_dark;
                            s.close_modal(cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-save-settings",
                    "Save Settings",
                    Some(IconName::Check),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, win, cx| {
                        let (patch, apply_mode, next_scale, next_theme) = {
                            let m = host_save.read(cx);
                            (
                                m.settings_form.collect_patch(cx),
                                m.settings_form.apply_mode_existing,
                                m.settings_form.draft.ui_scale,
                                m.settings_form.draft.theme.clone(),
                            )
                        };
                        let is_dark = apply_latch_theme(&next_theme, Some(win), cx);
                        apply_ui_scale(next_scale, win, cx);
                        let st_cb = st_save.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:update-settings",
                            vec![json!({
                                "patch": patch,
                                "applyModeToExisting": apply_mode
                            })],
                            cx,
                            move |outcome, cx| {
                                st_cb.update(cx, |s, cx| {
                                    s.resolved_is_dark = is_dark;
                                    if let Some(res) = outcome.response.result {
                                        s.apply_settings_patch(&res, cx);
                                    }
                                    if outcome.response.ok {
                                        s.close_modal(cx);
                                        s.push_toast("Settings saved", ToastKind::Success, cx);
                                    } else {
                                        let err = outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Save settings failed".to_string());
                                        s.push_toast(err, ToastKind::Error, cx);
                                    }
                                });
                            },
                        );
                    },
                )),
        )
}

pub fn refresh_lan_status(host: Entity<ModalHost>, cx: &mut App) {
    CoreBridge::global(cx)
        .clone()
        .invoke("latch:get-lan-status", vec![], cx, move |outcome, cx| {
            if let Some(val) = outcome.response.result {
                let parsed = LanStatusView::from_value(&val);
                host.update(cx, |m, cx| {
                    m.settings_form.lan_status = parsed;
                    cx.notify();
                });
            }
        });
}

pub fn refresh_chrome_ext_info(host: Entity<ModalHost>, cx: &mut App) {
    CoreBridge::global(cx).clone().invoke(
        "latch:get-chrome-extension-info",
        vec![],
        cx,
        move |outcome, cx| {
            if let Some(path) = outcome
                .response
                .result
                .as_ref()
                .and_then(|v| v.get("targetDir").or_else(|| v.get("dir")))
                .and_then(Value::as_str)
            {
                let p_str = path.to_string();
                host.update(cx, |m, cx| {
                    m.settings_form.chrome_ext_path = p_str;
                    cx.notify();
                });
            }
        },
    );
}

fn render_tab_branding(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    open_dd: Option<&str>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let draft = &sf.draft;
    let logo_src = LatchAssets::global(cx).brand_icon_source(&draft.brand_icon);
    let live_title = {
        let raw = sf.brand_title_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            "Latch".to_string()
        } else {
            raw
        }
    };
    let theme_val = draft.theme.clone();
    let theme_label = match theme_val.as_str() {
        "light" => "Day Mode (Light)",
        "system" => "Match System",
        _ => "Night Mode (Dark)",
    };
    let scale = draft.ui_scale.clamp(85, 130);
    let has_custom_icon = !draft.brand_icon.trim().is_empty();

    let h_icon_pick = host.clone();
    let st_icon_err = store.clone();
    let h_icon_reset = host.clone();
    let h_theme_tog = host.clone();
    let h_theme_pick = host.clone();
    let st_theme_pick = store.clone();
    let h_scale_dec = host.clone();
    let h_scale_inc = host.clone();
    let h_scale_reset = host.clone();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        // Preview card
        .child(
            div()
                .w_full()
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(p.bg)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(field_caption("CHAT CLIENT MCP IDENTITY PREVIEW", p))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .rounded(px(8.0))
                                .bg(p.surface_2)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .overflow_hidden()
                                .child(img(logo_src).w(px(26.0)).h(px(26.0))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(14.0 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(live_title),
                                        )
                                        .when(has_custom_icon, |this| {
                                            this.child(
                                                div()
                                                    .px(px(6.0))
                                                    .py(px(1.0))
                                                    .rounded(px(999.0))
                                                    .bg(p.green_soft)
                                                    .border_1()
                                                    .border_color(p.green_border)
                                                    .text_size(gpui_kit::Rems(10.0 / 16.0))
                                                    .text_color(p.green)
                                                    .child("Custom Icon"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.muted)
                                        .child("MCP Server · Reflected in chat tool headers & favicon"),
                                ),
                        ),
                ),
        )
        // Settings rows
        .child(
            ag_group(p)
                .child(settings_row(
                    "Custom MCP Title",
                    "Name shown in connected AI chat clients (default: Latch)",
                    true,
                    p,
                    div()
                        .w(px(260.0))
                        .child(Input::new(&sf.brand_title_input).h(px(36.0))),
                ))
                .child(settings_row(
                    "Custom Brand Icon",
                    "SVG, PNG, or WebP up to 350 KB",
                    true,
                    p,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-pick-brand-icon",
                            "Upload…",
                            None,
                            BtnVariant::Secondary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                let h = h_icon_pick.clone();
                                let st = st_icon_err.clone();
                                CoreBridge::global(cx).clone().pick_brand_icon_async(
                                    cx,
                                    move |res, cx| match res {
                                        Ok(Some(data_uri)) => {
                                            h.update(cx, |m, cx| {
                                                m.settings_form.draft.brand_icon = data_uri;
                                                cx.notify();
                                            });
                                            st.update(cx, |s, cx| {
                                                s.push_toast(
                                                    "Custom icon loaded (Save Settings to apply)",
                                                    ToastKind::Info,
                                                    cx,
                                                );
                                            });
                                        }
                                        Ok(None) => {}
                                        Err(e) => {
                                            st.update(cx, |s, cx| {
                                                s.push_toast(e, ToastKind::Error, cx);
                                            });
                                        }
                                    },
                                );
                            },
                        ))
                        .child(action_btn(
                            "btn-reset-brand-icon",
                            "Default",
                            None,
                            BtnVariant::Ghost,
                            !has_custom_icon,
                            true,
                            p,
                            move |_, _, cx| {
                                h_icon_reset.update(cx, |m, cx| {
                                    m.settings_form.draft.brand_icon.clear();
                                    cx.notify();
                                });
                            },
                        )),
                ))
                .child(settings_row(
                    "Appearance Theme",
                    "Switch between Night Mode, Day Mode, or System",
                    true,
                    p,
                    div().w(px(250.0)).child(modal_select_dropdown(
                        "btn-set-theme",
                        "pop-set-theme",
                        theme_label,
                        vec![
                            ("dark".to_string(), "Night Mode (Dark)".to_string()),
                            ("light".to_string(), "Day Mode (Light)".to_string()),
                            ("system".to_string(), "Match System".to_string()),
                        ],
                        open_dd == Some("set-theme"),
                        false,
                        p,
                        move |_, _, cx| {
                            h_theme_tog.update(cx, |m, cx| {
                                m.open_dropdown = if m.open_dropdown.as_deref() == Some("set-theme")
                                {
                                    None
                                } else {
                                    Some("set-theme".to_string())
                                };
                                cx.notify();
                            });
                        },
                        move |val, win, cx| {
                            let is_dark = apply_latch_theme(&val, Some(win), cx);
                            let draft_scale = h_theme_pick.read(cx).settings_form.draft.ui_scale;
                            apply_ui_scale(draft_scale, win, cx);
                            st_theme_pick.update(cx, |s, cx| {
                                s.resolved_is_dark = is_dark;
                                cx.notify();
                            });
                            h_theme_pick.update(cx, |m, cx| {
                                m.settings_form.draft.theme = val;
                                m.open_dropdown = None;
                                cx.notify();
                            });
                        },
                    )),
                ))
                .child(settings_row(
                    "Font & Text Scale",
                    "Adjust interface text & scaling (85% – 130%)",
                    false,
                    p,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-scale-dec",
                            "−",
                            None,
                            BtnVariant::Secondary,
                            scale <= 85,
                            true,
                            p,
                            move |_, win, cx| {
                                let next = h_scale_dec.update(cx, |m, cx| {
                                    let next = m.settings_form.draft.ui_scale.saturating_sub(5).max(85);
                                    m.settings_form.draft.ui_scale = next;
                                    cx.notify();
                                    next
                                });
                                apply_ui_scale(next, win, cx);
                            },
                        ))
                        .child(
                            div()
                                .min_w(px(46.0))
                                .text_center()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(format!("{scale}%")),
                        )
                        .child(action_btn(
                            "btn-scale-inc",
                            "+",
                            None,
                            BtnVariant::Secondary,
                            scale >= 130,
                            true,
                            p,
                            move |_, win, cx| {
                                let next = h_scale_inc.update(cx, |m, cx| {
                                    let next = (m.settings_form.draft.ui_scale + 5).min(130);
                                    m.settings_form.draft.ui_scale = next;
                                    cx.notify();
                                    next
                                });
                                apply_ui_scale(next, win, cx);
                            },
                        ))
                        .child(action_btn(
                            "btn-scale-reset",
                            "Reset",
                            None,
                            BtnVariant::Ghost,
                            scale == 100,
                            true,
                            p,
                            move |_, win, cx| {
                                h_scale_reset.update(cx, |m, cx| {
                                    m.settings_form.draft.ui_scale = 100;
                                    cx.notify();
                                });
                                apply_ui_scale(100, win, cx);
                            },
                        )),
                )),
        )
}

fn render_tab_instructions(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    p: LatchPalette,
) -> impl IntoElement {
    let relaxed = sf.draft.relaxed_tool_hints;
    let h_rel = host.clone();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(form_label(
                    "App-Level System Instructions (Applies to ALL Instances & Folders)",
                    p,
                ))
                .child(
                    div()
                        .w_full()
                        .h(px(230.0))
                        .rounded(px(8.0))
                        .bg(p.input_bg)
                        .border_1()
                        .border_color(p.border_strong)
                        .overflow_hidden()
                        .child(
                            Textarea::new(&sf.app_instr_input)
                                .appearance(false)
                                .bordered(false)
                                .size_full()
                                .p(px(10.0))
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(p.text),
                        ),
                )
                .child(form_hint(
                    "Injected automatically into every instance's MCP instructions, alongside any per-instance folder instructions and project AGENTS.md files.",
                    p,
                )),
        )
        .child(
            ag_group(p).child(
                div().px(px(14.0)).py(px(12.0)).child(form_checkbox_row(
                    "chk-relaxed-tool-hints",
                    "Relaxed MCP Client Permission Hints — Marks trash-recoverable deletes and local shell tools with softer MCP hints so web AI clients show fewer redundant permission cards (Latch's own safety policy still blocks harmful commands).",
                    relaxed,
                    p,
                    move |_, _, cx| {
                        h_rel.update(cx, |m, cx| {
                            m.settings_form.draft.relaxed_tool_hints =
                                !m.settings_form.draft.relaxed_tool_hints;
                            cx.notify();
                        });
                    },
                )),
            ),
        )
}

fn render_tab_context(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    p: LatchPalette,
) -> impl IntoElement {
    let presets: [(&str, &str); 5] = [
        ("128k", "128000"),
        ("256k", "256000"),
        ("512k", "512000"),
        ("1M", "1000000"),
        ("Off", "0"),
    ];

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(form_label(
                    "Context Token Budget per Chat (0 = disable notices)",
                    p,
                ))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().child(Input::new(&sf.ctx_budget_input).h(px(36.0))))
                        .children(presets.into_iter().map(|(lbl, val)| {
                            let h_p = host.clone();
                            action_btn(
                                SharedString::from(format!("ctx-preset-{lbl}")),
                                lbl,
                                None,
                                BtnVariant::Secondary,
                                false,
                                true,
                                p,
                                move |_, win, cx| {
                                    h_p.update(cx, |m, cx| {
                                        m.settings_form.ctx_budget_input.update(cx, |inp, cx| {
                                            inp.set_value(val, win, cx);
                                        });
                                        cx.notify();
                                    });
                                },
                            )
                        })),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(12.0))
                .child(number_field("Warning Threshold (%)", &sf.ctx_warn_input, p))
                .child(number_field("Urgent Threshold (%)", &sf.ctx_urgent_input, p))
                .child(number_field(
                    "Idle Auto-Reset (min, 0=off)",
                    &sf.ctx_idle_input,
                    p,
                )),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(12.0))
                .child(number_field(
                    "Tokens per Image / Screenshot",
                    &sf.ctx_img_tokens_input,
                    p,
                ))
                .child(number_field(
                    "Max Entries per Folder (list_directory, 0=unlimited)",
                    &sf.list_dir_max_input,
                    p,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(form_label(
                    "Extra PC Skill Directories (one folder path per line)",
                    p,
                ))
                .child(
                    div()
                        .w_full()
                        .h(px(86.0))
                        .rounded(px(8.0))
                        .bg(p.input_bg)
                        .border_1()
                        .border_color(p.border_strong)
                        .overflow_hidden()
                        .child(
                            Textarea::new(&sf.extra_skills_input)
                                .appearance(false)
                                .bordered(false)
                                .size_full()
                                .p(px(8.0))
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(p.text),
                        ),
                ),
        )
}

fn render_tab_general(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    open_dd: Option<&str>,
    p: LatchPalette,
) -> impl IntoElement {
    let d = &sf.draft;
    let tunnel_label = if d.default_tunnel_provider.eq_ignore_ascii_case("tailscale") {
        "Tailscale Funnel (Permanent URL, requires Tailscale)"
    } else {
        "Cloudflare Quick Tunnel (Zero setup, temporary URL)"
    };
    let mode_label = match d.default_approval_mode.as_str() {
        "auto" => "Auto (Ask if not undoable)",
        "review" => "Review (Ask every edit)",
        "turbo" => "Turbo (Auto-approve all)",
        _ => "Default (Ask deletes/risky)",
    };

    let h_tun_tog = host.clone();
    let h_tun_pick = host.clone();
    let st_ts_guide = store.clone();
    let h_ts_browse = host.clone();
    let h_ts_clear = host.clone();
    let h_mode_tog = host.clone();
    let h_mode_pick = host.clone();
    let h_apply_mode = host.clone();
    let h_c1 = host.clone();
    let h_c2 = host.clone();
    let h_c3 = host.clone();
    let h_c4 = host.clone();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(form_label("Default Tunnel Provider", p))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().flex_1().child(modal_select_dropdown(
                                    "btn-set-tunnel-prov",
                                    "pop-set-tunnel-prov",
                                    tunnel_label,
                                    vec![
                                        (
                                            "cloudflare".to_string(),
                                            "Cloudflare Quick Tunnel (Zero setup, temporary URL)"
                                                .to_string(),
                                        ),
                                        (
                                            "tailscale".to_string(),
                                            "Tailscale Funnel (Permanent URL, requires Tailscale)"
                                                .to_string(),
                                        ),
                                    ],
                                    open_dd == Some("set-tunnel"),
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        h_tun_tog.update(cx, |m, cx| {
                                            m.open_dropdown = if m.open_dropdown.as_deref()
                                                == Some("set-tunnel")
                                            {
                                                None
                                            } else {
                                                Some("set-tunnel".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, _, cx| {
                                        h_tun_pick.update(cx, |m, cx| {
                                            m.settings_form.draft.default_tunnel_provider = val;
                                            m.open_dropdown = None;
                                            cx.notify();
                                        });
                                    },
                                )))
                                .child(action_btn(
                                    "btn-set-ts-guide",
                                    "Guide",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        st_ts_guide.update(cx, |s, cx| {
                                            s.open_modal(ActiveModal::TailscaleGuide, cx);
                                        });
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(form_label("Tailscale CLI Path (Optional)", p))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&sf.tailscale_path_input).h(px(36.0))),
                                )
                                .child(action_btn(
                                    "btn-browse-ts-path",
                                    "Browse…",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    false,
                                    p,
                                    move |_, win, cx| {
                                        let h = h_ts_browse.clone();
                                        let win_handle = win.window_handle();
                                        CoreBridge::global(cx).clone().pick_tailscale_exe_async(
                                            cx,
                                            move |picked, cx| {
                                                let Some(path) = picked else {
                                                    return;
                                                };
                                                let _ = win_handle.update(cx, |_, win, cx| {
                                                    h.update(cx, |m, cx| {
                                                        m.settings_form
                                                            .tailscale_path_input
                                                            .update(cx, |inp, cx| {
                                                                inp.set_value(path, win, cx)
                                                            });
                                                        cx.notify();
                                                    });
                                                });
                                            },
                                        );
                                    },
                                ))
                                .child(action_btn(
                                    "btn-clear-ts-path",
                                    "Clear",
                                    None,
                                    BtnVariant::Ghost,
                                    false,
                                    false,
                                    p,
                                    move |_, win, cx| {
                                        h_ts_clear.update(cx, |m, cx| {
                                            m.settings_form
                                                .tailscale_path_input
                                                .update(cx, |inp, cx| inp.set_value("", win, cx));
                                            cx.notify();
                                        });
                                    },
                                )),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(form_label("Default Approval Mode", p))
                .child(modal_select_dropdown(
                    "btn-set-approval-mode",
                    "pop-set-approval-mode",
                    mode_label,
                    vec![
                        (
                            "default".to_string(),
                            "Default (Ask deletes/risky)".to_string(),
                        ),
                        ("auto".to_string(), "Auto (Ask if not undoable)".to_string()),
                        ("review".to_string(), "Review (Ask every edit)".to_string()),
                        ("turbo".to_string(), "Turbo (Auto-approve all)".to_string()),
                    ],
                    open_dd == Some("set-mode"),
                    false,
                    p,
                    move |_, _, cx| {
                        h_mode_tog.update(cx, |m, cx| {
                            m.open_dropdown = if m.open_dropdown.as_deref() == Some("set-mode") {
                                None
                            } else {
                                Some("set-mode".to_string())
                            };
                            cx.notify();
                        });
                    },
                    move |val, _, cx| {
                        h_mode_pick.update(cx, |m, cx| {
                            m.settings_form.draft.default_approval_mode = val;
                            m.open_dropdown = None;
                            cx.notify();
                        });
                    },
                ))
                .child(form_checkbox_row(
                    "chk-apply-mode-existing",
                    "Apply this approval mode to all existing instances",
                    sf.apply_mode_existing,
                    p,
                    move |_, _, cx| {
                        h_apply_mode.update(cx, |m, cx| {
                            m.settings_form.apply_mode_existing =
                                !m.settings_form.apply_mode_existing;
                            cx.notify();
                        });
                    },
                )),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(12.0))
                .child(number_field("Starting Local Port", &sf.base_port_input, p))
                .child(number_field(
                    "Tunnel Health (sec, 0=off)",
                    &sf.health_interval_input,
                    p,
                ))
                .child(number_field(
                    "Auto-Checkpoint (sec, 0=off)",
                    &sf.auto_cp_input,
                    p,
                ))
                .child(number_field(
                    "Max Log Lines",
                    &sf.max_logs_input,
                    p,
                )),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(form_checkbox_row(
                            "chk-auto-resume",
                            "Automatically resume active instances on app launch",
                            d.auto_resume_on_boot,
                            p,
                            move |_, _, cx| {
                                h_c1.update(cx, |m, cx| {
                                    m.settings_form.draft.auto_resume_on_boot =
                                        !m.settings_form.draft.auto_resume_on_boot;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(form_checkbox_row(
                            "chk-notify-regen",
                            "Show popup when Cloudflare link regenerates on startup",
                            d.notify_link_regen,
                            p,
                            move |_, _, cx| {
                                h_c2.update(cx, |m, cx| {
                                    m.settings_form.draft.notify_link_regen =
                                        !m.settings_form.draft.notify_link_regen;
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(form_checkbox_row(
                            "chk-weekly-rotation",
                            "Weekly popup reminder to rotate auth tokens & Tailscale hostname",
                            d.weekly_rotation_reminder,
                            p,
                            move |_, _, cx| {
                                h_c3.update(cx, |m, cx| {
                                    m.settings_form.draft.weekly_rotation_reminder =
                                        !m.settings_form.draft.weekly_rotation_reminder;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(form_checkbox_row(
                            "chk-minimize-tray",
                            "Minimize to System Tray when closing window",
                            d.minimize_to_tray,
                            p,
                            move |_, _, cx| {
                                h_c4.update(cx, |m, cx| {
                                    m.settings_form.draft.minimize_to_tray =
                                        !m.settings_form.draft.minimize_to_tray;
                                    cx.notify();
                                });
                            },
                        )),
                ),
        )
}

fn render_tab_lan(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let d = &sf.draft;
    let lan = &sf.lan_status;
    let has_pwd = lan.has_password || !d.lan_control_password_hash.is_empty();

    let status_line = if lan.running {
        format!(
            "Running on port {} · {} active session(s)",
            lan.port, lan.active_sessions
        )
    } else if d.lan_control_enabled {
        "Enabled (Save Settings to start)".to_string()
    } else {
        "Disabled".to_string()
    };

    let all_urls: Vec<(String, &'static str)> = lan
        .urls
        .iter()
        .map(|u| (u.clone(), "LAN"))
        .chain(lan.tailscale_urls.iter().map(|u| (u.clone(), "Tailscale")))
        .collect();

    let h_en = host.clone();
    let h_pwd = host.clone();
    let st_pwd = store.clone();
    let h_ref = host.clone();
    let h_rev = host.clone();
    let st_rev = store.clone();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            ag_group(p)
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(11.0))
                        .border_b_1()
                        .border_color(p.border)
                        .child(form_checkbox_row(
                            "chk-lan-enabled",
                            "Enable LAN Mobile Control — Serve a password-protected, mobile-friendly dashboard on your home Wi-Fi or private Tailscale IP.",
                            d.lan_control_enabled,
                            p,
                            move |_, _, cx| {
                                h_en.update(cx, |m, cx| {
                                    m.settings_form.draft.lan_control_enabled =
                                        !m.settings_form.draft.lan_control_enabled;
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(settings_row(
                    "LAN Control Port",
                    "Dedicated local port (never exposed via Cloudflare/Tailscale Funnel)",
                    false,
                    p,
                    div()
                        .w(px(120.0))
                        .child(Input::new(&sf.lan_port_input).h(px(36.0))),
                )),
        )
        // Access Password card
        .child(
            ag_group(p)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Access Password"),
                                )
                                .child(form_hint(
                                    "Required before enabling LAN Control. Stored as a salted scrypt hash.",
                                    p,
                                )),
                        )
                        .child(status_pill(
                            if has_pwd { "Configured" } else { "Not Set" },
                            has_pwd,
                            p,
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("New Password (min 4 chars)", p))
                                .child(Input::new(&sf.lan_pwd_input).h(px(36.0)).mask_toggle()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Confirm Password", p))
                                .child(
                                    Input::new(&sf.lan_pwd_confirm_input)
                                        .h(px(36.0))
                                        .mask_toggle(),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(form_hint(
                            "Rate limited: 5 wrong attempts lock out an IP for 10 minutes.",
                            p,
                        ))
                        .child(action_btn(
                            "btn-save-lan-pwd",
                            "Set / Update Password",
                            None,
                            BtnVariant::Secondary,
                            false,
                            true,
                            p,
                            move |_, win, cx| {
                                let (p1, p2) = {
                                    let m = h_pwd.read(cx);
                                    (
                                        m.settings_form.lan_pwd_input.read(cx).value().to_string(),
                                        m.settings_form
                                            .lan_pwd_confirm_input
                                            .read(cx)
                                            .value()
                                            .to_string(),
                                    )
                                };
                                if p1.len() < 4 {
                                    st_pwd.update(cx, |s, cx| {
                                        s.push_toast(
                                            "Password must be at least 4 characters",
                                            ToastKind::Error,
                                            cx,
                                        );
                                    });
                                    return;
                                }
                                if p1 != p2 {
                                    st_pwd.update(cx, |s, cx| {
                                        s.push_toast(
                                            "Passwords do not match",
                                            ToastKind::Error,
                                            cx,
                                        );
                                    });
                                    return;
                                }
                                let st_cb = st_pwd.clone();
                                let h_cb = h_pwd.clone();
                                let win_handle = win.window_handle();
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:set-lan-password",
                                    vec![Value::String(p1)],
                                    cx,
                                    move |outcome, cx| {
                                        if outcome.response.ok {
                                            if let Some(status_val) = outcome
                                                .response
                                                .result
                                                .as_ref()
                                                .and_then(|v| v.get("status"))
                                            {
                                                let parsed = LanStatusView::from_value(status_val);
                                                let _ = win_handle.update(cx, |_, win, cx| {
                                                    h_cb.update(cx, |m, cx| {
                                                        m.settings_form.lan_status = parsed;
                                                        m.settings_form.lan_status.has_password =
                                                            true;
                                                        m.settings_form.lan_pwd_input.update(
                                                            cx,
                                                            |i, cx| i.set_value("", win, cx),
                                                        );
                                                        m.settings_form
                                                            .lan_pwd_confirm_input
                                                            .update(cx, |i, cx| {
                                                                i.set_value("", win, cx)
                                                            });
                                                        cx.notify();
                                                    });
                                                });
                                            }
                                            st_cb.update(cx, |s, cx| {
                                                s.push_toast(
                                                    "LAN access password updated",
                                                    ToastKind::Success,
                                                    cx,
                                                );
                                            });
                                        } else {
                                            let err = outcome
                                                .response
                                                .error
                                                .unwrap_or_else(|| "Failed to set password".into());
                                            st_cb.update(cx, |s, cx| {
                                                s.push_toast(err, ToastKind::Error, cx);
                                            });
                                        }
                                    },
                                );
                            },
                        )),
                ),
        )
        // Mobile Access URLs
        .child(
            ag_group(p)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Mobile Access URLs & Active Sessions"),
                                )
                                .child(form_hint(status_line, p)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(action_btn(
                                    "btn-refresh-lan",
                                    "Refresh",
                                    None,
                                    BtnVariant::Ghost,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        refresh_lan_status(h_ref.clone(), cx);
                                    },
                                ))
                                .child(action_btn(
                                    "btn-revoke-lan",
                                    "Sign Out All Devices",
                                    None,
                                    BtnVariant::DangerOutline,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        let h_cb = h_rev.clone();
                                        let st_cb = st_rev.clone();
                                        CoreBridge::global(cx).clone().invoke(
                                            "latch:revoke-lan-sessions",
                                            vec![],
                                            cx,
                                            move |outcome, cx| {
                                                if let Some(status_val) = outcome
                                                    .response
                                                    .result
                                                    .as_ref()
                                                    .and_then(|v| v.get("status"))
                                                {
                                                    let parsed =
                                                        LanStatusView::from_value(status_val);
                                                    h_cb.update(cx, |m, cx| {
                                                        m.settings_form.lan_status = parsed;
                                                        cx.notify();
                                                    });
                                                }
                                                st_cb.update(cx, |s, cx| {
                                                    s.push_toast(
                                                        "Signed out all mobile devices",
                                                        ToastKind::Info,
                                                        cx,
                                                    );
                                                });
                                            },
                                        );
                                    },
                                )),
                        ),
                )
                .child(if all_urls.is_empty() {
                    div()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.muted)
                        .child("No active LAN URLs. Enable LAN Control and save settings to generate URLs.")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(all_urls.into_iter().enumerate().map(|(idx, (url, kind))| {
                            let url_copy = url.clone();
                            let st_u = store.clone();
                            div()
                                .id(SharedString::from(format!("lan-url-row-{idx}")))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(7.0))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border)
                                .cursor_pointer()
                                .hover(move |s| s.border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        url_copy.clone(),
                                    ));
                                    st_u.update(cx, |s, cx| {
                                        s.push_toast("Copied LAN URL", ToastKind::Success, cx);
                                    });
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(p.accent_soft)
                                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                                .text_color(p.accent)
                                                .child(kind),
                                        )
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                                .text_color(p.text)
                                                .child(url),
                                        ),
                                )
                                .child(
                                    Icon::new(IconName::Copy)
                                        .size(icon_size_for_font(12.0))
                                        .text_color(p.muted),
                                )
                        }))
                        .into_any_element()
                }),
        )
}

fn render_tab_browser(
    sf: &SettingsFormState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    open_dd: Option<&str>,
    p: LatchPalette,
) -> impl IntoElement {
    let d = &sf.draft;
    let res_label = match d.screenshot_resolution.as_str() {
        "1080p" => "1920×1080 (1080p) — High Detail",
        "480p" => "480p (854×480) — Fast / Low Token Usage",
        _ => "720p (1280×720) — Balanced Default",
    };
    let sound_presets = vec![
        ("marimba".to_string(), "Marimba (Warm Wood)".to_string()),
        ("cadence".to_string(), "Cadence (Soft Chord)".to_string()),
        ("kalimba".to_string(), "Kalimba (Thumb Pluck)".to_string()),
        ("ripple".to_string(), "Ripple (Deep Drop)".to_string()),
        ("bowl".to_string(), "Bowl (Warm Hum)".to_string()),
    ];
    let preset_label = |k: &str| match k {
        "cadence" => "Cadence (Soft Chord)",
        "kalimba" => "Kalimba (Thumb Pluck)",
        "ripple" => "Ripple (Deep Drop)",
        "bowl" => "Bowl (Warm Hum)",
        _ => "Marimba (Warm Wood)",
    };
    let vol = d.desktop_notification_volume.clamp(10, 100);
    let ext_path = if sf.chrome_ext_path.is_empty() {
        "~/.latch/chrome-extension".to_string()
    } else {
        sf.chrome_ext_path.clone()
    };

    let h_res_tog = host.clone();
    let h_res_pick = host.clone();
    let h_b1 = host.clone();
    let h_b2 = host.clone();
    let h_n1 = host.clone();
    let h_n2 = host.clone();
    let h_n3 = host.clone();
    let h_p1_tog = host.clone();
    let h_p1_pick = host.clone();
    let h_p2_tog = host.clone();
    let h_p2_pick = host.clone();
    let h_vol_dec = host.clone();
    let h_vol_inc = host.clone();

    let test_preset = d.desktop_notification_preset.clone();
    let test_done_preset = d.desktop_notification_done_preset.clone();
    let test_sound = d.desktop_notification_sound;

    let ext_copy = ext_path.clone();
    let ext_open = ext_path.clone();
    let st_ext_copy = store.clone();
    let st_ext_guide = store.clone();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(form_label("Headless Browser Screenshot Resolution", p))
                .child(modal_select_dropdown(
                    "btn-set-ss-res",
                    "pop-set-ss-res",
                    res_label,
                    vec![
                        (
                            "720p".to_string(),
                            "720p (1280×720) — Balanced Default".to_string(),
                        ),
                        (
                            "1080p".to_string(),
                            "1920×1080 (1080p) — High Detail".to_string(),
                        ),
                        (
                            "480p".to_string(),
                            "480p (854×480) — Fast / Low Token Usage".to_string(),
                        ),
                    ],
                    open_dd == Some("set-res"),
                    false,
                    p,
                    move |_, _, cx| {
                        h_res_tog.update(cx, |m, cx| {
                            m.open_dropdown = if m.open_dropdown.as_deref() == Some("set-res") {
                                None
                            } else {
                                Some("set-res".to_string())
                            };
                            cx.notify();
                        });
                    },
                    move |val, _, cx| {
                        h_res_pick.update(cx, |m, cx| {
                            m.settings_form.draft.screenshot_resolution = val;
                            m.open_dropdown = None;
                            cx.notify();
                        });
                    },
                ))
                .child(form_checkbox_row(
                    "chk-enable-browser",
                    "Enable Headless Browser & Screenshot Tools (Edge / Chrome)",
                    d.enable_browser_tool,
                    p,
                    move |_, _, cx| {
                        h_b1.update(cx, |m, cx| {
                            m.settings_form.draft.enable_browser_tool =
                                !m.settings_form.draft.enable_browser_tool;
                            cx.notify();
                        });
                    },
                ))
                .child(form_checkbox_row(
                    "chk-allow-ext-urls",
                    "Allow Browser to visit external URLs (outside localhost)",
                    d.browser_allow_external_urls,
                    p,
                    move |_, _, cx| {
                        h_b2.update(cx, |m, cx| {
                            m.settings_form.draft.browser_allow_external_urls =
                                !m.settings_form.draft.browser_allow_external_urls;
                            cx.notify();
                        });
                    },
                )),
        )
        // Desktop Toast & Sound Alerts card
        .child(
            ag_group(p)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Desktop Toast & Sound Alerts (Latch Overlay)"),
                                )
                                .child(form_hint(
                                    "Always-on-top desktop toast rendered directly by Latch for internal approvals and the Chrome/Edge Chat Notifier.",
                                    p,
                                )),
                        )
                        .child(status_pill("Ready", true, p)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(form_checkbox_row(
                            "chk-notif-enabled",
                            "Enable Latch always-on-top desktop toasts",
                            d.desktop_notifications_enabled,
                            p,
                            move |_, _, cx| {
                                h_n1.update(cx, |m, cx| {
                                    m.settings_form.draft.desktop_notifications_enabled =
                                        !m.settings_form.draft.desktop_notifications_enabled;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(form_checkbox_row(
                            "chk-notif-internal",
                            "Notify on internal Latch approvals (deletes, risky commands, reviews)",
                            d.notify_internal_approvals,
                            p,
                            move |_, _, cx| {
                                h_n2.update(cx, |m, cx| {
                                    m.settings_form.draft.notify_internal_approvals =
                                        !m.settings_form.draft.notify_internal_approvals;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(form_checkbox_row(
                            "chk-notif-sound",
                            "Play sound alert with desktop toasts",
                            d.desktop_notification_sound,
                            p,
                            move |_, _, cx| {
                                h_n3.update(cx, |m, cx| {
                                    m.settings_form.draft.desktop_notification_sound =
                                        !m.settings_form.draft.desktop_notification_sound;
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Approval Sound", p))
                                .child(modal_select_dropdown(
                                    "btn-set-sound-ap",
                                    "pop-set-sound-ap",
                                    preset_label(&d.desktop_notification_preset),
                                    sound_presets.clone(),
                                    open_dd == Some("set-sound-ap"),
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        h_p1_tog.update(cx, |m, cx| {
                                            m.open_dropdown = if m.open_dropdown.as_deref()
                                                == Some("set-sound-ap")
                                            {
                                                None
                                            } else {
                                                Some("set-sound-ap".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, _, cx| {
                                        h_p1_pick.update(cx, |m, cx| {
                                            m.settings_form.draft.desktop_notification_preset = val;
                                            m.open_dropdown = None;
                                            cx.notify();
                                        });
                                    },
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Response Finished Sound", p))
                                .child(modal_select_dropdown(
                                    "btn-set-sound-done",
                                    "pop-set-sound-done",
                                    preset_label(&d.desktop_notification_done_preset),
                                    sound_presets,
                                    open_dd == Some("set-sound-done"),
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        h_p2_tog.update(cx, |m, cx| {
                                            m.open_dropdown = if m.open_dropdown.as_deref()
                                                == Some("set-sound-done")
                                            {
                                                None
                                            } else {
                                                Some("set-sound-done".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, _, cx| {
                                        h_p2_pick.update(cx, |m, cx| {
                                            m.settings_form
                                                .draft
                                                .desktop_notification_done_preset = val;
                                            m.open_dropdown = None;
                                            cx.notify();
                                        });
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(form_label("Alert Volume", p))
                                .child(action_btn(
                                    "btn-vol-dec",
                                    "−",
                                    None,
                                    BtnVariant::Secondary,
                                    vol <= 10,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        h_vol_dec.update(cx, |m, cx| {
                                            m.settings_form.draft.desktop_notification_volume = m
                                                .settings_form
                                                .draft
                                                .desktop_notification_volume
                                                .saturating_sub(5)
                                                .max(10);
                                            cx.notify();
                                        });
                                    },
                                ))
                                .child(
                                    div()
                                        .min_w(px(40.0))
                                        .text_center()
                                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(format!("{vol}%")),
                                )
                                .child(action_btn(
                                    "btn-vol-inc",
                                    "+",
                                    None,
                                    BtnVariant::Secondary,
                                    vol >= 100,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        h_vol_inc.update(cx, |m, cx| {
                                            m.settings_form.draft.desktop_notification_volume = (m
                                                .settings_form
                                                .draft
                                                .desktop_notification_volume
                                                + 5)
                                            .min(100);
                                            cx.notify();
                                        });
                                    },
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(action_btn(
                                    "btn-test-ap-toast",
                                    "Test Approval",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:test-desktop-toast",
                                            vec![json!({
                                                "kind": "approval",
                                                "playSound": test_sound,
                                                "soundPreset": test_preset,
                                                "volume": vol
                                            })],
                                            Some("Sent test approval toast".to_string()),
                                            cx,
                                        );
                                    },
                                ))
                                .child(action_btn(
                                    "btn-test-done-toast",
                                    "Test Finished",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:test-desktop-toast",
                                            vec![json!({
                                                "kind": "done",
                                                "playSound": test_sound,
                                                "soundPreset": test_done_preset,
                                                "volume": vol
                                            })],
                                            Some("Sent test finished toast".to_string()),
                                            cx,
                                        );
                                    },
                                )),
                        ),
                ),
        )
        // AI Chat Approval Notifier (Chrome / Edge Extension)
        .child(
            ag_group(p)
                .p(px(14.0))
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("AI Chat Approval Notifier (Chrome / Edge Extension)"),
                                )
                                .child(form_hint(
                                    "Read-only browser extension that sends alerts straight to Latch when Gemini, Claude, or ChatGPT waits for approval or finishes.",
                                    p,
                                )),
                        )
                        .child(status_pill("Ready", true, p)),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(p.surface_2)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(form_hint("Auto-Synced Extension Folder", p))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.text)
                                        .child(ext_path),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(action_btn(
                                    "btn-copy-ext-path",
                                    "Copy Path",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            ext_copy.clone(),
                                        ));
                                        st_ext_copy.update(cx, |s, cx| {
                                            s.push_toast(
                                                "Copied extension folder path",
                                                ToastKind::Success,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                                .child(action_btn(
                                    "btn-open-ext-folder",
                                    "Open Folder",
                                    None,
                                    BtnVariant::Ghost,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:open-folder",
                                            vec![Value::String(ext_open.clone())],
                                            None,
                                            cx,
                                        );
                                    },
                                ))
                                .child(action_btn(
                                    "btn-open-ext-setup",
                                    "Setup Extension…",
                                    None,
                                    BtnVariant::Primary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        st_ext_guide.update(cx, |s, cx| {
                                            s.open_modal(ActiveModal::ChromeExtGuide, cx);
                                        });
                                    },
                                )),
                        ),
                ),
        )
}

fn settings_row(
    title: &'static str,
    subtitle: &'static str,
    border_bottom: bool,
    p: LatchPalette,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .when(border_bottom, |this| this.border_b_1().border_color(p.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(title),
                )
                .child(div().text_size(gpui_kit::Rems(11.5 / 16.0)).text_color(p.muted).child(subtitle)),
        )
        .child(control)
}

fn number_field(
    label: &'static str,
    state: &Entity<InputState>,
    p: LatchPalette,
) -> impl IntoElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(form_label(label, p))
        .child(Input::new(state).h(px(36.0)))
}

fn status_pill(label: &'static str, active: bool, p: LatchPalette) -> impl IntoElement {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(if active { p.green_soft } else { p.surface_2 })
        .border_1()
        .border_color(if active { p.green_border } else { p.border })
        .text_size(gpui_kit::Rems(11.0 / 16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active { p.green } else { p.muted })
        .child(label)
}
