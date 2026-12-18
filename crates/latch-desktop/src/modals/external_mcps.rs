use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    div, ease_out_quint, prelude::FluentBuilder as _, px, Animation, AnimationExt as _, App,
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Pixels, SharedString, Size, StatefulInteractiveElement, Styled, Window,
};
use serde_json::{json, Map, Value};

use crate::bridge::CoreBridge;
use crate::modals::ui::{
    form_hint, form_label, modal_card_frame_viewport, modal_footer_bar, modal_header_bar,
    modal_select_dropdown,
};
use crate::modals::ModalHost;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, calm_btn, BtnVariant, CalmTone};

fn local_endpoint(port: u16, suffix: &str) -> String {
    format!("http://{}:{port}{suffix}", "127.0.0.1")
}

pub struct ExternalMcpsState {
    pub editing_index: Option<usize>,
    pub editor_open: bool,
    pub transport: String,
    pub mode: String,
    pub auth_type: String,
    pub show_headers: bool,
    pub show_oauth_adv: bool,
    pub testing: bool,
    pub test_ok: Option<bool>,
    pub test_message: String,
    pub oauth_busy: bool,
    pub oauth_statuses: HashMap<String, bool>,

    pub name_input: Entity<InputState>,
    pub id_input: Entity<InputState>,
    pub url_input: Entity<InputState>,
    pub timeout_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub api_key_header_input: Entity<InputState>,
    pub api_key_input: Entity<InputState>,
    pub headers_input: Entity<TextareaState>,
    pub oauth_client_id_input: Entity<InputState>,
    pub oauth_client_secret_input: Entity<InputState>,
    pub oauth_scope_input: Entity<InputState>,
    pub command_input: Entity<InputState>,
    pub args_input: Entity<InputState>,
    pub env_input: Entity<TextareaState>,
}

impl ExternalMcpsState {
    pub fn new(window: &mut Window, cx: &mut Context<ModalHost>) -> Self {
        Self {
            editing_index: None,
            editor_open: false,
            transport: "http".to_string(),
            mode: "proxy".to_string(),
            auth_type: "none".to_string(),
            show_headers: false,
            show_oauth_adv: false,
            testing: false,
            test_ok: None,
            test_message: String::new(),
            oauth_busy: false,
            oauth_statuses: HashMap::new(),
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Tripo Studio")),
            id_input: cx.new(|cx| InputState::new(window, cx).placeholder("e.g. tripo")),
            url_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://msapi.tripo3d.ai/mcp")
            }),
            timeout_input: cx.new(|cx| InputState::new(window, cx).placeholder("120")),
            model_input: cx.new(|cx| InputState::new(window, cx).placeholder("Auto-detect")),
            api_key_header_input: cx.new(|cx| InputState::new(window, cx).placeholder("X-API-Key")),
            api_key_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Paste API key or token")
                    .masked(true)
            }),
            headers_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("X-Organization-Id: org_123\nX-Custom-Auth: secret_value")
            }),
            oauth_client_id_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Auto-registered if blank")),
            oauth_client_secret_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Optional")
                    .masked(true)
            }),
            oauth_scope_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Auto-discovered from server metadata")
            }),
            command_input: cx.new(|cx| InputState::new(window, cx).placeholder("uvx")),
            args_input: cx.new(|cx| InputState::new(window, cx).placeholder("blender-mcp")),
            env_input: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder("GITHUB_TOKEN=ghp_...\nAPI_KEY=...")
            }),
        }
    }

    pub fn load_value(
        &mut self,
        idx: Option<usize>,
        val: &Value,
        window: &mut Window,
        cx: &mut Context<ModalHost>,
    ) {
        self.editing_index = idx;
        self.editor_open = true;
        self.test_ok = None;
        self.test_message.clear();
        self.transport = val
            .get("transport")
            .and_then(Value::as_str)
            .unwrap_or("http")
            .to_string();
        self.mode = val
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("proxy")
            .to_string();
        self.auth_type = val
            .get("authType")
            .and_then(Value::as_str)
            .unwrap_or("none")
            .to_string();

        let s = |k: &str| {
            val.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let timeout = val
            .get("timeoutSec")
            .and_then(Value::as_u64)
            .unwrap_or(120)
            .to_string();
        let args_str = val
            .get("args")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| s("args"));
        let headers_str = obj_to_lines(val.get("headers"), ": ");
        let env_str = obj_to_lines(val.get("env"), "=");

        self.show_headers = !headers_str.is_empty();
        self.show_oauth_adv = !s("oauthClientId").is_empty() || !s("oauthScope").is_empty();

        self.name_input
            .update(cx, |i, cx| i.set_value(s("name"), window, cx));
        self.id_input
            .update(cx, |i, cx| i.set_value(s("id"), window, cx));
        self.url_input
            .update(cx, |i, cx| i.set_value(s("url"), window, cx));
        self.timeout_input
            .update(cx, |i, cx| i.set_value(timeout, window, cx));
        self.model_input
            .update(cx, |i, cx| i.set_value(s("model"), window, cx));
        self.api_key_header_input
            .update(cx, |i, cx| i.set_value(s("apiKeyHeader"), window, cx));
        self.api_key_input
            .update(cx, |i, cx| i.set_value(s("apiKey"), window, cx));
        self.headers_input
            .update(cx, |i, cx| i.set_value(headers_str, window, cx));
        self.oauth_client_id_input
            .update(cx, |i, cx| i.set_value(s("oauthClientId"), window, cx));
        self.oauth_client_secret_input
            .update(cx, |i, cx| i.set_value(s("oauthClientSecret"), window, cx));
        self.oauth_scope_input
            .update(cx, |i, cx| i.set_value(s("oauthScope"), window, cx));
        self.command_input
            .update(cx, |i, cx| i.set_value(s("command"), window, cx));
        self.args_input
            .update(cx, |i, cx| i.set_value(args_str, window, cx));
        self.env_input
            .update(cx, |i, cx| i.set_value(env_str, window, cx));
    }

    pub fn build_config_json(&self, enabled: bool, cx: &App) -> Value {
        let name = self.name_input.read(cx).value().trim().to_string();
        let raw_id = self.id_input.read(cx).value().trim().to_string();
        let id = if raw_id.is_empty() {
            slugify(&name)
        } else {
            slugify(&raw_id)
        };
        let timeout = self
            .timeout_input
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .unwrap_or(120)
            .clamp(5, 600);
        let url = self.url_input.read(cx).value().trim().to_string();
        let model = self.model_input.read(cx).value().trim().to_string();
        let api_key_header = self
            .api_key_header_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let api_key = self.api_key_input.read(cx).value().trim().to_string();
        let headers = parse_kv_lines(&self.headers_input.read(cx).value(), ':');
        let oauth_client_id = self
            .oauth_client_id_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let oauth_client_secret = self
            .oauth_client_secret_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let oauth_scope = self.oauth_scope_input.read(cx).value().trim().to_string();
        let command = self.command_input.read(cx).value().trim().to_string();
        let args: Vec<String> = self
            .args_input
            .read(cx)
            .value()
            .split_whitespace()
            .map(String::from)
            .collect();
        let env = parse_kv_lines(&self.env_input.read(cx).value(), '=');

        json!({
            "id": id,
            "name": if name.is_empty() { id.clone() } else { name },
            "transport": self.transport,
            "mode": self.mode,
            "enabled": enabled,
            "url": url,
            "timeoutSec": timeout,
            "authType": self.auth_type,
            "model": model,
            "apiKeyHeader": api_key_header,
            "apiKey": api_key,
            "headers": headers,
            "oauthClientId": oauth_client_id,
            "oauthClientSecret": oauth_client_secret,
            "oauthScope": oauth_scope,
            "command": command,
            "args": args,
            "env": env,
        })
    }
}

pub fn refresh_ext_oauth_statuses(host: Entity<ModalHost>, store: &Entity<AppStore>, cx: &mut App) {
    let urls: Vec<Value> = store
        .read(cx)
        .settings
        .external_mcps
        .iter()
        .filter_map(|m| m.get("url").and_then(Value::as_str))
        .filter(|u| !u.trim().is_empty())
        .map(|u| Value::String(u.to_string()))
        .collect();
    if urls.is_empty() {
        return;
    }
    CoreBridge::global(cx).clone().invoke(
        "latch:get-external-mcp-oauth-statuses",
        vec![Value::Array(urls)],
        cx,
        move |outcome, cx| {
            if let Some(Value::Object(map)) = outcome.response.result {
                let mut parsed = HashMap::new();
                for (k, v) in map {
                    let auth = v
                        .get("authorized")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    parsed.insert(k, auth);
                }
                host.update(cx, |m, cx| {
                    m.ext_mcps.oauth_statuses = parsed;
                    cx.notify();
                });
            }
        },
    );
}

pub fn render_external_mcps_modal(
    em: &ExternalMcpsState,
    open_dd: Option<&str>,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let items = store.read(cx).settings.external_mcps.clone();
    let editor_open = em.editor_open;
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 160.0).max(320.0);

    let presets: [(&str, &str, Value); 7] = [
        (
            "tripo",
            "+ Tripo Studio",
            json!({ "name": "Tripo Studio", "id": "tripo", "transport": "http", "mode": "proxy", "url": "https://msapi.tripo3d.ai/mcp", "authType": "oauth", "timeoutSec": 180 }),
        ),
        (
            "remote-http",
            "+ Remote HTTP MCP",
            json!({ "name": "Remote MCP", "id": "remote_mcp", "transport": "http", "mode": "proxy", "url": "https://", "authType": "bearer", "timeoutSec": 120 }),
        ),
        (
            "llamacpp",
            "+ llama.cpp",
            json!({ "name": "llama.cpp", "id": "llamacpp", "transport": "openai-http", "mode": "direct", "url": local_endpoint(8080, "/v1"), "authType": "none", "timeoutSec": 180 }),
        ),
        (
            "unsloth",
            "+ Unsloth / Strata",
            json!({ "name": "Unsloth / Strata", "id": "unsloth", "transport": "openai-http", "mode": "direct", "url": local_endpoint(8000, "/v1"), "authType": "none", "timeoutSec": 180 }),
        ),
        (
            "ollama",
            "+ Ollama",
            json!({ "name": "Ollama", "id": "ollama", "transport": "openai-http", "mode": "direct", "url": local_endpoint(11434, "/v1"), "authType": "none", "timeoutSec": 180 }),
        ),
        (
            "blender",
            "+ Blender MCP",
            json!({ "name": "Blender MCP", "id": "blender", "transport": "stdio", "mode": "direct", "command": "uvx", "args": ["blender-mcp"], "timeoutSec": 120 }),
        ),
        (
            "custom-stdio",
            "+ Custom Stdio MCP",
            json!({ "name": "Custom Stdio MCP", "id": "custom_mcp", "transport": "stdio", "mode": "proxy", "command": "", "args": [], "timeoutSec": 120 }),
        ),
    ];

    let st_x = store.clone();
    let st_done = store.clone();

    modal_card_frame_viewport(1040.0, viewport, p)
        .child(modal_header_bar(
            "External MCPs & Local LLM Endpoints",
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
                .id("ext-mcps-scroll")
                .w_full()
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.muted)
                        .child("Connect local or remote MCP servers (e.g. Tripo Studio, Blender MCP) or OpenAI-compatible LLM servers (llama.cpp, Unsloth, Ollama, LM Studio) so your web AI client can use them through your single Latch URL."),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .child("Quick Add:"),
                        )
                        .children(presets.into_iter().map(|(key, label, preset_val)| {
                            let h_p = host.clone();
                            action_btn(
                                SharedString::from(format!("ext-preset-{key}")),
                                label,
                                None,
                                BtnVariant::Ghost,
                                false,
                                true,
                                p,
                                move |_, win, cx| {
                                    h_p.update(cx, |m, cx| {
                                        m.open_dropdown = None;
                                        m.ext_mcps.load_value(None, &preset_val, win, cx);
                                        cx.notify();
                                    });
                                },
                            )
                        })),
                )
                .child(if items.is_empty() {
                    div()
                        .w_full()
                        .px(px(16.0))
                        .py(px(18.0))
                        .rounded(px(9.0))
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.border)
                        .text_center()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.muted)
                        .child("No external MCPs or local LLMs configured yet. Pick a Quick Add preset above to connect one.")
                        .into_any_element()
                } else {
                    let mut ordered_indices: Vec<usize> = (0..items.len()).collect();
                    ordered_indices.sort_by_key(|&i| {
                        let enabled = items[i]
                            .get("enabled")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        !enabled
                    });
                    let enabled_count = ordered_indices
                        .iter()
                        .filter(|&&i| {
                            items[i]
                                .get("enabled")
                                .and_then(Value::as_bool)
                                .unwrap_or(true)
                        })
                        .count();
                    let disabled_count = ordered_indices.len().saturating_sub(enabled_count);
                    let show_disabled_divider = enabled_count > 0 && disabled_count > 0;
                    let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
                    let mut rendered_divider = false;
                    for idx in ordered_indices {
                        let is_enabled = items[idx]
                            .get("enabled")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        if show_disabled_divider && !is_enabled && !rendered_divider {
                            rendered_divider = true;
                            rows.push(
                                div()
                                    .pt(px(6.0))
                                    .pb(px(2.0))
                                    .px(px(4.0))
                                    .text_size(gpui_kit::Rems(10.5 / 16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.muted)
                                    .child(format!("Disabled ({disabled_count})"))
                                    .into_any_element(),
                            );
                        }
                        rows.push(
                            render_ext_card(
                                idx,
                                &items[idx],
                                &items,
                                &em.oauth_statuses,
                                host,
                                store,
                                p,
                            )
                            .into_any_element(),
                        );
                    }
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children(rows)
                        .into_any_element()
                })
                .when(editor_open, |this| {
                    this.child(
                        div()
                            .overflow_hidden()
                            .child(render_ext_editor(
                                em,
                                host,
                                store,
                                &items,
                                open_dd,
                                p,
                                cx,
                            ))
                            .with_animation(
                                SharedString::from(format!(
                                    "ext-editor-anim-{:?}",
                                    em.editing_index
                                )),
                                Animation::new(Duration::from_millis(200))
                                    .with_easing(ease_out_quint()),
                                |el, delta| el.opacity(delta).max_h(px(640.0 * delta)),
                            ),
                    )
                }),
        )
        .child(modal_footer_bar(p).child(action_btn(
            "btn-close-ext-mcps",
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

fn render_ext_card(
    idx: usize,
    item: &Value,
    all_items: &[Value],
    oauth_statuses: &HashMap<String, bool>,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Connector")
        .to_string();
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let transport = item
        .get("transport")
        .and_then(Value::as_str)
        .unwrap_or("http")
        .to_string();
    let mode = item
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("proxy")
        .to_string();
    let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let url = item.get("url").and_then(Value::as_str).unwrap_or("");
    let cmd = item.get("command").and_then(Value::as_str).unwrap_or("");
    let target_sub = if transport == "stdio" {
        cmd.to_string()
    } else {
        url.to_string()
    };
    let is_oauth = item
        .get("authType")
        .and_then(Value::as_str)
        .is_some_and(|a| a.eq_ignore_ascii_case("oauth"));
    let oauth_ok = oauth_statuses.get(url).copied().unwrap_or(false);

    let item_edit = item.clone();
    let h_edit = host.clone();
    let mut toggled = all_items.to_vec();
    if let Some(obj) = toggled.get_mut(idx).and_then(Value::as_object_mut) {
        obj.insert("enabled".to_string(), Value::Bool(!enabled));
    }
    let st_tog = store.clone();

    let mut deleted = all_items.to_vec();
    deleted.remove(idx);
    let st_del = store.clone();
    let h_del = host.clone();

    div()
        .id(SharedString::from(format!("ext-card-{idx}")))
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(p.bg)
        .border_1()
        .border_color(p.border)
        .when(!enabled, |this| this.opacity(0.6))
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
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(name),
                        )
                        .child(mini_tag(id, p))
                        .child(mini_tag(format!("{transport} · {mode}"), p))
                        .when(is_oauth, |this| {
                            this.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(if oauth_ok { p.green_soft } else { p.amber_soft })
                                    .text_size(gpui_kit::Rems(10.5 / 16.0))
                                    .text_color(if oauth_ok { p.green } else { p.amber })
                                    .child(if oauth_ok {
                                        "OAuth Connected"
                                    } else {
                                        "OAuth Sign-In Needed"
                                    }),
                            )
                        }),
                )
                .when(!target_sub.is_empty(), |this| {
                    this.child(
                        div()
                            .truncate()
                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                            .text_color(p.muted)
                            .child(target_sub),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(calm_btn(
                    SharedString::from(format!("btn-ext-tog-{idx}")),
                    if enabled { "Disable" } else { "Enable" },
                    None,
                    CalmTone::Default,
                    p,
                    move |_, _, cx| {
                        save_external_mcps_list(
                            toggled.clone(),
                            &st_tog,
                            if enabled {
                                "Connector disabled"
                            } else {
                                "Connector enabled"
                            },
                            cx,
                        );
                    },
                ))
                .child(calm_btn(
                    SharedString::from(format!("btn-ext-edit-{idx}")),
                    "Edit",
                    None,
                    CalmTone::Default,
                    p,
                    move |_, win, cx| {
                        h_edit.update(cx, |m, cx| {
                            m.open_dropdown = None;
                            m.ext_mcps.load_value(Some(idx), &item_edit, win, cx);
                            cx.notify();
                        });
                    },
                ))
                .child(action_btn(
                    SharedString::from(format!("btn-ext-del-{idx}")),
                    "Remove",
                    None,
                    BtnVariant::DangerOutline,
                    false,
                    true,
                    p,
                    move |_, _, cx| {
                        h_del.update(cx, |m, cx| {
                            if m.ext_mcps.editing_index == Some(idx) {
                                m.ext_mcps.editor_open = false;
                                m.ext_mcps.editing_index = None;
                            }
                            cx.notify();
                        });
                        save_external_mcps_list(deleted.clone(), &st_del, "Connector removed", cx);
                    },
                )),
        )
}

fn render_ext_editor(
    em: &ExternalMcpsState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    all_items: &[Value],
    open_dd: Option<&str>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let is_edit = em.editing_index.is_some();
    let is_stdio = em.transport == "stdio";
    let is_openai = em.transport == "openai-http";
    let is_oauth = em.auth_type == "oauth" && em.transport == "http";
    let is_header_auth = em.auth_type == "header";
    let show_api_key = em.auth_type == "bearer" || em.auth_type == "header" || is_openai;

    let cur_url = em.url_input.read(cx).value().trim().to_string();
    let oauth_authorized = em.oauth_statuses.get(&cur_url).copied().unwrap_or(false);

    let transport_lbl = match em.transport.as_str() {
        "openai-http" => "Local LLM (OpenAI HTTP)",
        "stdio" => "Local MCP Process (stdio)",
        _ => "MCP Server (HTTP / Remote / OAuth)",
    };
    let mode_lbl = if em.mode == "direct" {
        "Direct Tools (prefix__toolname)"
    } else {
        "On-Demand Proxy (recommended for remote MCPs)"
    };
    let auth_lbl = match em.auth_type.as_str() {
        "bearer" => "API Key (Bearer Token)",
        "header" => "API Key (Custom Header)",
        "oauth" => "OAuth 2.0 (Browser Sign-In)",
        _ => "No Auth",
    };

    let h_tr_tog = host.clone();
    let h_tr_pick = host.clone();
    let h_md_tog = host.clone();
    let h_md_pick = host.clone();
    let h_au_tog = host.clone();
    let h_au_pick = host.clone();
    let h_hdr_tog = host.clone();
    let h_oa_adv = host.clone();
    let h_oa_auth = host.clone();
    let st_oa_auth = store.clone();
    let h_oa_disc = host.clone();
    let st_oa_disc = store.clone();
    let h_test = host.clone();
    let h_cancel = host.clone();
    let h_save = host.clone();
    let st_save = store.clone();
    let items_save = all_items.to_vec();

    div()
        .w_full()
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(p.bg)
        .border_1()
        .border_color(p.accent_border)
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_size(gpui_kit::Rems(13.0 / 16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(if is_edit {
                    "Edit Connector"
                } else {
                    "Add Connector"
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(form_label("Display Name", p))
                        .child(Input::new(&em.name_input).h(px(32.0))),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(form_label("Tool Prefix ID", p))
                        .child(Input::new(&em.id_input).h(px(32.0))),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(form_label("Connector Type", p))
                        .child(modal_select_dropdown(
                            "btn-ext-transport",
                            "pop-ext-transport",
                            transport_lbl,
                            vec![
                                (
                                    "http".to_string(),
                                    "MCP Server (HTTP / Remote / OAuth)".to_string(),
                                ),
                                (
                                    "openai-http".to_string(),
                                    "Local LLM (OpenAI HTTP)".to_string(),
                                ),
                                (
                                    "stdio".to_string(),
                                    "Local MCP Process (stdio)".to_string(),
                                ),
                            ],
                            open_dd == Some("ext-transport"),
                            false,
                            p,
                            move |_, _, cx| {
                                h_tr_tog.update(cx, |m, cx| {
                                    m.open_dropdown =
                                        if m.open_dropdown.as_deref() == Some("ext-transport") {
                                            None
                                        } else {
                                            Some("ext-transport".to_string())
                                        };
                                    cx.notify();
                                });
                            },
                            move |val, _, cx| {
                                h_tr_pick.update(cx, |m, cx| {
                                    m.ext_mcps.transport = val;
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
                        .child(form_label("Tool Exposure Mode", p))
                        .child(modal_select_dropdown(
                            "btn-ext-mode",
                            "pop-ext-mode",
                            mode_lbl,
                            vec![
                                (
                                    "proxy".to_string(),
                                    "On-Demand Proxy (recommended for remote MCPs)".to_string(),
                                ),
                                (
                                    "direct".to_string(),
                                    "Direct Tools (prefix__toolname)".to_string(),
                                ),
                            ],
                            open_dd == Some("ext-mode"),
                            false,
                            p,
                            move |_, _, cx| {
                                h_md_tog.update(cx, |m, cx| {
                                    m.open_dropdown =
                                        if m.open_dropdown.as_deref() == Some("ext-mode") {
                                            None
                                        } else {
                                            Some("ext-mode".to_string())
                                        };
                                    cx.notify();
                                });
                            },
                            move |val, _, cx| {
                                h_md_pick.update(cx, |m, cx| {
                                    m.ext_mcps.mode = val;
                                    m.open_dropdown = None;
                                    cx.notify();
                                });
                            },
                        )),
                ),
        )
        .when(!is_stdio, |this| {
            this.child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(form_label("Server URL", p))
                            .child(Input::new(&em.url_input).h(px(32.0))),
                    )
                    .child(
                        div()
                            .w(px(110.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(form_label("Timeout (s)", p))
                            .child(Input::new(&em.timeout_input).h(px(32.0))),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .when(!is_openai, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Authentication", p))
                                .child(modal_select_dropdown(
                                    "btn-ext-auth",
                                    "pop-ext-auth",
                                    auth_lbl,
                                    vec![
                                        ("none".to_string(), "No Auth".to_string()),
                                        ("bearer".to_string(), "API Key (Bearer Token)".to_string()),
                                        (
                                            "header".to_string(),
                                            "API Key (Custom Header)".to_string(),
                                        ),
                                        (
                                            "oauth".to_string(),
                                            "OAuth 2.0 (Browser Sign-In)".to_string(),
                                        ),
                                    ],
                                    open_dd == Some("ext-auth"),
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        h_au_tog.update(cx, |m, cx| {
                                            m.open_dropdown =
                                                if m.open_dropdown.as_deref() == Some("ext-auth") {
                                                    None
                                                } else {
                                                    Some("ext-auth".to_string())
                                                };
                                            cx.notify();
                                        });
                                    },
                                    move |val, _, cx| {
                                        h_au_pick.update(cx, |m, cx| {
                                            m.ext_mcps.auth_type = val;
                                            m.open_dropdown = None;
                                            cx.notify();
                                        });
                                    },
                                )),
                        )
                    })
                    .when(is_openai, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Model Name (optional)", p))
                                .child(Input::new(&em.model_input).h(px(32.0))),
                        )
                    })
                    .when(is_header_auth, |row| {
                        row.child(
                            div()
                                .w(px(160.0))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("Header Name", p))
                                .child(Input::new(&em.api_key_header_input).h(px(32.0))),
                        )
                    })
                    .when(show_api_key, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(form_label("API Key / Bearer Token", p))
                                .child(Input::new(&em.api_key_input).h(px(32.0)).mask_toggle()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("toggle-ext-headers")
                            .cursor_pointer()
                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                            .text_color(p.muted)
                            .hover(move |s| s.text_color(p.text))
                            .on_click(move |_, _, cx| {
                                h_hdr_tog.update(cx, |m, cx| {
                                    m.ext_mcps.show_headers = !m.ext_mcps.show_headers;
                                    cx.notify();
                                });
                            })
                            .child(if em.show_headers {
                                "▾ Custom HTTP Headers (Header: Value per line)"
                            } else {
                                "▸ Custom HTTP Headers (optional)"
                            }),
                    )
                    .when(em.show_headers, |col| {
                        col.child(
                            div()
                                .w_full()
                                .h(px(64.0))
                                .rounded(px(7.0))
                                .bg(p.input_bg)
                                .border_1()
                                .border_color(p.border_strong)
                                .overflow_hidden()
                                .child(
                                    Textarea::new(&em.headers_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .size_full()
                                        .p(px(7.0))
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.text),
                                ),
                        )
                    }),
            )
            .when(is_oauth, |col| {
                let url_disc = cur_url.clone();
                col.child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child("OAuth 2.0 Sign-In"),
                                        )
                                        .child(form_hint(
                                            if oauth_authorized {
                                                "Authorized via OAuth 2.0."
                                            } else {
                                                "Not signed in yet. Click Authorize to sign in via your browser."
                                            },
                                            p,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(oauth_authorized, |b| {
                                            b.child(action_btn(
                                                "btn-disc-ext-oauth",
                                                "Disconnect",
                                                None,
                                                BtnVariant::Ghost,
                                                em.oauth_busy,
                                                true,
                                                p,
                                                move |_, _, cx| {
                                                    let h_cb = h_oa_disc.clone();
                                                    let st_cb = st_oa_disc.clone();
                                                    let u = url_disc.clone();
                                                    CoreBridge::global(cx).clone().invoke(
                                                        "latch:disconnect-external-mcp-oauth",
                                                        vec![Value::String(u.clone())],
                                                        cx,
                                                        move |_, cx| {
                                                            h_cb.update(cx, |m, cx| {
                                                                m.ext_mcps
                                                                    .oauth_statuses
                                                                    .insert(u, false);
                                                                cx.notify();
                                                            });
                                                            st_cb.update(cx, |s, cx| {
                                                                s.push_toast(
                                                                    "Disconnected OAuth session",
                                                                    ToastKind::Info,
                                                                    cx,
                                                                );
                                                            });
                                                        },
                                                    );
                                                },
                                            ))
                                        })
                                        .child(action_btn(
                                            "btn-auth-ext-oauth",
                                            if em.oauth_busy {
                                                "Authorizing…"
                                            } else {
                                                "Authorize (Browser Sign-In)"
                                            },
                                            None,
                                            BtnVariant::Primary,
                                            em.oauth_busy,
                                            true,
                                            p,
                                            move |_, _, cx| {
                                                let cfg = h_oa_auth
                                                    .read(cx)
                                                    .ext_mcps
                                                    .build_config_json(true, cx);
                                                let url_key = cfg
                                                    .get("url")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string();
                                                h_oa_auth.update(cx, |m, cx| {
                                                    m.ext_mcps.oauth_busy = true;
                                                    cx.notify();
                                                });
                                                let h_cb = h_oa_auth.clone();
                                                let st_cb = st_oa_auth.clone();
                                                CoreBridge::global(cx).clone().invoke(
                                                    "latch:authorize-external-mcp",
                                                    vec![cfg],
                                                    cx,
                                                    move |outcome, cx| {
                                                        h_cb.update(cx, |m, cx| {
                                                            m.ext_mcps.oauth_busy = false;
                                                            if outcome.response.ok {
                                                                m.ext_mcps
                                                                    .oauth_statuses
                                                                    .insert(url_key, true);
                                                            }
                                                            cx.notify();
                                                        });
                                                        st_cb.update(cx, |s, cx| {
                                                            if outcome.response.ok {
                                                                s.push_toast(
                                                                    "OAuth sign-in complete",
                                                                    ToastKind::Success,
                                                                    cx,
                                                                );
                                                            } else {
                                                                let err = outcome
                                                                    .response
                                                                    .error
                                                                    .unwrap_or_else(|| {
                                                                        "OAuth failed".into()
                                                                    });
                                                                s.push_toast(
                                                                    err,
                                                                    ToastKind::Error,
                                                                    cx,
                                                                );
                                                            }
                                                        });
                                                    },
                                                );
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .id("toggle-ext-oauth-adv")
                                .cursor_pointer()
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .hover(move |s| s.text_color(p.text))
                                .on_click(move |_, _, cx| {
                                    h_oa_adv.update(cx, |m, cx| {
                                        m.ext_mcps.show_oauth_adv = !m.ext_mcps.show_oauth_adv;
                                        cx.notify();
                                    });
                                })
                                .child(if em.show_oauth_adv {
                                    "▾ Advanced OAuth (Client ID / Secret / Scopes)"
                                } else {
                                    "▸ Advanced OAuth (optional — Dynamic Client Registration by default)"
                                }),
                        )
                        .when(em.show_oauth_adv, |adv| {
                            adv.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(form_label("Client ID (optional)", p))
                                            .child(
                                                Input::new(&em.oauth_client_id_input).h(px(30.0)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(form_label("Client Secret (optional)", p))
                                            .child(
                                                Input::new(&em.oauth_client_secret_input)
                                                    .h(px(30.0))
                                                    .mask_toggle(),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(form_label("Scopes (optional)", p))
                                    .child(Input::new(&em.oauth_scope_input).h(px(30.0))),
                            )
                        }),
                )
            })
        })
        .when(is_stdio, |this| {
            this.child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(180.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(form_label("Command", p))
                            .child(Input::new(&em.command_input).h(px(32.0))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(form_label("Arguments", p))
                            .child(Input::new(&em.args_input).h(px(32.0))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(form_label(
                        "Environment Variables / API Keys (KEY=VALUE per line)",
                        p,
                    ))
                    .child(
                        div()
                            .w_full()
                            .h(px(74.0))
                            .rounded(px(7.0))
                            .bg(p.input_bg)
                            .border_1()
                            .border_color(p.border_strong)
                            .overflow_hidden()
                            .child(
                                Textarea::new(&em.env_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .size_full()
                                    .p(px(7.0))
                                    .text_size(gpui_kit::Rems(11.5 / 16.0))
                                    .text_color(p.text),
                            ),
                    ),
            )
        })
        .when(!em.test_message.is_empty(), |this| {
            let ok = em.test_ok.unwrap_or(false);
            this.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(if ok { p.green_soft } else { p.red_soft })
                    .border_1()
                    .border_color(if ok { p.green_border } else { p.red_border })
                    .text_size(gpui_kit::Rems(12.0 / 16.0))
                    .text_color(if ok { p.green } else { p.red })
                    .child(em.test_message.clone()),
            )
        })
        .child(
            div()
                .mt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(action_btn(
                    "btn-test-ext-mcp",
                    if em.testing {
                        "Testing…"
                    } else {
                        "Test Connection"
                    },
                    None,
                    BtnVariant::Secondary,
                    em.testing,
                    true,
                    p,
                    move |_, _, cx| {
                        let cfg = h_test.read(cx).ext_mcps.build_config_json(true, cx);
                        h_test.update(cx, |m, cx| {
                            m.ext_mcps.testing = true;
                            m.ext_mcps.test_message.clear();
                            cx.notify();
                        });
                        let h_cb = h_test.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:test-external-mcp",
                            vec![cfg],
                            cx,
                            move |outcome, cx| {
                                let (ok, msg) = if let Some(v) = outcome.response.result {
                                    let is_ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
                                    if is_ok {
                                        let count = v
                                            .get("toolCount")
                                            .or_else(|| v.get("tools"))
                                            .and_then(|x| {
                                                x.as_u64()
                                                    .or_else(|| x.as_array().map(|a| a.len() as u64))
                                            })
                                            .unwrap_or(0);
                                        let detail = v
                                            .get("message")
                                            .and_then(Value::as_str)
                                            .map(String::from)
                                            .unwrap_or_else(|| {
                                                format!("Connected successfully ({count} tool(s) discovered)")
                                            });
                                        (true, detail)
                                    } else {
                                        let err = v
                                            .get("error")
                                            .and_then(Value::as_str)
                                            .unwrap_or("Connection test failed")
                                            .to_string();
                                        (false, err)
                                    }
                                } else {
                                    (
                                        false,
                                        outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Connection test failed".into()),
                                    )
                                };
                                h_cb.update(cx, |m, cx| {
                                    m.ext_mcps.testing = false;
                                    m.ext_mcps.test_ok = Some(ok);
                                    m.ext_mcps.test_message = msg;
                                    cx.notify();
                                });
                            },
                        );
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_btn(
                            "btn-cancel-ext-edit",
                            "Cancel",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                h_cancel.update(cx, |m, cx| {
                                    m.ext_mcps.editor_open = false;
                                    m.ext_mcps.editing_index = None;
                                    m.open_dropdown = None;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-save-ext-edit",
                            "Save Connector",
                            Some(IconName::Check),
                            BtnVariant::Primary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                let (edit_idx, cfg) = {
                                    let m = h_save.read(cx);
                                    let existing_enabled = m
                                        .ext_mcps
                                        .editing_index
                                        .and_then(|i| items_save.get(i))
                                        .and_then(|v| v.get("enabled"))
                                        .and_then(Value::as_bool)
                                        .unwrap_or(true);
                                    (
                                        m.ext_mcps.editing_index,
                                        m.ext_mcps.build_config_json(existing_enabled, cx),
                                    )
                                };
                                let mut next = items_save.clone();
                                if let Some(i) = edit_idx {
                                    if i < next.len() {
                                        next[i] = cfg;
                                    } else {
                                        next.push(cfg);
                                    }
                                } else {
                                    next.push(cfg);
                                }
                                h_save.update(cx, |m, cx| {
                                    m.ext_mcps.editor_open = false;
                                    m.ext_mcps.editing_index = None;
                                    m.open_dropdown = None;
                                    cx.notify();
                                });
                                save_external_mcps_list(next, &st_save, "Connector saved", cx);
                            },
                        )),
                ),
        )
}

fn save_external_mcps_list(
    list: Vec<Value>,
    store: &Entity<AppStore>,
    toast: &'static str,
    cx: &mut App,
) {
    let st_cb = store.clone();
    CoreBridge::global(cx).clone().invoke(
        "latch:update-settings",
        vec![json!({ "patch": { "externalMcps": list } })],
        cx,
        move |outcome, cx| {
            st_cb.update(cx, |s, cx| {
                if let Some(res) = outcome.response.result {
                    s.apply_settings_patch(&res, cx);
                }
                if outcome.response.ok {
                    s.push_toast(toast, ToastKind::Success, cx);
                } else {
                    s.push_toast("Failed to update external MCPs", ToastKind::Error, cx);
                }
            });
        },
    );
}

fn mini_tag(text: String, p: LatchPalette) -> impl IntoElement {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(p.surface_2)
        .border_1()
        .border_color(p.border)
        .text_size(gpui_kit::Rems(10.5 / 16.0))
        .text_color(p.muted)
        .child(text)
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for ch in s.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '_' || ch == '-' || ch == ' ') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "ext_mcp".to_string()
    } else {
        trimmed
    }
}

fn obj_to_lines(v: Option<&Value>, sep: &str) -> String {
    let Some(Value::Object(map)) = v else {
        return String::new();
    };
    let mut lines: Vec<String> = map
        .iter()
        .filter_map(|(k, val)| val.as_str().map(|s| format!("{k}{sep}{s}")))
        .collect();
    lines.sort();
    lines.join("\n")
}

fn parse_kv_lines(raw: &str, sep: char) -> Value {
    let mut map = Map::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(sep) {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), Value::String(val.to_string()));
            }
        }
    }
    Value::Object(map)
}
