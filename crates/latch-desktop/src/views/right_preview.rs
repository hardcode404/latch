use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, rgb, rgba, App, ClipboardItem, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Rgba, SharedString, StatefulInteractiveElement,
    Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{
    build_editable_context_template, build_resume_prompt, folder_label, format_number_commas,
    format_time_short, ConvContextStats, ConvStep, ConversationItem, InstanceView,
};
use crate::state::{
    ActiveModal, AppStore, ConfirmAction, RightPreviewKind, RightPreviewState, RightSubTab,
    ToastKind,
};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, context_meter_chip, folder_tag, icon_size_for_font, op_pill, pin_badge,
    resume_id_badge_static,
    scope_tag, BtnVariant,
};

const DIFF_LINK_PREFIX: &str = "latch-diff://";

pub fn render_right_preview(
    store: &Entity<AppStore>,
    context_editor: &Entity<TextareaState>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let width = snap.layout.right_width;
    let preview = snap.right_preview.clone();
    let brand_title = snap.brand_title().to_string();
    let settings = snap.settings.clone();

    let store_close = store.clone();

    let Some(rp) = preview else {
        return render_empty_right_pane(width, store_close, p).into_any_element();
    };

    // Resolve live instance & conversation if previewing a conversation
    let live_inst: Option<InstanceView> = if !rp.inst_id.is_empty() {
        snap.instance_by_id(&rp.inst_id).cloned()
    } else {
        snap.selected_instance().cloned()
    };
    let live_conv: Option<ConversationItem> = if rp.kind == RightPreviewKind::Conversation {
        live_inst
            .as_ref()
            .and_then(|i| i.conversations.iter().find(|c| c.id == rp.id).cloned())
    } else {
        None
    };

    // Keep Instruction & Rule previews live-synced when edited via their modals.
    let mut rp = rp;
    match rp.kind {
        RightPreviewKind::Instruction => {
            if let Some(item) = live_inst
                .as_ref()
                .and_then(|i| i.custom_instructions.iter().find(|x| x.id == rp.id))
            {
                let scope = if item.folder.is_empty() || item.folder.eq_ignore_ascii_case("all") {
                    "All Folders".to_string()
                } else {
                    folder_label(&item.folder)
                };
                let status = if item.enabled { "Enabled" } else { "Disabled" };
                rp.title = if item.title.is_empty() {
                    "Custom Instruction".to_string()
                } else {
                    item.title.clone()
                };
                rp.folder = item.folder.clone();
                rp.badge_secondary = scope.clone();
                rp.enabled_flag = item.enabled;
                rp.meta_line = if item.enabled {
                    "Active in MCP instructions".to_string()
                } else {
                    "Disabled".to_string()
                };
                rp.markdown = format!(
                    "# {}\n\n- **Scope:** {scope}\n- **Status:** {status}\n\n---\n\n{}",
                    rp.title, item.content
                );
            }
        }
        RightPreviewKind::Rule => {
            if let Some(rule) = snap
                .intel_cache
                .rules
                .iter()
                .find(|r| r.path.eq_ignore_ascii_case(&rp.id))
            {
                rp.title = rule.file_name.clone();
                rp.folder = rule.folder.clone();
                rp.badge_secondary = folder_label(&rule.folder);
                rp.meta_line = rule.path.clone();
                rp.markdown = rule.content.clone();
            }
        }
        _ => {}
    }

    // Header badges, title, metadata
    let (title_text, meta_text, badges_el) = build_header_meta(
        &rp,
        live_inst.as_ref(),
        live_conv.as_ref(),
        &settings,
        store,
        p,
    );

    // Sub-tabs bar (Conversation only)
    let subtabs_el = if rp.kind == RightPreviewKind::Conversation {
        let steps_len = live_conv.as_ref().map(|c| c.steps.len()).unwrap_or(0);
        let plan_len = live_conv.as_ref().map(|c| c.plan.len()).unwrap_or(0);
        let cur_sub = rp.sub_tab;
        let conv_for_changes = live_conv.clone();
        let inst_id_for_changes = rp.inst_id.clone();

        let tabs = [
            (
                "rsub-md",
                RightSubTab::Markdown,
                "Markdown".to_string(),
            ),
            (
                "rsub-changes",
                RightSubTab::Changes,
                format!("File Changes & Diffs ({steps_len})"),
            ),
            (
                "rsub-plan",
                RightSubTab::Plan,
                format!("Plan ({plan_len})"),
            ),
        ];

        Some(
            div()
                .w_full()
                .px(px(14.0))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .gap(px(14.0))
                .flex_shrink_0()
                .children(tabs.into_iter().map(|(id, tab, label)| {
                    let is_active = cur_sub == tab;
                    let store_t = store.clone();
                    let conv_c = conv_for_changes.clone();
                    let iid_c = inst_id_for_changes.clone();
                    div()
                        .id(id)
                        .py(px(8.0))
                        .px(px(2.0))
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
                            store_t.update(cx, |s, cx| {
                                if let Some(p) = s.right_preview.as_mut() {
                                    p.sub_tab = tab;
                                    if tab != RightSubTab::Markdown {
                                        p.editing = false;
                                    }
                                }
                                cx.notify();
                            });
                            if tab == RightSubTab::Changes {
                                if let Some(conv) = conv_c.as_ref() {
                                    if let Some(last) = conv.steps.last() {
                                        let key = format!("{}:{}", conv.id, last.id);
                                        let any_open = {
                                            let st = store_t.read(cx);
                                            conv.steps.iter().any(|st_item| {
                                                st.expanded_diff_steps.contains(&format!(
                                                    "{}:{}",
                                                    conv.id, st_item.id
                                                ))
                                            })
                                        };
                                        if !any_open {
                                            store_t.update(cx, |s, cx| {
                                                s.expanded_diff_steps.insert(key);
                                                cx.notify();
                                            });
                                        }
                                        CoreBridge::global(cx).clone().ensure_step_diff_loaded(
                                            iid_c.clone(),
                                            conv.id.clone(),
                                            last.id.clone(),
                                            cx,
                                        );
                                    }
                                }
                            }
                        })
                        .child(label)
                })),
        )
    } else {
        None
    };

    // Body + Footer
    let is_editing = rp.editing
        && matches!(
            rp.kind,
            RightPreviewKind::Conversation | RightPreviewKind::Checkpoint
        );

    let body_el: gpui_kit::AnyElement = if is_editing {
        render_inline_editor(&rp, context_editor, p).into_any_element()
    } else if rp.kind == RightPreviewKind::Conversation && rp.sub_tab == RightSubTab::Changes {
        render_changes_tab(&rp, live_conv.as_ref(), store, cx).into_any_element()
    } else if rp.kind == RightPreviewKind::Conversation && rp.sub_tab == RightSubTab::Plan {
        render_plan_tab(live_conv.as_ref(), p).into_any_element()
    } else {
        render_markdown_body(&rp, live_conv.as_ref(), p).into_any_element()
    };

    let footer_el = render_right_footer(
        &rp,
        live_inst.as_ref(),
        live_conv.as_ref(),
        &brand_title,
        is_editing,
        store,
        cx,
    );

    div()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .bg(p.right_bg)
        .flex()
        .flex_col()
        .overflow_hidden()
        // Header
        .child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .items_start()
                .justify_between()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(badges_el)
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(14.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(title_text),
                        )
                        .when(!meta_text.is_empty(), |this| {
                            this.child(
                                div()
                                    .truncate()
                                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                                    .text_color(p.muted)
                                    .child(meta_text),
                            )
                        }),
                )
                .child(
                    div()
                        .id("btn-close-right-panel")
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .text_color(p.muted)
                        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_close.update(cx, |s, cx| s.toggle_right_sidebar(cx));
                        })
                        .child(Icon::new(IconName::X).size(icon_size_for_font(13.0))),
                ),
        )
        .when_some(subtabs_el, |this, st| this.child(st))
        .child(body_el)
        .child(footer_el)
        .into_any_element()
}

fn render_empty_right_pane(
    width: f32,
    store_close: Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    div()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .bg(p.right_bg)
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(14.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Preview"),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child("Select a conversation, checkpoint, rule, or skill"),
                        ),
                )
                .child(
                    div()
                        .id("btn-close-right-panel")
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(p.muted)
                        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_close.update(cx, |s, cx| s.toggle_right_sidebar(cx));
                        })
                        .child(Icon::new(IconName::X).size(icon_size_for_font(13.0))),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .gap(px(10.0))
                .text_center()
                .text_color(p.muted)
                .text_size(gpui_kit::Rems(12.5 / 16.0))
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(28.0))
                        .text_color(p.muted),
                )
                .child(
                    "Select any conversation, checkpoint, project rule, or skill to preview formatted Markdown and file diffs here.",
                ),
        )
}

fn build_header_meta(
    rp: &RightPreviewState,
    live_inst: Option<&InstanceView>,
    live_conv: Option<&ConversationItem>,
    settings: &latch_protocol::AppSettings,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> (String, String, gpui_kit::Div) {
    let mut badges = div().flex().items_center().flex_wrap().gap(px(6.0));

    match rp.kind {
        RightPreviewKind::Conversation => {
            let rid = live_conv
                .map(|c| c.resume_ref())
                .unwrap_or_else(|| rp.badge_primary.clone());
            let title = live_conv
                .map(|c| c.display_title().to_string())
                .unwrap_or_else(|| rp.title.clone());
            let f_label = live_conv
                .map(|c| {
                    if c.folder.is_empty() {
                        folder_label(&rp.folder)
                    } else {
                        folder_label(&c.folder)
                    }
                })
                .unwrap_or_else(|| folder_label(&rp.folder));
            let ts = live_conv
                .map(|c| if c.updated_at > 0 { c.updated_at } else { c.created_at })
                .unwrap_or(0);
            let meta = if let Some(c) = live_conv {
                if rid != c.id {
                    format!("{} · {}", c.id, format_time_short(ts))
                } else {
                    format_time_short(ts)
                }
            } else {
                rp.meta_line.clone()
            };

            badges = badges
                .child(resume_id_badge_static(rid, p))
                .child(folder_tag(f_label, p));

            if let (Some(inst), Some(conv)) = (live_inst, live_conv) {
                let stats = ConvContextStats::compute(inst, Some(conv), settings);
                let iid = inst.id.clone();
                let cid = conv.id.clone();
                let t = title.clone();
                let st_c = store.clone();
                if let Some(chip) = context_meter_chip(
                    "btn-right-ctx-reset",
                    stats,
                    p,
                    Some(Box::new(move |_, _, cx| {
                        let st_cb = st_c.clone();
                        let t_cb = t.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:reset-context-meter",
                            vec![json!({ "id": iid, "conversationId": cid })],
                            cx,
                            move |outcome, cx| {
                                if outcome.response.ok {
                                    st_cb.update(cx, |s, cx| {
                                        s.push_toast(
                                            format!("Reset context counter for \"{t_cb}\""),
                                            ToastKind::Info,
                                            cx,
                                        );
                                    });
                                }
                            },
                        );
                    })),
                ) {
                    badges = badges.child(chip);
                }
                if inst.pinned_ids_set().contains(&conv.id) {
                    badges = badges.child(pin_badge("Pinned", p));
                }
            }

            (title, meta, badges)
        }
        RightPreviewKind::Checkpoint => {
            badges = badges
                .child(resume_id_badge_static(rp.badge_primary.clone(), p))
                .when(!rp.badge_secondary.is_empty(), |this| {
                    this.child(folder_tag(rp.badge_secondary.clone(), p))
                });
            (rp.title.clone(), rp.meta_line.clone(), badges)
        }
        RightPreviewKind::Instruction => {
            badges = badges
                .child(scope_tag("Instance Instruction", true, p))
                .when(!rp.badge_secondary.is_empty(), |this| {
                    this.child(folder_tag(rp.badge_secondary.clone(), p))
                });
            (rp.title.clone(), rp.meta_line.clone(), badges)
        }
        RightPreviewKind::Rule => {
            badges = badges
                .child(scope_tag("Project Rule", true, p))
                .when(!rp.badge_secondary.is_empty(), |this| {
                    this.child(folder_tag(rp.badge_secondary.clone(), p))
                });
            (rp.title.clone(), rp.meta_line.clone(), badges)
        }
        RightPreviewKind::Skill => {
            let is_proj = rp.badge_primary.to_ascii_lowercase().contains("project");
            badges = badges.child(scope_tag(rp.badge_primary.clone(), is_proj, p));
            (rp.title.clone(), rp.meta_line.clone(), badges)
        }
        RightPreviewKind::Archive => {
            badges = badges
                .child(scope_tag("Archived Chat", false, p))
                .when(!rp.badge_secondary.is_empty(), |this| {
                    this.child(folder_tag(rp.badge_secondary.clone(), p))
                });
            (rp.title.clone(), rp.meta_line.clone(), badges)
        }
    }
}

/// Rewrite inline code spans matching edited step paths into clickable `latch-diff://<step_id>` links
/// while leaving fenced code blocks untouched.
fn linkify_markdown_step_paths(md: &str, steps: &[ConvStep]) -> String {
    if steps.is_empty() {
        return md.to_string();
    }
    let mut step_by_path: HashMap<String, String> = HashMap::new();
    for s in steps {
        let norm = s.path.trim().replace('\\', "/").to_lowercase();
        if !norm.is_empty() {
            step_by_path.insert(norm, s.id.clone());
        }
    }
    if step_by_path.is_empty() {
        return md.to_string();
    }

    let mut out = String::with_capacity(md.len() + 128);
    let mut in_fence = false;
    for line in md.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }

        // Scan inline backticks on this line
        let mut rest = line;
        while let Some(open_idx) = rest.find('`') {
            out.push_str(&rest[..open_idx]);
            let after_open = &rest[open_idx + 1..];
            if let Some(close_rel) = after_open.find('`') {
                let code_txt = &after_open[..close_rel];
                let lookup = code_txt.trim().replace('\\', "/").to_lowercase();
                if let Some(step_id) = step_by_path.get(&lookup) {
                    out.push_str("[`");
                    out.push_str(code_txt);
                    out.push_str("`](");
                    out.push_str(DIFF_LINK_PREFIX);
                    out.push_str(step_id);
                    out.push(')');
                } else {
                    out.push('`');
                    out.push_str(code_txt);
                    out.push('`');
                }
                rest = &after_open[close_rel + 1..];
            } else {
                out.push('`');
                rest = after_open;
                break;
            }
        }
        out.push_str(rest);
    }
    out
}

fn render_markdown_body(
    rp: &RightPreviewState,
    live_conv: Option<&ConversationItem>,
    p: LatchPalette,
) -> impl IntoElement {
    let steps = live_conv.map(|c| c.steps.as_slice()).unwrap_or(&[]);
    let md_source = linkify_markdown_step_paths(&rp.markdown, steps);
    let inst_id = rp.inst_id.clone();
    let conv_id = rp.id.clone();
    let view_id = SharedString::from(format!("right-md-{}-{}", rp.id, md_source.len()));

    div()
        .id("right-preview-md-scroll")
        .w_full()
        .min_w_0()
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px(px(16.0))
        .py(px(14.0))
        .text_size(gpui_kit::Rems(12.5 / 16.0))
        .text_color(p.text_2)
        .child(
            TextView::markdown(view_id, md_source)
                .selectable(true)
                .on_link_click(move |url, _, _, cx| {
                    let s = url.as_ref();
                    if let Some(step_id) = s.strip_prefix(DIFF_LINK_PREFIX) {
                        CoreBridge::global(cx).clone().jump_to_step_diff(
                            inst_id.clone(),
                            conv_id.clone(),
                            step_id.to_string(),
                            cx,
                        );
                    } else if s.starts_with("http://") || s.starts_with("https://") {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:open-external",
                            vec![serde_json::Value::String(s.to_string())],
                            None,
                            cx,
                        );
                    }
                }),
        )
}

fn render_inline_editor(
    rp: &RightPreviewState,
    context_editor: &Entity<TextareaState>,
    p: LatchPalette,
) -> impl IntoElement {
    let chars = rp.draft.len();
    let est_tokens = chars.div_ceil(4);
    let is_dirty = rp.draft != rp.markdown;

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(gpui_kit::Rems(11.0 / 16.0))
                .text_color(p.muted)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(format!(
                            "~{} tokens · {} chars",
                            format_number_commas(est_tokens),
                            format_number_commas(chars)
                        ))
                        .when(is_dirty, |this| {
                            this.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(999.0))
                                    .bg(p.amber_soft)
                                    .border_1()
                                    .border_color(p.amber_border)
                                    .text_size(gpui_kit::Rems(10.0 / 16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.amber)
                                    .child("Unsaved"),
                            )
                        }),
                )
                .child("Ctrl+S save · Esc cancel"),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(220.0))
                .w_full()
                .rounded(px(8.0))
                .bg(p.console_bg)
                .border_1()
                .border_color(p.border_strong)
                .overflow_hidden()
                .child(
                    Textarea::new(context_editor)
                        .appearance(false)
                        .bordered(false)
                        .size_full()
                        .p(px(10.0))
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.text),
                ),
        )
}

fn render_changes_tab(
    rp: &RightPreviewState,
    live_conv: Option<&ConversationItem>,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);

    let Some(conv) = live_conv else {
        return div()
            .flex_1()
            .p(px(16.0))
            .child(empty_inline_box("Conversation not found.", p))
            .into_any_element();
    };

    if conv.steps.is_empty() {
        return div()
            .flex_1()
            .p(px(16.0))
            .child(empty_inline_box(
                "No file edits recorded in this conversation yet.",
                p,
            ))
            .into_any_element();
    }

    let total_steps = conv.steps.len();
    let active_steps = conv.active_steps_count();
    let all_expanded = conv
        .steps
        .iter()
        .all(|s| snap.expanded_diff_steps.contains(&format!("{}:{}", conv.id, s.id)));

    let store_exp = store.clone();
    let conv_exp = conv.clone();
    let inst_id_exp = rp.inst_id.clone();

    let store_rb = store.clone();
    let inst_id_rb = rp.inst_id.clone();
    let conv_id_rb = conv.id.clone();
    let conv_title_rb = conv.display_title().to_string();

    let step_cards: Vec<_> = conv
        .steps
        .iter()
        .rev()
        .enumerate()
        .map(|(rev_idx, step)| {
            let key = format!("{}:{}", conv.id, step.id);
            let is_open = snap.expanded_diff_steps.contains(&key);
            let is_loading = snap.step_diff_loading.contains(&key);
            let cached_diff = snap
                .step_diff_cache
                .get(&key)
                .map(String::as_str)
                .unwrap_or(step.diff.as_str());
            render_step_card(
                &rp.inst_id,
                conv,
                step,
                rev_idx,
                is_open,
                is_loading,
                cached_diff,
                store,
                p,
            )
        })
        .collect();

    div()
        .id("right-preview-changes-scroll")
        .w_full()
        .min_w_0()
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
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
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .text_color(p.muted)
                        .child(format!("{active_steps}/{total_steps} active edit(s)")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-right-expand-all",
                            if all_expanded {
                                "Collapse All"
                            } else {
                                "Expand All"
                            },
                            None,
                            BtnVariant::Secondary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                if all_expanded {
                                    store_exp.update(cx, |s, cx| {
                                        for st in &conv_exp.steps {
                                            s.expanded_diff_steps
                                                .remove(&format!("{}:{}", conv_exp.id, st.id));
                                        }
                                        cx.notify();
                                    });
                                } else {
                                    let bridge = CoreBridge::global(cx).clone().clone();
                                    store_exp.update(cx, |s, cx| {
                                        for st in &conv_exp.steps {
                                            s.expanded_diff_steps
                                                .insert(format!("{}:{}", conv_exp.id, st.id));
                                        }
                                        cx.notify();
                                    });
                                    for st in &conv_exp.steps {
                                        bridge.ensure_step_diff_loaded(
                                            inst_id_exp.clone(),
                                            conv_exp.id.clone(),
                                            st.id.clone(),
                                            cx,
                                        );
                                    }
                                }
                            },
                        ))
                        .child(action_btn(
                            "btn-right-rollback-all",
                            "Rollback All",
                            Some(IconName::Undo2),
                            BtnVariant::DangerOutline,
                            active_steps == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                store_rb.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Confirm {
                                            title: "Rollback Entire Conversation?".to_string(),
                                            message: format!(
                                                "Undo all {active_steps} active file edit(s) made in \"{conv_title_rb}\" in reverse order?"
                                            ),
                                            confirm_label: "Rollback All".to_string(),
                                            action: ConfirmAction::RollbackConversation {
                                                inst_id: inst_id_rb.clone(),
                                                conv_id: conv_id_rb.clone(),
                                                to_step_index: 0,
                                                title: conv_title_rb.clone(),
                                            },
                                        },
                                        cx,
                                    );
                                });
                            },
                        )),
                ),
        )
        .child(div().flex().flex_col().gap(px(8.0)).children(step_cards))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_step_card(
    inst_id: &str,
    conv: &ConversationItem,
    step: &ConvStep,
    rev_idx: usize,
    is_open: bool,
    is_loading: bool,
    diff_text: &str,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let iid_toggle = inst_id.to_string();
    let cid_toggle = conv.id.clone();
    let sid_toggle = step.id.clone();

    let iid_rev = inst_id.to_string();
    let cid_rev = conv.id.clone();
    let sid_rev = step.id.clone();
    let path_rev = step.path.clone();
    let store_rev = store.clone();

    let iid_rb = inst_id.to_string();
    let cid_rb = conv.id.clone();
    let title_rb = conv.display_title().to_string();
    let step_idx = step.index;
    let store_rb = store.clone();

    div()
        .w_full()
        .rounded(px(8.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .overflow_hidden()
        .when(step.reverted, |this| this.opacity(0.55))
        .child(
            div()
                .id(SharedString::from(format!("step-head-{}-{}", conv.id, step.id)))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(p.surface_hover))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    CoreBridge::global(cx).clone().toggle_step_diff(
                        iid_toggle.clone(),
                        cid_toggle.clone(),
                        sid_toggle.clone(),
                        cx,
                    );
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Icon::new(if is_open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(icon_size_for_font(11.5))
                            .text_color(p.muted),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.muted)
                                .flex_shrink_0()
                                .child(format!("#{}", step.index)),
                        )
                        .child(op_pill(step.effective_op(), p))
                        .child(
                            div()
                                .truncate()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.text)
                                .child(step.path.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.green)
                                .child(format!("+{}", step.added)),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.red)
                                .child(format!("-{}", step.removed)),
                        )
                        .when(!step.reverted && rev_idx > 0 && step_idx > 0, |this| {
                            this.child(action_btn(
                                SharedString::from(format!("btn-rb-here-{}", step.id)),
                                "Rollback to here",
                                None,
                                BtnVariant::Ghost,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    store_rb.update(cx, |s, cx| {
                                        s.open_modal(
                                            ActiveModal::Confirm {
                                                title: format!("Rollback to Step #{step_idx}?"),
                                                message: format!(
                                                    "Revert all edits made after step #{step_idx} in \"{title_rb}\"?"
                                                ),
                                                confirm_label: "Rollback".to_string(),
                                                action: ConfirmAction::RollbackConversation {
                                                    inst_id: iid_rb.clone(),
                                                    conv_id: cid_rb.clone(),
                                                    to_step_index: step_idx,
                                                    title: title_rb.clone(),
                                                },
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ))
                        })
                        .when(!step.reverted, |this| {
                            this.child(action_btn(
                                SharedString::from(format!("btn-revert-step-{}", step.id)),
                                "Revert",
                                None,
                                BtnVariant::Ghost,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    let st_c = store_rev.clone();
                                    let p_lbl = path_rev.clone();
                                    CoreBridge::global(cx).clone().invoke(
                                        "latch:revert-single-step",
                                        vec![json!({
                                            "id": iid_rev,
                                            "conversationId": cid_rev,
                                            "stepId": sid_rev
                                        })],
                                        cx,
                                        move |outcome, cx| {
                                            let ok = outcome
                                                .response
                                                .result
                                                .as_ref()
                                                .and_then(|v| v.get("ok"))
                                                .and_then(serde_json::Value::as_bool)
                                                .unwrap_or(outcome.response.ok);
                                            st_c.update(cx, |s, cx| {
                                                if ok {
                                                    s.push_toast(
                                                        format!("Reverted {p_lbl}"),
                                                        ToastKind::Success,
                                                        cx,
                                                    );
                                                } else {
                                                    let err = outcome
                                                        .response
                                                        .result
                                                        .as_ref()
                                                        .and_then(|v| v.get("error"))
                                                        .and_then(serde_json::Value::as_str)
                                                        .unwrap_or("Unavailable")
                                                        .to_string();
                                                    s.push_toast(
                                                        format!("Revert failed: {err}"),
                                                        ToastKind::Error,
                                                        cx,
                                                    );
                                                }
                                            });
                                        },
                                    );
                                },
                            ))
                        })
                        .when(step.reverted, |this| {
                            this.child(
                                div()
                                    .text_size(gpui_kit::Rems(10.5 / 16.0))
                                    .text_color(p.muted)
                                    .child("Reverted"),
                            )
                        }),
                ),
        )
        .when(is_open, |this| {
            this.child(
                div()
                    .w_full()
                    .border_t_1()
                    .border_color(p.border)
                    .child(render_unified_diff_block(
                        &step.id,
                        diff_text,
                        is_loading,
                        p,
                    )),
            )
        })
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

fn render_unified_diff_block(
    step_id: &str,
    diff_text: &str,
    is_loading: bool,
    p: LatchPalette,
) -> impl IntoElement {
    if is_loading {
        return div()
            .p(px(12.0))
            .bg(p.console_bg)
            .text_size(gpui_kit::Rems(11.5 / 16.0))
            .text_color(p.muted)
            .child("Loading diff snapshot…")
            .into_any_element();
    }

    let trimmed = diff_text.trim();
    if trimmed.is_empty() {
        return div()
            .p(px(12.0))
            .bg(p.console_bg)
            .text_size(gpui_kit::Rems(11.5 / 16.0))
            .text_color(p.muted)
            .child("No diff snapshot available for this step.")
            .into_any_element();
    }

    let (col_file, col_hunk_fg, col_hunk_bg, col_add_fg, col_add_bg, col_del_fg, col_del_bg, col_ctx_fg): (
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
    ) = if p.is_dark {
        (
            rgb(0x94a3b8).into(),
            rgb(0x60a5fa).into(),
            hsla_rgba(0x3b82f6, 0.09),
            rgb(0x6ee7b7).into(),
            hsla_rgba(0x10b981, 0.14),
            rgb(0xfca5a5).into(),
            hsla_rgba(0xef4444, 0.14),
            rgb(0xcbd5e1).into(),
        )
    } else {
        (
            rgb(0x475569).into(),
            rgb(0x1d4ed8).into(),
            hsla_rgba(0x3b82f6, 0.10),
            rgb(0x166534).into(),
            hsla_rgba(0x16a34a, 0.13),
            rgb(0x991b1b).into(),
            hsla_rgba(0xdc2626, 0.12),
            rgb(0x334155).into(),
        )
    };
    let col_clear: Hsla = rgba(0x00000000).into();

    let lines: Vec<_> = diff_text
        .replace("\r\n", "\n")
        .split('\n')
        .take(400)
        .map(|line| {
            let (fg, bg, bold) = if line.starts_with("+++") || line.starts_with("---") {
                (col_file, col_clear, true)
            } else if line.starts_with("@@") {
                (col_hunk_fg, col_hunk_bg, false)
            } else if line.starts_with('+') {
                (col_add_fg, col_add_bg, false)
            } else if line.starts_with('-') {
                (col_del_fg, col_del_bg, false)
            } else {
                (col_ctx_fg, col_clear, false)
            };

            let display = if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            };

            div()
                .w_full()
                .px(px(11.0))
                .py(px(1.0))
                .bg(bg)
                .text_size(gpui_kit::Rems(11.0 / 16.0))
                .text_color(fg)
                .when(bold, |this| this.font_weight(FontWeight::SEMIBOLD))
                .whitespace_nowrap()
                .child(display)
        })
        .collect();

    div()
        .id(SharedString::from(format!("diff-view-{step_id}")))
        .w_full()
        .max_h(px(300.0))
        .overflow_scroll()
        .py(px(6.0))
        .bg(p.console_bg)
        .flex()
        .flex_col()
        .children(lines)
        .into_any_element()
}

fn render_plan_tab(live_conv: Option<&ConversationItem>, p: LatchPalette) -> impl IntoElement {
    let Some(conv) = live_conv else {
        return div()
            .flex_1()
            .p(px(16.0))
            .child(empty_inline_box("Conversation not found.", p))
            .into_any_element();
    };

    if conv.plan.is_empty() {
        return div()
            .flex_1()
            .p(px(16.0))
            .child(empty_inline_box(
                "No active plan milestones recorded for this conversation yet.",
                p,
            ))
            .into_any_element();
    }

    let done = conv.done_plan_count();
    let total = conv.plan.len();
    let pct = if total > 0 {
        ((done as f32) / (total as f32)).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let items: Vec<_> = conv
        .plan
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let num = if m.id > 0 { m.id } else { (idx + 1) as u64 };
            div()
                .w_full()
                .min_w_0()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(p.surface)
                .border_1()
                .border_color(if m.completed {
                    p.green_border
                } else {
                    p.border
                })
                .flex()
                .items_start()
                .gap(px(9.0))
                .child(
                    div()
                        .mt(px(1.5))
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if m.completed {
                            p.green_border
                        } else {
                            p.border_strong
                        })
                        .bg(if m.completed {
                            p.green_soft
                        } else {
                            rgba(0x00000000).into()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .text_color(p.green)
                        .when(m.completed, |this| {
                            this.child(Icon::new(IconName::Check).size(icon_size_for_font(10.5)))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .text_color(if m.completed { p.muted } else { p.text })
                        .when(m.completed, |this| this.line_through())
                        .child(format!("{num}. {}", m.task)),
                )
        })
        .collect();

    div()
        .id("right-preview-plan-scroll")
        .w_full()
        .min_w_0()
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px(px(15.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(13.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Active Plan Checklist"),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child(format!("{done}/{total} completed")),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(5.0))
                        .rounded(px(999.0))
                        .bg(p.surface_2)
                        .overflow_hidden()
                        .child(
                            div()
                                .w(gpui_kit::relative(pct))
                                .h_full()
                                .rounded(px(999.0))
                                .bg(p.green),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(items),
        )
        .into_any_element()
}

fn render_right_footer(
    rp: &RightPreviewState,
    live_inst: Option<&InstanceView>,
    live_conv: Option<&ConversationItem>,
    brand_title: &str,
    is_editing: bool,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);

    let footer_wrap = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(p.border)
        .bg(p.sidebar_bg)
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(8.0))
        .flex_shrink_0();

    if is_editing {
        let store_cancel = store.clone();
        return footer_wrap
            .child(action_btn(
                "btn-rfoot-cancel-ctx",
                "Cancel",
                None,
                BtnVariant::Secondary,
                false,
                false,
                p,
                move |_, _, cx| {
                    store_cancel.update(cx, |s, cx| {
                        s.cancel_context_editing(cx);
                    });
                },
            ))
            .child(action_btn(
                "btn-rfoot-save-ctx",
                "Save Context",
                Some(IconName::Check),
                BtnVariant::Primary,
                false,
                false,
                p,
                move |_, _, cx| {
                    CoreBridge::global(cx).clone().save_active_context_edit(cx);
                },
            ))
            .into_any_element();
    }

    match rp.kind {
        RightPreviewKind::Conversation => {
            let rid = live_conv
                .map(|c| c.resume_ref())
                .unwrap_or_else(|| rp.badge_primary.clone());
            let title = live_conv
                .map(|c| c.display_title().to_string())
                .unwrap_or_else(|| rp.title.clone());
            let prompt = build_resume_prompt(brand_title, &rid, &title);
            let initial_draft = if rp.has_saved_file {
                rp.markdown.clone()
            } else if let Some(c) = live_conv {
                build_editable_context_template(brand_title, c, &rp.folder)
            } else {
                rp.markdown.clone()
            };

            let store_edit = store.clone();
            let store_id = store.clone();
            let store_prompt = store.clone();
            let rid_copy = rid.clone();

            footer_wrap
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-rfoot-edit-ctx",
                            "Edit Context",
                            Some(IconName::Pencil),
                            BtnVariant::Secondary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                store_edit.update(cx, |s, cx| {
                                    s.start_context_editing(initial_draft.clone(), cx);
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-rfoot-copy-id",
                            "Copy ID",
                            None,
                            BtnVariant::Secondary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(rid_copy.clone()));
                                store_id.update(cx, |s, cx| {
                                    s.push_toast(
                                        format!("Copied {rid_copy}"),
                                        ToastKind::Success,
                                        cx,
                                    );
                                });
                            },
                        )),
                )
                .child(action_btn(
                    "btn-rfoot-copy-prompt",
                    "Copy Resume Prompt",
                    Some(IconName::Copy),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(prompt.clone()));
                        store_prompt.update(cx, |s, cx| {
                            s.push_toast("Copied resume prompt", ToastKind::Success, cx);
                        });
                    },
                ))
                .into_any_element()
        }
        RightPreviewKind::Checkpoint => {
            let rid = rp.badge_primary.clone();
            let prompt = build_resume_prompt(brand_title, &rid, &rp.title);
            let draft = rp.markdown.clone();
            let store_edit = store.clone();
            let store_id = store.clone();
            let store_del = store.clone();
            let store_prompt = store.clone();
            let inst_id = rp.inst_id.clone();
            let folder = rp.folder.clone();
            let cp_id = rp.id.clone();
            let rid_copy = rid.clone();

            footer_wrap
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-rfoot-cp-edit",
                            "Edit Context",
                            Some(IconName::Pencil),
                            BtnVariant::Secondary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                store_edit.update(cx, |s, cx| {
                                    s.start_context_editing(draft.clone(), cx);
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-rfoot-cp-id",
                            "Copy ID",
                            None,
                            BtnVariant::Secondary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(rid_copy.clone()));
                                store_id.update(cx, |s, cx| {
                                    s.push_toast(
                                        format!("Copied {rid_copy}"),
                                        ToastKind::Success,
                                        cx,
                                    );
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-rfoot-cp-del",
                            "Delete",
                            Some(IconName::Trash),
                            BtnVariant::DangerOutline,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                store_del.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Confirm {
                                            title: "Delete Checkpoint?".to_string(),
                                            message: format!(
                                                "Permanently delete checkpoint {cp_id}?"
                                            ),
                                            confirm_label: "Delete".to_string(),
                                            action: ConfirmAction::DeleteCheckpoint {
                                                inst_id: inst_id.clone(),
                                                folder: folder.clone(),
                                                checkpoint_id: cp_id.clone(),
                                            },
                                        },
                                        cx,
                                    );
                                });
                            },
                        )),
                )
                .child(action_btn(
                    "btn-rfoot-cp-prompt",
                    "Copy Resume Prompt",
                    Some(IconName::Copy),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(prompt.clone()));
                        store_prompt.update(cx, |s, cx| {
                            s.push_toast("Copied resume prompt", ToastKind::Success, cx);
                        });
                    },
                ))
                .into_any_element()
        }
        RightPreviewKind::Instruction => {
            let store_edit = store.clone();
            let inst_id = rp.inst_id.clone();
            let instr_id = rp.id.clone();
            let folder = rp.folder.clone();
            let next_enabled = !rp.enabled_flag;
            let inst_id_tog = rp.inst_id.clone();
            let instr_id_tog = rp.id.clone();
            let store_tog = store.clone();

            footer_wrap
                .child(action_btn(
                    "btn-rfoot-toggle-instr",
                    if rp.enabled_flag { "Disable" } else { "Enable" },
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let st_c = store_tog.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:toggle-instance-instruction",
                            vec![json!({
                                "id": inst_id_tog,
                                "instructionId": instr_id_tog,
                                "enabled": next_enabled
                            })],
                            cx,
                            move |outcome, cx| {
                                if outcome.response.ok {
                                    st_c.update(cx, |s, cx| {
                                        if let Some(p) = s.right_preview.as_mut() {
                                            p.enabled_flag = next_enabled;
                                            p.meta_line = if next_enabled {
                                                "Active in MCP instructions".to_string()
                                            } else {
                                                "Disabled".to_string()
                                            };
                                        }
                                        s.push_toast(
                                            if next_enabled {
                                                "Instruction enabled"
                                            } else {
                                                "Instruction disabled"
                                            },
                                            ToastKind::Info,
                                            cx,
                                        );
                                    });
                                }
                            },
                        );
                    },
                ))
                .child(action_btn(
                    "btn-rfoot-edit-instr",
                    "Edit Instruction",
                    Some(IconName::Pencil),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_edit.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::InstanceInstruction {
                                    inst_id: inst_id.clone(),
                                    instr_id: Some(instr_id.clone()),
                                    folder: folder.clone(),
                                },
                                cx,
                            );
                        });
                    },
                ))
                .into_any_element()
        }
        RightPreviewKind::Rule => {
            let path_vsc = rp.extra_path.clone();
            let store_edit = store.clone();
            let folder = rp.folder.clone();
            let fname = rp.title.clone();

            footer_wrap
                .child(action_btn(
                    "btn-rfoot-rule-vsc",
                    "Open in VS Code",
                    None,
                    BtnVariant::Secondary,
                    path_vsc.is_empty(),
                    false,
                    p,
                    move |_, _, cx| {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:open-vscode",
                            vec![serde_json::Value::String(path_vsc.clone())],
                            None,
                            cx,
                        );
                    },
                ))
                .child(action_btn(
                    "btn-rfoot-rule-edit",
                    "Edit Rule",
                    Some(IconName::Pencil),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_edit.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::RuleEditor {
                                    folder: folder.clone(),
                                    file_name: fname.clone(),
                                },
                                cx,
                            );
                        });
                    },
                ))
                .into_any_element()
        }
        RightPreviewKind::Skill => {
            let path_vsc = rp.extra_path.clone();
            let skill_name = rp.title.clone();
            let prompt = format!("@{brand_title} read_skill name=\"{skill_name}\"");
            let store_copy = store.clone();

            footer_wrap
                .child(action_btn(
                    "btn-rfoot-skill-vsc",
                    "Open in VS Code",
                    None,
                    BtnVariant::Secondary,
                    path_vsc.is_empty(),
                    false,
                    p,
                    move |_, _, cx| {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:open-vscode",
                            vec![serde_json::Value::String(path_vsc.clone())],
                            None,
                            cx,
                        );
                    },
                ))
                .child(action_btn(
                    "btn-rfoot-skill-prompt",
                    "Copy Skill Prompt",
                    Some(IconName::Copy),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(prompt.clone()));
                        store_copy.update(cx, |s, cx| {
                            s.push_toast(
                                format!("Copied prompt for skill \"{skill_name}\""),
                                ToastKind::Success,
                                cx,
                            );
                        });
                    },
                ))
                .into_any_element()
        }
        RightPreviewKind::Archive => {
            let target_inst_id = live_inst.map(|i| i.id.clone()).unwrap_or_default();
            let arch_id_res = rp.id.clone();
            let arch_id_del = rp.id.clone();
            let title_del = rp.title.clone();
            let store_del = store.clone();

            footer_wrap
                .child(action_btn(
                    "btn-rfoot-arch-del",
                    "Delete",
                    Some(IconName::Trash),
                    BtnVariant::DangerOutline,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_del.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::Confirm {
                                    title: "Delete Archived Chat?".to_string(),
                                    message: format!(
                                        "Permanently delete archived \"{title_del}\"?"
                                    ),
                                    confirm_label: "Delete".to_string(),
                                    action: ConfirmAction::DeleteArchived {
                                        archive_id: arch_id_del.clone(),
                                        title: title_del.clone(),
                                    },
                                },
                                cx,
                            );
                        });
                    },
                ))
                .child(action_btn(
                    "btn-rfoot-arch-restore",
                    "Restore",
                    Some(IconName::ArchiveRestore),
                    BtnVariant::Primary,
                    target_inst_id.is_empty(),
                    false,
                    p,
                    move |_, _, cx| {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:restore-archived-conversation",
                            vec![json!({
                                "archiveId": arch_id_res,
                                "targetInstanceId": target_inst_id,
                                "addFolder": true
                            })],
                            Some("Restored conversation".to_string()),
                            cx,
                        );
                    },
                ))
                .into_any_element()
        }
    }
}

fn empty_inline_box(msg: &'static str, p: LatchPalette) -> impl IntoElement {
    div()
        .w_full()
        .px(px(18.0))
        .py(px(24.0))
        .rounded(px(10.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .text_center()
        .text_size(gpui_kit::Rems(12.5 / 16.0))
        .text_color(p.muted)
        .child(msg)
}
