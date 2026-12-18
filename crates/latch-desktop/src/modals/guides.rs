use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClipboardItem, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Size, Styled,
};
use serde_json::{json, Value};

use crate::bridge::CoreBridge;
use crate::modals::ui::{ag_group, modal_card_frame_viewport, modal_footer_bar, modal_header_bar};
use crate::modals::ModalHost;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

#[derive(Debug, Clone, Default)]
pub struct TailscaleGuideState {
    pub checking: bool,
    pub rotating: bool,
    pub status_text: String,
    pub is_ok: bool,
}

#[derive(Debug, Clone)]
pub struct DetectedBrowser {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct ChromeExtGuideState {
    pub syncing: bool,
    pub status_text: String,
    pub target_dir: String,
    pub browsers: Vec<DetectedBrowser>,
}

pub fn check_tailscale_status(host: Entity<ModalHost>, cx: &mut App) {
    host.update(cx, |m, cx| {
        m.ts_guide.checking = true;
        m.ts_guide.status_text = "Checking local Tailscale CLI & Funnel status…".to_string();
        cx.notify();
    });
    fetch_tailscale_status(host, cx);
}

/// Async-only Tailscale status check safe to invoke from `ModalHost::hydrate_for_modal`
/// (does not synchronously re-borrow `host`).
pub fn fetch_tailscale_status(host: Entity<ModalHost>, cx: &mut App) {
    CoreBridge::global(cx)
        .clone()
        .invoke("latch:check-tailscale", vec![], cx, move |outcome, cx| {
            let (ok, text) = if let Some(v) = outcome.response.result {
                let installed = v
                    .get("installed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let logged_in = v
                    .get("loggedIn")
                    .or_else(|| v.get("running"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let dns = v
                    .get("dnsName")
                    .or_else(|| v.get("hostname"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let err = v.get("error").and_then(Value::as_str).unwrap_or("");
                if installed && logged_in {
                    let host_part = if dns.is_empty() {
                        String::new()
                    } else {
                        format!(" ({dns})")
                    };
                    (true, format!("Connected & ready{host_part}"))
                } else if !err.is_empty() {
                    (false, err.to_string())
                } else if !installed {
                    (
                        false,
                        "Tailscale CLI not found. Install Tailscale or click Browse Path…".into(),
                    )
                } else {
                    (
                        false,
                        "Tailscale is installed but not signed in / running.".into(),
                    )
                }
            } else {
                (
                    false,
                    outcome
                        .response
                        .error
                        .unwrap_or_else(|| "Failed to inspect Tailscale".into()),
                )
            };
            host.update(cx, |m, cx| {
                m.ts_guide.checking = false;
                m.ts_guide.is_ok = ok;
                m.ts_guide.status_text = text;
                cx.notify();
            });
        });
}

pub fn sync_chrome_ext_guide(host: Entity<ModalHost>, cx: &mut App) {
    host.update(cx, |m, cx| {
        m.chrome_guide.syncing = true;
        cx.notify();
    });
    fetch_chrome_ext_guide(host, cx);
}

/// Async-only Chrome extension sync safe to invoke from `ModalHost::hydrate_for_modal`.
pub fn fetch_chrome_ext_guide(host: Entity<ModalHost>, cx: &mut App) {
    CoreBridge::global(cx).clone().invoke(
        "latch:sync-chrome-extension",
        vec![],
        cx,
        move |outcome, cx| {
            let mut dir = "~/.latch/chrome-extension".to_string();
            let mut status = "Extension files synced and ready.".to_string();
            let mut browsers = Vec::new();
            if let Some(v) = outcome.response.result {
                if let Some(d) = v
                    .get("targetDir")
                    .or_else(|| v.get("dir"))
                    .and_then(Value::as_str)
                {
                    dir = d.to_string();
                }
                if let Some(ver) = v.get("version").and_then(Value::as_str) {
                    status = format!("Synced v{ver} — ready to load unpacked.");
                }
                if let Some(arr) = v.get("browsers").and_then(Value::as_array) {
                    for b in arr {
                        let id = b
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = b
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("Browser")
                            .to_string();
                        if !id.is_empty() {
                            browsers.push(DetectedBrowser { id, name });
                        }
                    }
                }
            }
            if browsers.is_empty() {
                browsers.push(DetectedBrowser {
                    id: "chrome".to_string(),
                    name: "Google Chrome".to_string(),
                });
                browsers.push(DetectedBrowser {
                    id: "edge".to_string(),
                    name: "Microsoft Edge".to_string(),
                });
            }
            host.update(cx, |m, cx| {
                m.chrome_guide.syncing = false;
                m.chrome_guide.target_dir = dir;
                m.chrome_guide.status_text = status;
                m.chrome_guide.browsers = browsers;
                cx.notify();
            });
        },
    );
}

pub fn render_tailscale_guide_modal(
    ts: &TailscaleGuideState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
) -> impl IntoElement {
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 165.0).max(280.0);
    let status_text = if ts.status_text.is_empty() {
        "Click Check Status to inspect local Tailscale setup.".to_string()
    } else {
        ts.status_text.clone()
    };
    let is_ok = ts.is_ok;
    let checking = ts.checking;
    let rotating = ts.rotating;

    let st_x = store.clone();
    let st_close = store.clone();
    let h_rot = host.clone();
    let st_rot = store.clone();
    let h_browse = host.clone();
    let st_browse = store.clone();
    let h_check = host.clone();

    modal_card_frame_viewport(740.0, viewport, p)
        .child(modal_header_bar(
            "Tailscale Funnel Setup Guide",
            None,
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .id("ts-guide-scroll")
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(9.0))
                        .bg(p.bg)
                        .border_1()
                        .border_color(if is_ok { p.green_border } else { p.border })
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.0))
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(if is_ok { p.green } else { p.text_2 })
                                .child(format!("Status: {status_text}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(action_btn(
                                    "btn-guide-rotate-ts",
                                    if rotating {
                                        "Rotating…"
                                    } else {
                                        "Rotate Hostname"
                                    },
                                    None,
                                    BtnVariant::Secondary,
                                    rotating,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        h_rot.update(cx, |m, cx| {
                                            m.ts_guide.rotating = true;
                                            cx.notify();
                                        });
                                        let h_cb = h_rot.clone();
                                        let st_cb = st_rot.clone();
                                        CoreBridge::global(cx).clone().invoke(
                                            "latch:rotate-tailscale-hostname",
                                            vec![Value::String(String::new())],
                                            cx,
                                            move |outcome, cx| {
                                                h_cb.update(cx, |m, cx| {
                                                    m.ts_guide.rotating = false;
                                                    cx.notify();
                                                });
                                                st_cb.update(cx, |s, cx| {
                                                    if outcome.response.ok {
                                                        s.push_toast(
                                                            "Tailscale hostname rotated",
                                                            ToastKind::Success,
                                                            cx,
                                                        );
                                                    } else {
                                                        let err = outcome
                                                            .response
                                                            .error
                                                            .unwrap_or_else(|| {
                                                                "Rotate failed".into()
                                                            });
                                                        s.push_toast(err, ToastKind::Error, cx);
                                                    }
                                                });
                                                check_tailscale_status(h_cb, cx);
                                            },
                                        );
                                    },
                                ))
                                .child(action_btn(
                                    "btn-guide-browse-ts",
                                    "Browse Path…",
                                    None,
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        let h_cb = h_browse.clone();
                                        let st_cb = st_browse.clone();
                                        CoreBridge::global(cx).clone().pick_tailscale_exe_async(
                                            cx,
                                            move |picked, cx| {
                                                let Some(path) = picked else {
                                                    return;
                                                };
                                                CoreBridge::global(cx).clone().invoke(
                                                    "latch:update-settings",
                                                    vec![json!({ "patch": { "tailscalePath": path } })],
                                                    cx,
                                                    move |outcome, cx| {
                                                        if let Some(res) = outcome.response.result {
                                                            st_cb.update(cx, |s, cx| {
                                                                s.apply_settings_patch(&res, cx);
                                                                s.push_toast(
                                                                    "Saved Tailscale CLI path",
                                                                    ToastKind::Success,
                                                                    cx,
                                                                );
                                                            });
                                                        }
                                                        check_tailscale_status(h_cb, cx);
                                                    },
                                                );
                                            },
                                        );
                                    },
                                ))
                                .child(action_btn(
                                    "btn-guide-check-ts",
                                    if checking { "Checking…" } else { "Check Status" },
                                    Some(IconName::RotateCw),
                                    BtnVariant::Secondary,
                                    checking,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        check_tailscale_status(h_check.clone(), cx);
                                    },
                                )),
                        ),
                )
                .child(guide_step(
                    "1. Install Tailscale & Sign In",
                    "Install Tailscale and sign in via the system tray icon.",
                    Some((
                        "btn-open-ts-dl",
                        "Download Tailscale",
                        "https://tailscale.com/download",
                    )),
                    p,
                ))
                .child(guide_step(
                    "2. Enable MagicDNS & HTTPS Certificates",
                    "In your Tailscale Admin Console under DNS, turn on MagicDNS and click Enable HTTPS.",
                    Some((
                        "btn-open-ts-dns",
                        "Open DNS Settings",
                        "https://login.tailscale.com/admin/dns",
                    )),
                    p,
                ))
                .child(guide_step(
                    "3. Switch Tunnel Provider to Tailscale Funnel",
                    "Select Tailscale Funnel in an instance's Configure panel (or set it as default in Settings). Your MCP URL becomes permanent.",
                    None,
                    p,
                ))
                .child(guide_step(
                    "4. Multi-Instance Port Limit & Windows Permissions",
                    "Tailscale Funnel supports up to 3 concurrent instances per machine (ports 443, 8443, 10000). If Windows denies Funnel permissions, run once in an Admin terminal: tailscale set --operator=%USERNAME%",
                    None,
                    p,
                )),
        )
        .child(modal_footer_bar(p).child(action_btn(
            "btn-close-ts-guide",
            "Close",
            None,
            BtnVariant::Primary,
            false,
            false,
            p,
            move |_, _, cx| {
                st_close.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        )))
}

pub fn render_chrome_ext_guide_modal(
    cg: &ChromeExtGuideState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
) -> impl IntoElement {
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 165.0).max(280.0);
    let status = if cg.status_text.is_empty() {
        "Checking synced extension files…".to_string()
    } else {
        cg.status_text.clone()
    };
    let dir = if cg.target_dir.is_empty() {
        "~/.latch/chrome-extension".to_string()
    } else {
        cg.target_dir.clone()
    };
    let syncing = cg.syncing;
    let browsers = cg.browsers.clone();

    let st_x = store.clone();
    let st_done = store.clone();
    let h_sync = host.clone();
    let dir_copy = dir.clone();
    let st_copy = store.clone();
    let dir_open = dir.clone();

    modal_card_frame_viewport(760.0, viewport, p)
        .child(modal_header_bar(
            "Setup AI Chat Approval Notifier Extension",
            None,
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .id("chrome-guide-scroll")
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(9.0))
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.0))
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(p.text_2)
                                .child(format!("Status: {status}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(action_btn(
                                    "btn-guide-sync-ext",
                                    if syncing { "Syncing…" } else { "Sync Files" },
                                    Some(IconName::RotateCw),
                                    BtnVariant::Secondary,
                                    syncing,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        sync_chrome_ext_guide(h_sync.clone(), cx);
                                    },
                                ))
                                .child(action_btn(
                                    "btn-guide-copy-ext",
                                    "Copy Path",
                                    Some(IconName::Copy),
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            dir_copy.clone(),
                                        ));
                                        st_copy.update(cx, |s, cx| {
                                            s.push_toast(
                                                "Copied extension folder path",
                                                ToastKind::Success,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                                .child(action_btn(
                                    "btn-guide-open-ext",
                                    "Open Folder",
                                    Some(IconName::FolderOpen),
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:open-folder",
                                            vec![Value::String(dir_open.clone())],
                                            None,
                                            cx,
                                        );
                                    },
                                )),
                        ),
                )
                .child(
                    ag_group(p)
                        .p(px(12.0))
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Quick Launch Browser Extensions Page"),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child("Clicking a button below automatically copies the extension folder path to your clipboard and opens your browser's Extensions page."),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.0))
                                .children(browsers.into_iter().enumerate().map(|(i, b)| {
                                    let bid = b.id.clone();
                                    let bname = b.name.clone();
                                    let d_copy = dir.clone();
                                    let st_b = store.clone();
                                    action_btn(
                                        SharedString::from(format!("btn-open-browser-ext-{i}")),
                                        format!("Open {} Extensions", b.name),
                                        Some(IconName::ExternalLink),
                                        BtnVariant::Secondary,
                                        false,
                                        true,
                                        p,
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                d_copy.clone(),
                                            ));
                                            CoreBridge::global(cx).clone().invoke_toast(
                                                "latch:open-browser-extensions",
                                                vec![Value::String(bid.clone())],
                                                Some(format!(
                                                    "Copied path & launched {bname} Extensions"
                                                )),
                                                cx,
                                            );
                                            let _ = &st_b;
                                        },
                                    )
                                })),
                        ),
                )
                .child(guide_step(
                    "1. Open Your Browser's Extensions Page",
                    &format!("Click one of the browser buttons above, or open chrome://extensions (or edge://extensions). Folder: {dir}"),
                    None,
                    p,
                ))
                .child(guide_step(
                    "2. Turn On Developer Mode",
                    "Toggle Developer mode ON in the top-right corner (or left sidebar in Edge) to reveal the unpacked extension button.",
                    None,
                    p,
                ))
                .child(guide_step(
                    "3. Click \"Load unpacked\" & Paste Path",
                    "Click Load unpacked, press Ctrl+V in the folder dialog address bar, press Enter, and click Select Folder.",
                    None,
                    p,
                ))
                .child(guide_step(
                    "4. Automatic Updates & Safety",
                    "Latch keeps this folder up to date automatically. The extension is strictly read-only: it watches Gemini, Claude, and ChatGPT for approval prompts or finished turns without modifying the page.",
                    None,
                    p,
                )),
        )
        .child(modal_footer_bar(p).child(action_btn(
            "btn-close-chrome-ext-guide",
            "Done",
            None,
            BtnVariant::Primary,
            false,
            false,
            p,
            move |_, _, cx| {
                st_done.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        )))
}

fn guide_step(
    title: &'static str,
    body: &str,
    external_btn: Option<(&'static str, &'static str, &'static str)>,
    p: LatchPalette,
) -> impl IntoElement {
    div()
        .w_full()
        .p(px(12.0))
        .rounded(px(9.0))
        .bg(p.bg)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(title),
                )
                .when_some(external_btn, |this, (id, lbl, url)| {
                    this.child(action_btn(
                        id,
                        lbl,
                        Some(IconName::ExternalLink),
                        BtnVariant::Ghost,
                        false,
                        true,
                        p,
                        move |_, _, cx| {
                            CoreBridge::global(cx).clone().invoke_toast(
                                "latch:open-external",
                                vec![Value::String(url.to_string())],
                                None,
                                cx,
                            );
                        },
                    ))
                }),
        )
        .child(
            div()
                .text_size(gpui_kit::Rems(12.0 / 16.0))
                .text_color(p.muted)
                .child(body.to_string()),
        )
}
