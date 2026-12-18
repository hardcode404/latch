use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClipboardItem, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{
    folder_label, CustomInstructionItem, InstanceView, ProjectRuleItem, SkillSummaryItem,
};
use crate::state::{
    ActiveModal, AppStore, ConfirmAction, RightPreviewKind, ToastKind,
};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, calm_btn, folder_tag, icon_size_for_font, scope_tag, BtnVariant, CalmTone,
};

pub fn render_intel_tab(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let folder_filter = snap.folder_filter.clone();
    let viewed_folder = snap.viewed_folder_path(inst);
    let brand_title = snap.brand_title().to_string();

    let custom_instrs = inst.filtered_instructions(&folder_filter);
    let total_instrs = inst.custom_instructions.len();
    let rules = snap.intel_cache.rules.clone();
    let skills = snap.intel_cache.skills.clone();

    let disabled_rules: HashSet<String> = snap
        .settings
        .disabled_rules
        .iter()
        .map(|s| s.to_lowercase())
        .collect();
    let disabled_skills: HashSet<String> = snap
        .settings
        .disabled_skills
        .iter()
        .map(|s| s.to_lowercase())
        .collect();

    let select_mode = snap.intel_select_mode;
    let sel_instrs_cnt = snap.selected_instructions.len();
    let sel_total = sel_instrs_cnt + snap.selected_rules.len() + snap.selected_skills.len();
    let visible_total = custom_instrs.len() + rules.len() + skills.len();
    let all_selected = visible_total > 0 && sel_total >= visible_total;

    let previewed_instr_id = snap
        .right_preview
        .as_ref()
        .filter(|rp| rp.kind == RightPreviewKind::Instruction)
        .map(|rp| rp.id.clone());
    let previewed_rule_id = snap
        .right_preview
        .as_ref()
        .filter(|rp| rp.kind == RightPreviewKind::Rule)
        .map(|rp| rp.id.clone());
    let previewed_skill_id = snap
        .right_preview
        .as_ref()
        .filter(|rp| rp.kind == RightPreviewKind::Skill)
        .map(|rp| rp.id.clone());

    // Bulk action bar
    let bulk_bar = if select_mode || sel_total > 0 {
        let all_instr_ids: Vec<String> = custom_instrs.iter().map(|i| i.id.clone()).collect();
        let all_rule_keys: Vec<String> = rules.iter().map(|r| r.path.to_lowercase()).collect();
        let all_skill_keys: Vec<String> = skills.iter().map(|s| s.id.to_lowercase()).collect();

        let store_sel_all = store.clone();
        let store_en = store.clone();
        let store_dis = store.clone();
        let store_del = store.clone();
        let store_clr = store.clone();
        let store_done = store.clone();
        let iid_en = inst.id.clone();
        let iid_dis = inst.id.clone();
        let iid_del = inst.id.clone();

        Some(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.accent_border)
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(format!("{sel_total} selected")),
                        )
                        .child(action_btn(
                            "btn-select-all-intel",
                            if all_selected {
                                "Deselect All"
                            } else {
                                "Select All"
                            },
                            None,
                            BtnVariant::Secondary,
                            visible_total == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let i_ids = all_instr_ids.clone();
                                let r_keys = all_rule_keys.clone();
                                let s_keys = all_skill_keys.clone();
                                store_sel_all.update(cx, |s, cx| {
                                    let cur = s.selected_instructions.len()
                                        + s.selected_rules.len()
                                        + s.selected_skills.len();
                                    let tot = i_ids.len() + r_keys.len() + s_keys.len();
                                    if tot > 0 && cur >= tot {
                                        s.selected_instructions.clear();
                                        s.selected_rules.clear();
                                        s.selected_skills.clear();
                                    } else {
                                        for x in i_ids {
                                            s.selected_instructions.insert(x);
                                        }
                                        for x in r_keys {
                                            s.selected_rules.insert(x);
                                        }
                                        for x in s_keys {
                                            s.selected_skills.insert(x);
                                        }
                                    }
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-bulk-enable-intel",
                            "Enable Selected",
                            None,
                            BtnVariant::Secondary,
                            sel_total == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let (i_ids, r_paths, s_ids) = {
                                    let s = store_en.read(cx);
                                    (
                                        s.selected_instructions.iter().cloned().collect::<Vec<_>>(),
                                        s.selected_rules.iter().cloned().collect::<Vec<_>>(),
                                        s.selected_skills.iter().cloned().collect::<Vec<_>>(),
                                    )
                                };
                                let total = i_ids.len() + r_paths.len() + s_ids.len();
                                if total == 0 {
                                    return;
                                }
                                CoreBridge::global(cx).clone().bulk_set_intel_enabled(
                                    iid_en.clone(),
                                    i_ids,
                                    r_paths,
                                    s_ids,
                                    true,
                                    format!("Enabled {total} selected item(s)"),
                                    true,
                                    cx,
                                );
                            },
                        ))
                        .child(action_btn(
                            "btn-bulk-disable-intel",
                            "Disable Selected",
                            None,
                            BtnVariant::Secondary,
                            sel_total == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let (i_ids, r_paths, s_ids) = {
                                    let s = store_dis.read(cx);
                                    (
                                        s.selected_instructions.iter().cloned().collect::<Vec<_>>(),
                                        s.selected_rules.iter().cloned().collect::<Vec<_>>(),
                                        s.selected_skills.iter().cloned().collect::<Vec<_>>(),
                                    )
                                };
                                let total = i_ids.len() + r_paths.len() + s_ids.len();
                                if total == 0 {
                                    return;
                                }
                                CoreBridge::global(cx).clone().bulk_set_intel_enabled(
                                    iid_dis.clone(),
                                    i_ids,
                                    r_paths,
                                    s_ids,
                                    false,
                                    format!("Disabled {total} selected item(s)"),
                                    true,
                                    cx,
                                );
                            },
                        ))
                        .child(action_btn(
                            "btn-bulk-delete-intel",
                            "Delete Instructions",
                            Some(IconName::Trash),
                            BtnVariant::DangerOutline,
                            sel_instrs_cnt == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let ids: Vec<String> = store_del
                                    .read(cx)
                                    .selected_instructions
                                    .iter()
                                    .cloned()
                                    .collect();
                                if ids.is_empty() {
                                    return;
                                }
                                let n = ids.len();
                                store_del.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Confirm {
                                            title: format!("Delete {n} Instruction(s)?"),
                                            message: format!(
                                                "Permanently delete {n} selected instance instruction(s)? (Rule files and skills on disk are not deleted.)"
                                            ),
                                            confirm_label: "Delete".to_string(),
                                            action: ConfirmAction::BulkDeleteInstructions {
                                                inst_id: iid_del.clone(),
                                                instruction_ids: ids,
                                            },
                                        },
                                        cx,
                                    );
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-clear-intel-sel",
                            "Clear",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_clr.update(cx, |s, cx| s.clear_intel_selections(false, cx));
                            },
                        ))
                        .child(action_btn(
                            "btn-done-intel-sel",
                            "Done",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_done.update(cx, |s, cx| s.clear_intel_selections(true, cx));
                            },
                        )),
                ),
        )
    } else {
        None
    };

    // Section 1: Instance System Instructions
    let store_sel_mode = store.clone();
    let store_app_instr = store.clone();
    let store_add_instr = store.clone();
    let iid_add = inst.id.clone();
    let folder_add = folder_filter.clone();

    let instr_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(9.0))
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
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Instance System Instructions"),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child("Target all folders or specific folders in this instance"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-select-intel-mode",
                            if select_mode {
                                "Done Selecting"
                            } else {
                                "Select Items"
                            },
                            None,
                            if select_mode {
                                BtnVariant::SelectActive
                            } else {
                                BtnVariant::Secondary
                            },
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_sel_mode.update(cx, |s, cx| {
                                    if s.intel_select_mode {
                                        s.clear_intel_selections(true, cx);
                                    } else {
                                        s.intel_select_mode = true;
                                        cx.notify();
                                    }
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-open-app-instructions",
                            "App-Level Instructions…",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_app_instr.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Settings {
                                            tab: "instructions".to_string(),
                                        },
                                        cx,
                                    );
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-add-inst-instruction",
                            "Add Instruction",
                            Some(IconName::Plus),
                            BtnVariant::Primary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_add_instr.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::InstanceInstruction {
                                            inst_id: iid_add.clone(),
                                            instr_id: None,
                                            folder: folder_add.clone(),
                                        },
                                        cx,
                                    );
                                });
                            },
                        )),
                ),
        )
        .child(if custom_instrs.is_empty() {
            let msg = if total_instrs > 0 && !folder_filter.eq_ignore_ascii_case("all") {
                format!(
                    "No system instructions scoped to {} (or All Folders). Click + Add Instruction to add one for this folder.",
                    folder_label(&folder_filter)
                )
            } else {
                "No instance system instructions yet. Click + Add Instruction to target all folders or specific folders in this instance.".to_string()
            };
            empty_inline(msg, p).into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(custom_instrs.iter().map(|item| {
                    let is_checked = snap.selected_instructions.contains(&item.id);
                    let is_previewed = previewed_instr_id.as_deref() == Some(item.id.as_str());
                    render_instruction_card(
                        inst,
                        item,
                        &folder_filter,
                        select_mode,
                        is_checked,
                        is_previewed,
                        store,
                        p,
                    )
                }))
                .into_any_element()
        });

    // Section 2: Project Rules
    let store_edit_rules = store.clone();
    let viewed_folder_rules = viewed_folder.clone();

    let rules_section = div()
        .mt(px(6.0))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(9.0))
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
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Project Rules (Auto-Loaded into MCP)"),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child("AGENTS.md, .latchrules, CLAUDE.md, .cursorrules in active workspace"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-refresh-intel",
                            "Refresh",
                            Some(IconName::RotateCw),
                            BtnVariant::Secondary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                            },
                        ))
                        .child(action_btn(
                            "btn-edit-agents-rule",
                            "Create / Edit AGENTS.md",
                            Some(IconName::Pencil),
                            BtnVariant::Primary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_edit_rules.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::RuleEditor {
                                            folder: viewed_folder_rules.clone(),
                                            file_name: "AGENTS.md".to_string(),
                                        },
                                        cx,
                                    );
                                });
                            },
                        )),
                ),
        )
        .child(if rules.is_empty() {
            empty_inline(
                "No AGENTS.md or .latchrules found in this workspace yet. Click Create / Edit AGENTS.md to auto-inject project rules into every chat.".to_string(),
                p,
            )
            .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(rules.iter().enumerate().map(|(idx, rule)| {
                    let rule_key = rule.path.to_lowercase();
                    let is_disabled = disabled_rules.contains(&rule_key);
                    let is_checked = snap.selected_rules.contains(&rule_key);
                    let is_previewed = previewed_rule_id.as_deref() == Some(rule.path.as_str());
                    render_rule_card(
                        inst,
                        rule,
                        idx,
                        &folder_filter,
                        select_mode,
                        is_disabled,
                        is_checked,
                        is_previewed,
                        store,
                        p,
                    )
                }))
                .into_any_element()
        });

    // Section 3: Auto-Loaded PC & Project Skills
    let mut sorted_skills = skills;
    sorted_skills.sort_by(|a, b| {
        let a_dis = disabled_skills.contains(&a.id.to_lowercase());
        let b_dis = disabled_skills.contains(&b.id.to_lowercase());
        a_dis
            .cmp(&b_dis)
            .then_with(|| {
                let a_proj = a.scope.eq_ignore_ascii_case("project");
                let b_proj = b.scope.eq_ignore_ascii_case("project");
                b_proj.cmp(&a_proj)
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let skills_section = div()
        .mt(px(6.0))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Auto-Loaded PC & Project Skills"),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .text_color(p.muted)
                        .child("Scanned from ~/.latch/skills, ~/.gemini/skills, ~/.agents/skills, ~/.claude/skills & workspace folders"),
                ),
        )
        .child(if sorted_skills.is_empty() {
            empty_inline(
                "No skills found yet. Drop SKILL.md folders into ~/.latch/skills, ~/.gemini/skills, ~/.agents/skills, or <project>/skills and click Refresh.".to_string(),
                p,
            )
            .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(sorted_skills.iter().enumerate().map(|(idx, sk)| {
                    let sk_key = sk.id.to_lowercase();
                    let is_disabled = disabled_skills.contains(&sk_key);
                    let is_checked = snap.selected_skills.contains(&sk_key);
                    let is_previewed = previewed_skill_id.as_deref() == Some(sk.id.as_str());
                    render_skill_card(
                        inst,
                        sk,
                        idx,
                        &folder_filter,
                        &viewed_folder,
                        &brand_title,
                        select_mode,
                        is_disabled,
                        is_checked,
                        is_previewed,
                        store,
                        p,
                    )
                }))
                .into_any_element()
        });

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when_some(bulk_bar, |this, bar| this.child(bar))
        .child(instr_section)
        .child(rules_section)
        .child(skills_section)
}

#[allow(clippy::too_many_arguments)]
fn render_instruction_card(
    inst: &InstanceView,
    item: &CustomInstructionItem,
    folder_filter: &str,
    select_mode: bool,
    is_checked: bool,
    is_previewed: bool,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let is_all = item.folder.trim().is_empty() || item.folder.eq_ignore_ascii_case("all");
    let scope_label = if is_all {
        "All Folders".to_string()
    } else {
        folder_label(&item.folder)
    };
    let matches_active = folder_filter.eq_ignore_ascii_case("all")
        || is_all
        || folder_filter.eq_ignore_ascii_case(&item.folder);

    let title = if item.title.trim().is_empty() {
        "Custom Instruction".to_string()
    } else {
        item.title.clone()
    };
    let summary: String = item.content.trim().chars().take(220).collect();

    let inst_c = inst.clone();
    let item_c = item.clone();
    let store_card = store.clone();
    let store_chk = store.clone();
    let id_chk = item.id.clone();

    let iid_tog = inst.id.clone();
    let item_id_tog = item.id.clone();
    let next_en = !item.enabled;
    let store_tog = store.clone();

    let iid_edit = inst.id.clone();
    let item_id_edit = item.id.clone();
    let folder_edit = item.folder.clone();
    let store_edit = store.clone();

    let iid_del = inst.id.clone();
    let item_id_del = item.id.clone();
    let store_del = store.clone();

    div()
        .id(SharedString::from(format!("intel-instr-{}", item.id)))
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(10.0))
        .bg(if is_previewed { p.selected_bg } else { p.surface })
        .border_1()
        .border_color(if is_previewed {
            p.selected_border
        } else {
            p.border
        })
        .when(!item.enabled, |this| this.opacity(0.62))
        .cursor_pointer()
        .hover(move |s| {
            if is_previewed {
                s.bg(p.selected_bg).border_color(p.selected_border)
            } else {
                s.bg(p.surface_hover).border_color(p.border_strong)
            }
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if store_card.read(cx).intel_select_mode {
                store_card.update(cx, |s, cx| s.toggle_instruction_selected(&item_c.id, cx));
                return;
            }
            CoreBridge::global(cx)
                .clone()
                .open_instruction_preview(&inst_c, &item_c, cx);
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(10.0))
                .when(select_mode, |this| {
                    this.child(checkbox_box(
                        SharedString::from(format!("chk-instr-{}", id_chk)),
                        is_checked,
                        p,
                        move |_, _, cx| {
                            store_chk
                                .update(cx, |s, cx| s.toggle_instruction_selected(&id_chk, cx));
                        },
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(7.0))
                                        .child(scope_tag(
                                            scope_label,
                                            matches_active && item.enabled,
                                            p,
                                        ))
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(13.0 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(title),
                                        )
                                        .when(!item.enabled, |this| {
                                            this.child(muted_badge("Disabled", p))
                                        }),
                                )
                                .when(!summary.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .text_color(p.text_2)
                                            .child(summary),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .child(calm_btn(
                                    SharedString::from(format!("btn-instr-tog-{}", item.id)),
                                    if item.enabled { "Disable" } else { "Enable" },
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        let st = store_tog.clone();
                                        CoreBridge::global(cx).clone().invoke(
                                            "latch:toggle-instance-instruction",
                                            vec![json!({
                                                "id": iid_tog,
                                                "instructionId": item_id_tog,
                                                "enabled": next_en
                                            })],
                                            cx,
                                            move |outcome, cx| {
                                                if outcome.response.ok {
                                                    st.update(cx, |s, cx| {
                                                        s.push_toast(
                                                            if next_en {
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
                                .child(calm_btn(
                                    SharedString::from(format!("btn-instr-edit-{}", item.id)),
                                    "Edit",
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        store_edit.update(cx, |s, cx| {
                                            s.open_modal(
                                                ActiveModal::InstanceInstruction {
                                                    inst_id: iid_edit.clone(),
                                                    instr_id: Some(item_id_edit.clone()),
                                                    folder: folder_edit.clone(),
                                                },
                                                cx,
                                            );
                                        });
                                    },
                                ))
                                .child(trash_btn(
                                    SharedString::from(format!("btn-instr-del-{}", item.id)),
                                    p,
                                    move |_, _, cx| {
                                        let st = store_del.clone();
                                        let del_id = item_id_del.clone();
                                        CoreBridge::global(cx).clone().invoke(
                                            "latch:delete-instance-instruction",
                                            vec![json!({
                                                "id": iid_del,
                                                "instructionId": item_id_del
                                            })],
                                            cx,
                                            move |outcome, cx| {
                                                if outcome.response.ok {
                                                    st.update(cx, |s, cx| {
                                                        if s.right_preview
                                                            .as_ref()
                                                            .is_some_and(|rp| rp.id == del_id)
                                                        {
                                                            s.right_preview = None;
                                                        }
                                                        s.push_toast(
                                                            "Deleted instruction",
                                                            ToastKind::Info,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            },
                                        );
                                    },
                                )),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_rule_card(
    inst: &InstanceView,
    rule: &ProjectRuleItem,
    idx: usize,
    folder_filter: &str,
    select_mode: bool,
    is_disabled: bool,
    is_checked: bool,
    is_previewed: bool,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let rule_key = rule.path.to_lowercase();
    let show_folder = folder_filter.eq_ignore_ascii_case("all") && !rule.folder.is_empty();
    let size_kb = ((rule.size as f64) / 1024.0 * 10.0).round() / 10.0;

    let rule_c = rule.clone();
    let rule_prev = rule.clone();
    let store_card = store.clone();
    let store_chk = store.clone();
    let key_card = rule_key.clone();
    let key_chk = rule_key.clone();
    let key_tog = rule_key.clone();
    let iid_tog = inst.id.clone();
    let rname_tog = rule.file_name.clone();

    let store_edit = store.clone();
    let folder_edit = rule.folder.clone();
    let fname_edit = rule.file_name.clone();

    div()
        .id(SharedString::from(format!("intel-rule-{idx}")))
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(10.0))
        .bg(if is_previewed { p.selected_bg } else { p.surface })
        .border_1()
        .border_color(if is_previewed {
            p.selected_border
        } else {
            p.border
        })
        .when(is_disabled, |this| this.opacity(0.62))
        .cursor_pointer()
        .hover(move |s| {
            if is_previewed {
                s.bg(p.selected_bg).border_color(p.selected_border)
            } else {
                s.bg(p.surface_hover).border_color(p.border_strong)
            }
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if store_card.read(cx).intel_select_mode {
                store_card.update(cx, |s, cx| s.toggle_rule_selected(&key_card, cx));
                return;
            }
            CoreBridge::global(cx).clone().open_rule_preview(&rule_c, cx);
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(10.0))
                .when(select_mode, |this| {
                    this.child(checkbox_box(
                        SharedString::from(format!("chk-rule-{idx}")),
                        is_checked,
                        p,
                        move |_, _, cx| {
                            store_chk.update(cx, |s, cx| s.toggle_rule_selected(&key_chk, cx));
                        },
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(7.0))
                                        .child(scope_tag(
                                            if is_disabled {
                                                "Disabled"
                                            } else {
                                                "Auto-Loaded"
                                            },
                                            !is_disabled,
                                            p,
                                        ))
                                        .when(show_folder, |this| {
                                            this.child(folder_tag(folder_label(&rule.folder), p))
                                        })
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(13.0 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(rule.file_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(11.0 / 16.0))
                                                .text_color(p.muted)
                                                .child(format!("{size_kb} KB")),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.muted)
                                        .child(rule.path.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .child(calm_btn(
                                    SharedString::from(format!("btn-rule-tog-{idx}")),
                                    if is_disabled { "Enable" } else { "Disable" },
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().bulk_set_intel_enabled(
                                            iid_tog.clone(),
                                            vec![],
                                            vec![key_tog.clone()],
                                            vec![],
                                            is_disabled,
                                            if is_disabled {
                                                format!("Enabled {rname_tog}")
                                            } else {
                                                format!("Disabled {rname_tog}")
                                            },
                                            false,
                                            cx,
                                        );
                                    },
                                ))
                                .child(calm_btn(
                                    SharedString::from(format!("btn-rule-prev-{idx}")),
                                    "Preview MD",
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx)
                                            .clone()
                                            .open_rule_preview(&rule_prev, cx);
                                    },
                                ))
                                .child(calm_btn(
                                    SharedString::from(format!("btn-rule-edit-{idx}")),
                                    "Edit",
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        store_edit.update(cx, |s, cx| {
                                            s.open_modal(
                                                ActiveModal::RuleEditor {
                                                    folder: folder_edit.clone(),
                                                    file_name: fname_edit.clone(),
                                                },
                                                cx,
                                            );
                                        });
                                    },
                                )),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_skill_card(
    inst: &InstanceView,
    sk: &SkillSummaryItem,
    idx: usize,
    folder_filter: &str,
    viewed_folder: &str,
    brand_title: &str,
    select_mode: bool,
    is_disabled: bool,
    is_checked: bool,
    is_previewed: bool,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let sk_key = sk.id.to_lowercase();
    let is_proj = sk.scope.eq_ignore_ascii_case("project");
    let show_folder =
        folder_filter.eq_ignore_ascii_case("all") && is_proj && !sk.project_folder.is_empty();
    let lookup_dir = if !sk.project_folder.is_empty() {
        sk.project_folder.clone()
    } else {
        viewed_folder.to_string()
    };

    let sk_c = sk.clone();
    let sk_prev = sk.clone();
    let dir_c = lookup_dir.clone();
    let dir_prev = lookup_dir;
    let store_card = store.clone();
    let store_chk = store.clone();
    let key_card = sk_key.clone();
    let key_chk = sk_key.clone();
    let key_tog = sk_key;
    let iid_tog = inst.id.clone();
    let sk_name_tog = sk.name.clone();

    let prompt = format!("@{brand_title} read_skill name=\"{}\"", sk.name);
    let sk_name_copy = sk.name.clone();
    let store_copy = store.clone();

    div()
        .id(SharedString::from(format!("intel-skill-{idx}")))
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(10.0))
        .bg(if is_previewed { p.selected_bg } else { p.surface })
        .border_1()
        .border_color(if is_previewed {
            p.selected_border
        } else {
            p.border
        })
        .when(is_disabled, |this| this.opacity(0.62))
        .cursor_pointer()
        .hover(move |s| {
            if is_previewed {
                s.bg(p.selected_bg).border_color(p.selected_border)
            } else {
                s.bg(p.surface_hover).border_color(p.border_strong)
            }
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if store_card.read(cx).intel_select_mode {
                store_card.update(cx, |s, cx| s.toggle_skill_selected(&key_card, cx));
                return;
            }
            CoreBridge::global(cx)
                .clone()
                .open_skill_preview(dir_c.clone(), &sk_c, cx);
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(10.0))
                .when(select_mode, |this| {
                    this.child(checkbox_box(
                        SharedString::from(format!("chk-skill-{idx}")),
                        is_checked,
                        p,
                        move |_, _, cx| {
                            store_chk.update(cx, |s, cx| s.toggle_skill_selected(&key_chk, cx));
                        },
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(7.0))
                                        .child(scope_tag(
                                            sk.scope.clone(),
                                            is_proj && !is_disabled,
                                            p,
                                        ))
                                        .when(show_folder, |this| {
                                            this.child(folder_tag(
                                                folder_label(&sk.project_folder),
                                                p,
                                            ))
                                        })
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(13.0 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(sk.name.clone()),
                                        )
                                        .when(is_disabled, |this| {
                                            this.child(muted_badge("Disabled", p))
                                        }),
                                )
                                .when(!sk.description.trim().is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .text_color(p.text_2)
                                            .child(sk.description.clone()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .child(calm_btn(
                                    SharedString::from(format!("btn-sk-tog-{idx}")),
                                    if is_disabled { "Enable" } else { "Disable" },
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().bulk_set_intel_enabled(
                                            iid_tog.clone(),
                                            vec![],
                                            vec![],
                                            vec![key_tog.clone()],
                                            is_disabled,
                                            if is_disabled {
                                                format!("Enabled skill \"{sk_name_tog}\"")
                                            } else {
                                                format!("Disabled skill \"{sk_name_tog}\"")
                                            },
                                            false,
                                            cx,
                                        );
                                    },
                                ))
                                .child(calm_btn(
                                    SharedString::from(format!("btn-sk-prev-{idx}")),
                                    "Preview MD",
                                    None,
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().open_skill_preview(
                                            dir_prev.clone(),
                                            &sk_prev,
                                            cx,
                                        );
                                    },
                                ))
                                .child(calm_btn(
                                    SharedString::from(format!("btn-sk-copy-{idx}")),
                                    "Copy Prompt",
                                    Some(IconName::Copy),
                                    CalmTone::Default,
                                    p,
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            prompt.clone(),
                                        ));
                                        store_copy.update(cx, |s, cx| {
                                            s.push_toast(
                                                format!("Copied skill prompt for \"{sk_name_copy}\""),
                                                ToastKind::Success,
                                                cx,
                                            );
                                        });
                                    },
                                )),
                        ),
                ),
        )
}

fn checkbox_box(
    id: impl Into<gpui_kit::ElementId>,
    checked: bool,
    p: LatchPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .mt(px(3.0))
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if checked { p.accent } else { p.border_strong })
        .bg(if checked { p.accent } else { p.input_bg })
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .text_color(p.accent_fg)
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .when(checked, |this| {
            this.child(Icon::new(IconName::Check).size(icon_size_for_font(10.5)))
        })
}

fn trash_btn(
    id: impl Into<gpui_kit::ElementId>,
    p: LatchPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(29.0))
        .h(px(29.0))
        .rounded(px(7.0))
        .bg(p.surface_2)
        .border_1()
        .border_color(p.border)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .text_color(p.muted)
        .hover(move |s| s.bg(p.red_soft).border_color(p.red_border).text_color(p.red))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(Icon::new(IconName::Trash).size(icon_size_for_font(12.0)))
}

fn muted_badge(label: &'static str, p: LatchPalette) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(p.surface_2)
        .border_1()
        .border_color(p.border)
        .text_size(gpui_kit::Rems(10.5 / 16.0))
        .text_color(p.muted)
        .child(label)
}

fn empty_inline(msg: String, p: LatchPalette) -> impl IntoElement {
    div()
        .w_full()
        .px(px(18.0))
        .py(px(22.0))
        .rounded(px(10.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .text_center()
        .text_size(gpui_kit::Rems(12.5 / 16.0))
        .text_color(p.muted)
        .child(msg)
}
