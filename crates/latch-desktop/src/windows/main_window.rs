use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    actions, div, ease_out_quint, prelude::FluentBuilder as _, px, Animation, AnimationExt as _,
    App, AppContext, Context, CursorStyle, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
};

use crate::bridge::CoreBridge;
use crate::modals::ModalHost;
use crate::state::persistence::{
    DEFAULT_LEFT_WIDTH, DEFAULT_RIGHT_WIDTH, MAX_LEFT_WIDTH, MAX_RIGHT_WIDTH, MIN_LEFT_WIDTH,
    MIN_RIGHT_WIDTH,
};
use crate::state::{ActiveModal, AppStore, WorkspaceTab};
use crate::theme::{apply_latch_theme, apply_ui_scale, LatchPalette};
use crate::views::archive_view::render_archive_view;
use crate::views::conn_bar::{render_approval_banner, render_conn_bar, render_tunnel_banner};
use crate::views::empty_state::render_empty_state;
use crate::views::helpers::{count_pill, icon_size_for_font};
use crate::views::in_app_toasts::{
    render_folder_context_menu, render_in_app_toasts, render_instance_context_menu,
};
use crate::views::right_preview::render_right_preview;
use crate::views::sidebar::render_sidebar;
use crate::views::tab_commands::render_commands_tab;
use crate::views::tab_conversations::render_conversations_tab;
use crate::views::tab_intel::render_intel_tab;
use crate::views::tab_logs::render_logs_tab;
use crate::views::titlebar::render_titlebar;
use crate::views::workspace_header::render_workspace_header;

actions!(
    latch_main,
    [
        ToggleLeftSidebar,
        ToggleRightSidebar,
        CloseOverlay,
        SaveContextEditor
    ]
);

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-b", ToggleLeftSidebar, None),
        KeyBinding::new("cmd-b", ToggleLeftSidebar, None),
        KeyBinding::new("ctrl-\\", ToggleRightSidebar, None),
        KeyBinding::new("cmd-\\", ToggleRightSidebar, None),
        KeyBinding::new("ctrl-s", SaveContextEditor, None),
        KeyBinding::new("cmd-s", SaveContextEditor, None),
        KeyBinding::new("escape", CloseOverlay, None),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveResizer {
    Left,
    Right,
}

/// Root 3-pane native GPUI application window:
/// - Custom 38px Codex frameless TitleBar
/// - Resizable Left Sidebar (`210..=440px`, default `252px`)
/// - Center Workspace (`flex_1`)
/// - Resizable Right Docked Preview Panel (`300..=760px`, default `390px`)
pub struct MainWindowView {
    store: Entity<AppStore>,
    focus_handle: FocusHandle,
    conv_search_input: Entity<InputState>,
    archive_search_input: Entity<InputState>,
    context_editor_input: Entity<TextareaState>,
    modal_host: Entity<ModalHost>,
    logs_scroll_handle: ScrollHandle,
    last_logs_version: u64,
    last_synced_editor_rev: u64,
    active_resizer: Option<ActiveResizer>,
    drag_start_x: f32,
    drag_start_width: f32,
}

impl MainWindowView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        // Live conversation search input
        let conv_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter conversations or IDs...")
                .clean_on_escape()
        });
        let store_search = store.clone();
        cx.subscribe(&conv_search_input, move |_, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                store_search.update(cx, |s, cx| s.set_conv_search(text, cx));
            }
        })
        .detach();

        // Live archive search input
        let archive_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search title, ID, or folder...")
                .clean_on_escape()
        });
        let store_arch_search = store.clone();
        cx.subscribe(
            &archive_search_input,
            move |_, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    store_arch_search.update(cx, |s, cx| s.set_archive_search(text, cx));
                }
            },
        )
        .detach();

        // Inline context Markdown editor textarea
        let context_editor_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write or edit living conversation context Markdown...")
        });
        let store_editor = store.clone();
        cx.subscribe(
            &context_editor_input,
            move |_, editor, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let text = editor.read(cx).value().to_string();
                    store_editor.update(cx, |s, cx| s.update_context_draft(text, cx));
                }
            },
        )
        .detach();

        // Automatically follow OS Dark/Light appearance changes when theme == "system".
        let store_app = store.clone();
        cx.observe_window_appearance(window, move |_, window, cx| {
            let (theme_setting, cur_scale) = {
                let s = store_app.read(cx);
                (s.settings.theme.clone(), s.settings.ui_scale)
            };
            if theme_setting.eq_ignore_ascii_case("system") {
                let is_dark = apply_latch_theme(&theme_setting, Some(window), cx);
                apply_ui_scale(cur_scale, window, cx);
                store_app.update(cx, |s, cx| {
                    s.resolved_is_dark = is_dark;
                    cx.notify();
                });
            }
        })
        .detach();

        // Intercept window close button / Alt+F4 to hide to system tray when enabled,
        // or perform a full clean exit otherwise.
        let store_close = store.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let bridge = CoreBridge::global(cx).clone();
            if bridge.is_quitting() {
                return true;
            }
            let minimize_to_tray = store_close.read(cx).settings.minimize_to_tray;
            if minimize_to_tray && bridge.has_tray() {
                #[cfg(target_os = "windows")]
                if let Some(hwnd) = crate::theme::raw_hwnd(window) {
                    crate::win32_overlay::hide_toast_window(hwnd);
                    crate::win32_overlay::trim_process_working_set();
                }
                #[cfg(not(target_os = "windows"))]
                window.minimize_window();
                return false;
            }
            bridge.request_app_quit(cx);
            true
        });

        let focus_handle = cx.focus_handle();
        let initial_scale = store.read(cx).settings.ui_scale;
        apply_ui_scale(initial_scale, window, cx);

        let modal_host = cx.new(|cx| ModalHost::new(store.clone(), window, cx));

        // Kick off initial git + rules/skills intel fetch for the selected instance.
        CoreBridge::global(cx).clone().refresh_intel_for_current(cx);

        Self {
            store,
            focus_handle,
            conv_search_input,
            archive_search_input,
            context_editor_input,
            modal_host,
            logs_scroll_handle: ScrollHandle::new(),
            last_logs_version: 0,
            last_synced_editor_rev: 0,
            active_resizer: None,
            drag_start_x: 0.0,
            drag_start_width: 0.0,
        }
    }

    fn on_toggle_left(&mut self, _: &ToggleLeftSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.toggle_left_sidebar(cx));
    }

    fn on_toggle_right(&mut self, _: &ToggleRightSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.toggle_right_sidebar(cx));
    }

    fn on_save_context_editor(
        &mut self,
        _: &SaveContextEditor,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_editing = self
            .store
            .read(cx)
            .right_preview
            .as_ref()
            .is_some_and(|p| p.editing);
        if is_editing {
            CoreBridge::global(cx).clone().save_active_context_edit(cx);
        }
    }

    fn on_close_overlay(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        // If a modal has an open select dropdown, Esc closes just that dropdown first.
        if self.store.read(cx).active_modal.is_some() {
            let closed_dd = self
                .modal_host
                .update(cx, |m, cx| m.close_open_dropdown(cx));
            if closed_dd {
                return;
            }
        }
        let was_settings = matches!(
            self.store.read(cx).active_modal,
            Some(ActiveModal::Settings { .. })
        );
        let (orig_scale, orig_theme) = {
            let s = self.store.read(cx);
            (s.settings.ui_scale, s.settings.theme.clone())
        };
        let closed_modal = self.store.update(cx, |s, cx| {
            if s.close_popups(cx) {
                return false;
            }
            if s.close_modal(cx) {
                return true;
            }
            s.cancel_context_editing(cx);
            false
        });
        if closed_modal && was_settings {
            let is_dark = apply_latch_theme(&orig_theme, Some(window), cx);
            apply_ui_scale(orig_scale, window, cx);
            self.store.update(cx, |s, cx| {
                s.resolved_is_dark = is_dark;
                cx.notify();
            });
        }
    }

    fn handle_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(resizer) = self.active_resizer else {
            return;
        };
        let cur_x: f32 = ev.position.x.into();
        let delta = cur_x - self.drag_start_x;
        match resizer {
            ActiveResizer::Left => {
                let next = (self.drag_start_width + delta).clamp(MIN_LEFT_WIDTH, MAX_LEFT_WIDTH);
                self.store
                    .update(cx, |s, cx| s.set_left_width(next, false, cx));
            }
            ActiveResizer::Right => {
                let next = (self.drag_start_width - delta).clamp(MIN_RIGHT_WIDTH, MAX_RIGHT_WIDTH);
                self.store
                    .update(cx, |s, cx| s.set_right_width(next, false, cx));
            }
        }
    }

    fn handle_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.active_resizer.take().is_some() {
            self.store.update(cx, |s, _| s.persist_layout());
            cx.notify();
        }
    }

    fn render_tabs_bar(&self, cx: &App) -> impl IntoElement {
        let p = *LatchPalette::global(cx);
        let snap = self.store.read(cx);
        let active_tab = snap.active_tab;
        let (conv_cnt, intel_cnt, cmd_cnt, log_cnt) = if let Some(inst) = snap.selected_instance() {
            let convs = inst.count_conversations_for_folder(&snap.folder_filter);
            let intel = inst.filtered_instructions(&snap.folder_filter).len()
                + snap.intel_cache.rules.len()
                + snap.intel_cache.skills.len();
            let cmds = inst.filtered_commands(&snap.folder_filter).len();
            let logs = inst.logs.len();
            (convs, intel, cmds, logs)
        } else {
            (0, 0, 0, 0)
        };

        let tabs = [
            (
                "tab-btn-conversations",
                WorkspaceTab::Conversations,
                IconName::MessageSquare,
                "Conversations & Context",
                conv_cnt,
            ),
            (
                "tab-btn-intel",
                WorkspaceTab::Intel,
                IconName::Layers,
                "Rules & Skills",
                intel_cnt,
            ),
            (
                "tab-btn-commands",
                WorkspaceTab::Commands,
                IconName::Terminal,
                "Commands",
                cmd_cnt,
            ),
            (
                "tab-btn-logs",
                WorkspaceTab::Logs,
                IconName::FileText,
                "Logs",
                log_cnt,
            ),
        ];

        div()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .border_b_1()
            .border_color(p.border)
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(4.0))
            .children(tabs.into_iter().map(|(id, tab, icon, label, count)| {
                let is_active = active_tab == tab;
                let store_c = self.store.clone();
                div()
                    .id(id)
                    .min_h(px(40.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_2()
                    .border_color(if is_active {
                        p.accent
                    } else {
                        gpui_kit::rgba(0x00000000).into()
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(gpui_kit::Rems(12.5 / 16.0))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_active { p.text } else { p.muted })
                    .hover(move |s| s.text_color(p.text))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        store_c.update(cx, |s, cx| {
                            s.active_tab = tab;
                            s.open_popup = None;
                            if tab == WorkspaceTab::Logs {
                                s.logs_version = s.logs_version.wrapping_add(1);
                            }
                            cx.notify();
                        });
                        if tab == WorkspaceTab::Intel {
                            CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                        }
                    })
                    .child(Icon::new(icon).size(icon_size_for_font(12.5)))
                    .child(label)
                    .child(count_pill(count.to_string(), p))
            }))
    }
}

impl Render for MainWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hydrate inline context editor whenever `start_context_editing` bumps `editor_sync_rev`.
        let pending_sync = {
            let snap = self.store.read(cx);
            snap.right_preview.as_ref().and_then(|rp| {
                if rp.editing && rp.editor_sync_rev != self.last_synced_editor_rev {
                    Some((rp.editor_sync_rev, rp.draft.clone()))
                } else {
                    None
                }
            })
        };
        if let Some((rev, draft)) = pending_sync {
            self.last_synced_editor_rev = rev;
            self.context_editor_input.update(cx, |ed, cx| {
                ed.set_value(draft, window, cx);
                ed.focus(window, cx);
            });
        }

        // Auto-scroll logs console when new logs arrive or filter/tab switches.
        {
            let snap = self.store.read(cx);
            if snap.active_tab == WorkspaceTab::Logs
                && snap.logs_auto_scroll
                && snap.logs_version != self.last_logs_version
            {
                self.last_logs_version = snap.logs_version;
                self.logs_scroll_handle.scroll_to_bottom();
            }
        }

        let p = *LatchPalette::global(cx);
        let snap = self.store.read(cx);
        let left_open = snap.layout.left_open;
        let left_width = snap.layout.left_width;
        let left_anim_rev = snap.left_anim_rev;
        let left_animating = snap.left_animating;
        let right_open = snap.layout.right_open;
        let right_width = snap.layout.right_width;
        let right_anim_rev = snap.right_anim_rev;
        let right_animating = snap.right_animating;
        let show_archive = snap.show_archive_view;
        let active_tab = snap.active_tab;
        let selected_inst = snap.selected_instance().cloned();
        let has_instances = !snap.instances.is_empty();
        let has_modal = snap.active_modal.is_some();
        let is_dragging_left = self.active_resizer == Some(ActiveResizer::Left);
        let is_dragging_right = self.active_resizer == Some(ActiveResizer::Right);

        let store_close = self.store.clone();
        let titlebar = render_titlebar(
            &self.store,
            move |_, window, cx| {
                let bridge = CoreBridge::global(cx).clone();
                let minimize_to_tray = store_close.read(cx).settings.minimize_to_tray;
                if minimize_to_tray && bridge.has_tray() && !bridge.is_quitting() {
                    #[cfg(target_os = "windows")]
                    if let Some(hwnd) = crate::theme::raw_hwnd(window) {
                        crate::win32_overlay::hide_toast_window(hwnd);
                        crate::win32_overlay::trim_process_working_set();
                    }
                    #[cfg(not(target_os = "windows"))]
                    window.minimize_window();
                } else {
                    bridge.request_app_quit(cx);
                }
            },
            cx,
        );

        let left_resizer = div()
            .id("left-resizer")
            .w(px(5.0))
            .h_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(1.0))
                    .h_full()
                    .bg(if is_dragging_left {
                        p.selected_border
                    } else {
                        p.border
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.active_resizer = None;
                        this.store.update(cx, |s, cx| {
                            s.set_left_width(DEFAULT_LEFT_WIDTH, true, cx);
                        });
                        return;
                    }
                    this.active_resizer = Some(ActiveResizer::Left);
                    this.drag_start_x = ev.position.x.into();
                    this.drag_start_width = this.store.read(cx).layout.left_width;
                    cx.notify();
                }),
            );

        let center_body: gpui_kit::AnyElement = if show_archive {
            render_archive_view(&self.store, &self.archive_search_input, cx).into_any_element()
        } else if !has_instances || selected_inst.is_none() {
            render_empty_state(&self.store, cx).into_any_element()
        } else {
            let inst = selected_inst.expect("checked Some");
            let approval_banner = render_approval_banner(&inst, cx);
            let tunnel_banner = render_tunnel_banner(&inst, cx);

            let tab_body: gpui_kit::AnyElement = match active_tab {
                WorkspaceTab::Logs => div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(20.0))
                    .py(px(14.0))
                    .overflow_hidden()
                    .child(render_logs_tab(
                        &inst,
                        &self.store,
                        &self.logs_scroll_handle,
                        cx,
                    ))
                    .into_any_element(),
                _ => {
                    let tab_content: gpui_kit::AnyElement = match active_tab {
                        WorkspaceTab::Conversations => render_conversations_tab(
                            &inst,
                            &self.store,
                            &self.conv_search_input,
                            cx,
                        )
                        .into_any_element(),
                        WorkspaceTab::Intel => {
                            render_intel_tab(&inst, &self.store, cx).into_any_element()
                        }
                        WorkspaceTab::Commands => {
                            render_commands_tab(&inst, &self.store, cx).into_any_element()
                        }
                        WorkspaceTab::Logs => unreachable!(),
                    };
                    div()
                        .id("center-tab-scroll")
                        .flex_1()
                        .min_h_0()
                        .px(px(20.0))
                        .py(px(16.0))
                        .overflow_y_scrollbar()
                        .child(tab_content)
                        .into_any_element()
                }
            };

            div()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(20.0))
                        .pt(px(16.0))
                        .pb(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(render_workspace_header(&inst, &self.store, cx))
                        .when_some(approval_banner, |this, b| this.child(b))
                        .when_some(tunnel_banner, |this, b| this.child(b))
                        .child(render_conn_bar(&inst, &self.store, cx)),
                )
                .child(self.render_tabs_bar(cx))
                .child(tab_body)
                .into_any_element()
        };

        let center_pane = div()
            .flex_1()
            .min_w(px(360.0))
            .h_full()
            .bg(p.bg)
            .overflow_hidden()
            .child(center_body);

        let right_resizer = div()
            .id("right-resizer")
            .w(px(5.0))
            .h_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(1.0))
                    .h_full()
                    .bg(if is_dragging_right {
                        p.selected_border
                    } else {
                        p.border
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.active_resizer = None;
                        this.store.update(cx, |s, cx| {
                            s.set_right_width(DEFAULT_RIGHT_WIDTH, true, cx);
                        });
                        return;
                    }
                    this.active_resizer = Some(ActiveResizer::Right);
                    this.drag_start_x = ev.position.x.into();
                    this.drag_start_width = this.store.read(cx).layout.right_width;
                    cx.notify();
                }),
            );

        let right_pane = render_right_preview(&self.store, &self.context_editor_input, cx);

        let folder_ctx_menu =
            render_folder_context_menu(&self.store, window.viewport_size(), cx);
        let inst_ctx_menu =
            render_instance_context_menu(&self.store, window.viewport_size(), cx);
        let in_app_toasts = render_in_app_toasts(&self.store, cx);
        let store_dismiss_bg = self.store.clone();

        let show_left_pane = left_open || left_animating;
        let show_right_pane = right_open || right_animating;

        let left_section: Option<gpui_kit::AnyElement> = if show_left_pane {
            let content = div()
                .h_full()
                .overflow_hidden()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .child(render_sidebar(&self.store, cx))
                .child(left_resizer);

            if left_animating && !is_dragging_left {
                let target_w = left_width + 5.0;
                let (from_w, to_w, from_op, to_op) = if left_open {
                    (0.0, target_w, 0.0, 1.0)
                } else {
                    (target_w, 0.0, 1.0, 0.0)
                };
                Some(
                    content
                        .with_animation(
                            SharedString::from(format!("left-sb-anim-{left_anim_rev}")),
                            Animation::new(Duration::from_millis(220))
                                .with_easing(ease_out_quint()),
                            move |el, delta| {
                                el.w(px(from_w + (to_w - from_w) * delta))
                                    .opacity(from_op + (to_op - from_op) * delta)
                            },
                        )
                        .into_any_element(),
                )
            } else {
                Some(content.w(px(left_width + 5.0)).into_any_element())
            }
        } else {
            None
        };

        let right_section: Option<gpui_kit::AnyElement> = if show_right_pane {
            let content = div()
                .h_full()
                .overflow_hidden()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .child(right_resizer)
                .child(right_pane);

            if right_animating && !is_dragging_right {
                let target_w = right_width + 5.0;
                let (from_w, to_w, from_op, to_op) = if right_open {
                    (0.0, target_w, 0.0, 1.0)
                } else {
                    (target_w, 0.0, 1.0, 0.0)
                };
                Some(
                    content
                        .with_animation(
                            SharedString::from(format!("right-sb-anim-{right_anim_rev}")),
                            Animation::new(Duration::from_millis(220))
                                .with_easing(ease_out_quint()),
                            move |el, delta| {
                                el.w(px(from_w + (to_w - from_w) * delta))
                                    .opacity(from_op + (to_op - from_op) * delta)
                            },
                        )
                        .into_any_element(),
                )
            } else {
                Some(content.w(px(right_width + 5.0)).into_any_element())
            }
        } else {
            None
        };

        div()
            .id("latch-main-root")
            .relative()
            .key_context("LatchMain")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_toggle_left))
            .on_action(cx.listener(Self::on_toggle_right))
            .on_action(cx.listener(Self::on_save_context_editor))
            .on_action(cx.listener(Self::on_close_overlay))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                store_dismiss_bg.update(cx, |s, cx| {
                    s.close_popups(cx);
                });
            })
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.titlebar_bg)
            .text_color(p.text)
            .child(titlebar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .when_some(left_section, |this, s| this.child(s))
                    .child(center_pane)
                    .when_some(right_section, |this, s| this.child(s)),
            )
            .when_some(folder_ctx_menu, |this, menu| this.child(menu))
            .when_some(inst_ctx_menu, |this, menu| this.child(menu))
            .when(has_modal, |this| this.child(self.modal_host.clone()))
            .when_some(in_app_toasts, |this, t| this.child(t))
    }
}
