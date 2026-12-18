#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod audio;
mod bridge;
mod modals;
mod state;
mod theme;
mod tray;
mod views;
mod win32_overlay;
mod windows;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui_kit::{AppContext, QuitMode};
use latch_core::{
    discover_source_extension_dir, sync_chrome_extension, AssetResolver, CoreEvent, CoreState,
    InstanceManager, LanControlHandle, NotifierHandle, NotifierUiCommand, NotifyRequest,
    DEFAULT_NOTIFIER_PORT,
};
use serde_json::json;

use crate::assets::{default_brand_icon_data_uri, LatchAssets};
use crate::audio::AudioEngine;
use crate::bridge::{BridgeEvent, CoreBridge};
use crate::state::{ActiveModal, AppStore};
use crate::theme::apply_latch_theme;
use crate::tray::TrayController;
use crate::windows::main_window::register_keybindings;
use crate::windows::toast_window::{
    handle_dismiss_desktop_toast, handle_show_desktop_toast, ToastOverlayState,
};

fn parse_u16_flag(args: &[String], flag: &str) -> Option<u16> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .and_then(|v| v.parse::<u16>().ok())
}

fn parse_string_flag(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .cloned()
}

fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();

    if cli_args.first().map(String::as_str) == Some("--mcp-server") {
        let code = latch_mcp::run_mcp_server_cli(&cli_args[1..]);
        std::process::exit(code);
    }

    let smoke_test = cli_args.iter().any(|a| a == "--smoke-test");
    let capture_audit_dir = parse_string_flag(&cli_args, "--capture-audit").map(PathBuf::from);
    let is_audit_mode = capture_audit_dir.is_some();
    let demo_toast = cli_args.iter().any(|a| a == "--demo-toast");
    let start_in_tray = cli_args.iter().any(|a| a == "--start-in-tray");
    let no_auto_resume = cli_args.iter().any(|a| a == "--no-auto-resume") || is_audit_mode;
    let allow_multiple = cli_args.iter().any(|a| a == "--allow-multiple") || is_audit_mode;
    let notifier_target_port = parse_u16_flag(&cli_args, "--notifier-port")
        .unwrap_or(if smoke_test || is_audit_mode {
            0
        } else {
            DEFAULT_NOTIFIER_PORT
        });

    let mut _single_instance: Option<win32_overlay::SingleInstanceGuard> =
        if !smoke_test && !allow_multiple {
            match win32_overlay::acquire_single_instance("Local\\LatchDesktopSingleton") {
                Some(guard) => Some(guard),
                None => std::process::exit(0),
            }
        } else {
            None
        };

    let started_at = Instant::now();
    let resolver = Arc::new(AssetResolver::discover());
    let default_icon = default_brand_icon_data_uri(&resolver);
    let ext_source_dir = discover_source_extension_dir(resolver.disk_root());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start tokio runtime");

    let (evt_tx, mut evt_rx) = tokio::sync::mpsc::unbounded_channel::<BridgeEvent>();

    if let Some(guard) = _single_instance.as_mut() {
        let tx = evt_tx.clone();
        guard.start_show_listener(move || {
            let _ = tx.send(BridgeEvent::TrayShow);
        });
    }

    let smoke_home_dir = if smoke_test {
        let dir = std::env::temp_dir().join(format!("latch-smoke-home-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Some(dir)
    } else {
        None
    };

    let tx_core = evt_tx.clone();
    let lan_event_sink: Arc<OnceLock<LanControlHandle>> = Arc::new(OnceLock::new());
    let lan_sink_cb = Arc::clone(&lan_event_sink);
    let instance_manager = InstanceManager::new(
        rt.handle().clone(),
        smoke_home_dir.clone(),
        resolver.disk_root(),
        default_icon,
        Some(Arc::new(move |evt| {
            if let Some(lan) = lan_sink_cb.get() {
                lan.broadcast_core_event(&evt);
            }
            let _ = tx_core.send(BridgeEvent::Core(evt));
        })),
    );

    let lan_control = LanControlHandle::new(
        rt.handle().clone(),
        instance_manager.clone(),
        Arc::clone(&resolver),
        None,
    );
    let _ = lan_event_sink.set(lan_control.clone());
    let core = CoreState::new(
        instance_manager.clone(),
        Some(lan_control.clone()),
        ext_source_dir.clone(),
    );

    if !smoke_test && !is_audit_mode {
        let _ = sync_chrome_extension(instance_manager.latch_home(), ext_source_dir.as_deref());
        let _ = rt.block_on(lan_control.sync_from_settings());
    }

    let tx_notifier = evt_tx.clone();
    let (notifier, notifier_port, notifier_shutdown) = rt
        .block_on(NotifierHandle::start(
            notifier_target_port,
            instance_manager.get_settings_struct(),
            Some(Arc::new(move |cmd| {
                let _ = tx_notifier.send(BridgeEvent::Notifier(cmd));
            })),
        ))
        .expect("failed to start desktop notifier HTTP server");
    instance_manager.set_notifier(notifier.clone());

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
        let tx = evt_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            let _ = tx.send(BridgeEvent::TrayTestToast);
        });
    }

    let initial_settings = instance_manager.get_settings_struct();
    let initial_instances = instance_manager.list_instances();
    let initial_archived = instance_manager.list_archived_conversations();
    let latch_home = instance_manager.latch_home().to_path_buf();
    let rt_handle = rt.handle().clone();
    let assets_source = LatchAssets::new(Arc::clone(&resolver));

    let mgr_for_post_exit = instance_manager.clone();
    let notifier_shutdown_slot = Arc::new(Mutex::new(Some(notifier_shutdown)));
    let notifier_shutdown_for_app = Arc::clone(&notifier_shutdown_slot);
    let tray_tx = evt_tx.clone();
    let assets_global = assets_source.clone();

    gpui_kit::application()
        .with_assets(assets_source)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            register_keybindings(cx);
            cx.set_global(assets_global);
            let is_dark = apply_latch_theme(&initial_settings.theme, None, cx);

            // Create native system tray icon on the GUI thread so OS messages are pumped cleanly.
            let tray_slot: Rc<RefCell<Option<TrayController>>> =
                Rc::new(RefCell::new(if !smoke_test
                    && (start_in_tray || initial_settings.minimize_to_tray)
                {
                    TrayController::create(&resolver, &initial_settings.brand_title, tray_tx.clone())
                } else {
                    None
                }));
            let has_tray = tray_slot.borrow().is_some();

            let store = cx.new(|_| {
                AppStore::new(
                    latch_home.clone(),
                    initial_settings.clone(),
                    initial_instances,
                    initial_archived,
                    is_dark,
                )
            });

            let toast_state = cx.new(|_| ToastOverlayState::new(smoke_test));
            let audio = AudioEngine::start(smoke_test);

            let bridge = CoreBridge {
                core: core.clone(),
                notifier: notifier.clone(),
                notifier_port,
                assets: Arc::clone(&resolver),
                rt: rt_handle.clone(),
                store: store.clone(),
                toast_state,
                audio: audio.clone(),
                has_tray_flag: Arc::new(AtomicBool::new(has_tray)),
                quitting_flag: Arc::new(AtomicBool::new(false)),
                main_window_opening: Arc::new(AtomicBool::new(false)),
                main_window: Arc::new(Mutex::new(None)),
                saved_main_bounds: Arc::new(Mutex::new(None)),
                toast_window: Arc::new(Mutex::new(None)),
            };
            cx.set_global(bridge.clone());

            // Fast non-blocking cleanup on GPUI quit; full Tokio instance/tunnel shutdown runs
            // immediately after `application().run()` returns so GPUI's 200ms timeout never cuts it short.
            let shutdown_slot_q = Arc::clone(&notifier_shutdown_for_app);
            let tray_slot_q = Rc::clone(&tray_slot);
            let audio_q = audio.clone();
            let bridge_q = bridge.clone();
            cx.on_app_quit(move |_| {
                bridge_q.mark_quitting();
                audio_q.shutdown();
                let _ = tray_slot_q.borrow_mut().take();
                if let Ok(mut g) = shutdown_slot_q.lock() {
                    if let Some(tx) = g.take() {
                        let _ = tx.send(());
                    }
                }
                async {}
            })
            .detach();

            // Forward CoreEvent, NotifierUiCommand, and System Tray events into GPUI's foreground loop.
            let bridge_pump = bridge.clone();
            let tray_slot_pump = Rc::clone(&tray_slot);
            cx.spawn(async move |cx| {
                while let Some(ev) = evt_rx.recv().await {
                    cx.update(|cx| match ev {
                        BridgeEvent::Core(core_evt) => {
                            let need_intel_refresh = match &core_evt {
                                CoreEvent::InstanceUpdated(val) => {
                                    let snap = bridge_pump.store.read(cx);
                                    let sel_id = snap.selected_instance_id.as_deref();
                                    let upd_id = val.get("id").and_then(|v| v.as_str());
                                    if sel_id.is_some() && sel_id == upd_id {
                                        if let Some(prev) = snap.selected_instance() {
                                            let next_folders: Vec<String> = val
                                                .get("folders")
                                                .and_then(|v| v.as_array())
                                                .map(|a| {
                                                    a.iter()
                                                        .filter_map(|x| x.as_str().map(String::from))
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            let next_disabled: Vec<String> = val
                                                .get("disabledFolders")
                                                .and_then(|v| v.as_array())
                                                .map(|a| {
                                                    a.iter()
                                                        .filter_map(|x| x.as_str().map(String::from))
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            let next_dir = val
                                                .get("projectDir")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("");
                                            prev.folders != next_folders
                                                || prev.disabled_folders != next_disabled
                                                || !prev.project_dir.eq_ignore_ascii_case(next_dir)
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                }
                                _ => false,
                            };
                            bridge_pump
                                .store
                                .update(cx, |s, cx| s.apply_core_event(core_evt, cx));
                            if need_intel_refresh {
                                bridge_pump.refresh_intel_for_current(cx);
                            }
                        }
                        BridgeEvent::Notifier(cmd) => match cmd {
                            NotifierUiCommand::ShowToast(payload) => {
                                handle_show_desktop_toast(*payload, cx);
                            }
                            NotifierUiCommand::FocusBrowserWindow {
                                browser_process,
                                tab_title,
                                platform,
                            } => {
                                #[cfg(target_os = "windows")]
                                {
                                    let _ = win32_overlay::focus_browser_window(
                                        &browser_process,
                                        &tab_title,
                                        &platform,
                                    );
                                }
                                #[cfg(not(target_os = "windows"))]
                                let _ = (browser_process, tab_title, platform);
                            }
                            NotifierUiCommand::FocusInternalApproval { instance_id, .. } => {
                                bridge_pump.store.update(cx, |s, cx| {
                                    s.selected_instance_id = Some(instance_id);
                                    s.show_archive_view = false;
                                    cx.notify();
                                });
                                bridge_pump.show_main_window(cx);
                            }
                            NotifierUiCommand::FocusMainWindow => {
                                bridge_pump.show_main_window(cx);
                            }
                            NotifierUiCommand::DismissToast(id) => {
                                handle_dismiss_desktop_toast(&id, cx);
                            }
                        },
                        BridgeEvent::TrayShow => {
                            bridge_pump.show_main_window(cx);
                        }
                        BridgeEvent::TrayTestToast => {
                            let notifier_t = bridge_pump.notifier.clone();
                            let settings = bridge_pump.core.instances().get_settings_struct();
                            bridge_pump.rt.spawn(async move {
                                let _ = notifier_t
                                    .notify(NotifyRequest {
                                        kind: Some("approval".to_string()),
                                        platform: Some("Latch".to_string()),
                                        badge: Some("TEST".to_string()),
                                        title: Some("Latch Native Desktop Toast".to_string()),
                                        message: Some(
                                            "Desktop notification check from the Latch system tray."
                                                .to_string(),
                                        ),
                                        cta_text: Some("Open Latch".to_string()),
                                        sound_preset: Some(settings.desktop_notification_preset),
                                        sound_enabled: Some(settings.desktop_notification_sound),
                                        volume: Some(settings.desktop_notification_volume as f64),
                                        focus_main_window: Some(true),
                                        force: Some(true),
                                        ..NotifyRequest::default()
                                    });
                            });
                        }
                        BridgeEvent::TrayQuit => {
                            let _ = tray_slot_pump.borrow_mut().take();
                            bridge_pump.request_app_quit(cx);
                        }
                        BridgeEvent::SmokeTimeout => {}
                    });
                }
            })
            .detach();

            // Keep tray tooltip in sync when brand_title updates.
            let tray_slot_obs = Rc::clone(&tray_slot);
            let store_obs = store.clone();
            cx.observe(&store_obs, move |s, cx| {
                let title = s.read(cx).brand_title().to_string();
                let want_tray = s.read(cx).settings.minimize_to_tray;
                let mut g = tray_slot_obs.borrow_mut();
                if let Some(t) = g.as_ref() {
                    t.update_brand_title(&title);
                } else if want_tray && !smoke_test {
                    if let Some(created) =
                        TrayController::create(&CoreBridge::global(cx).assets, &title, tray_tx.clone())
                    {
                        CoreBridge::global(cx)
                            .has_tray_flag
                            .store(true, Ordering::Relaxed);
                        *g = Some(created);
                    }
                }
            })
            .detach();

            let smoke_home_cleanup = smoke_home_dir.clone();

            // When starting minimized to tray (and not in smoke/audit mode), defer creating the
            // main GPUI window until the user clicks the tray icon so idle RAM stays minimal.
            if !start_in_tray || smoke_test || is_audit_mode {
                bridge.open_main_window(!smoke_test && !start_in_tray, cx);
            } else {
                #[cfg(target_os = "windows")]
                win32_overlay::trim_process_working_set();
            }

            if let Some(out_dir) = capture_audit_dir {
                let bridge_audit = bridge.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(900))
                        .await;
                    let _ = std::fs::create_dir_all(&out_dir);

                    let shots: [(&str, Option<ActiveModal>); 8] = [
                        ("01_main.png", None),
                        (
                            "02_settings_branding.png",
                            Some(ActiveModal::Settings {
                                tab: "branding".to_string(),
                            }),
                        ),
                        (
                            "03_settings_instructions.png",
                            Some(ActiveModal::Settings {
                                tab: "instructions".to_string(),
                            }),
                        ),
                        (
                            "04_settings_context.png",
                            Some(ActiveModal::Settings {
                                tab: "context".to_string(),
                            }),
                        ),
                        (
                            "05_settings_general.png",
                            Some(ActiveModal::Settings {
                                tab: "general".to_string(),
                            }),
                        ),
                        (
                            "06_settings_lan.png",
                            Some(ActiveModal::Settings {
                                tab: "lan".to_string(),
                            }),
                        ),
                        (
                            "07_settings_browser.png",
                            Some(ActiveModal::Settings {
                                tab: "browser".to_string(),
                            }),
                        ),
                        ("08_external_mcps.png", Some(ActiveModal::ExternalMcps)),
                    ];

                    for (fname, modal_opt) in shots {
                        cx.update(|cx| {
                            bridge_audit.store.update(cx, |s, cx| {
                                if let Some(m) = modal_opt {
                                    s.open_modal(m, cx);
                                } else {
                                    s.close_modal(cx);
                                }
                            });
                        });
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        let target = out_dir.join(fname);
                        cx.update(|cx| {
                            if let Some(handle) = bridge_audit.get_main_window() {
                                let _ = handle.update(cx, |_, win, _| {
                                    if let Some(hwnd) = crate::theme::raw_hwnd(win) {
                                        let _ = win32_overlay::capture_window_png(hwnd, &target);
                                    }
                                });
                            }
                        });
                    }

                    cx.update(|cx| bridge_audit.request_app_quit(cx));
                })
                .detach();
            }

            if smoke_test {
                let bridge_smoke = bridge.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;

                    // Exercise native toast overlay stack + muted pure-Rust PCM synth end-to-end.
                    let notify_res = bridge_smoke.notifier.notify(NotifyRequest {
                        kind: Some("approval".to_string()),
                        platform: Some("Latch".to_string()),
                        badge: Some("SMOKE".to_string()),
                        title: Some("Smoke Test Toast".to_string()),
                        message: Some("Verifying native toast pipeline and audio synth.".to_string()),
                        sound_preset: Some("marimba".to_string()),
                        sound_enabled: Some(true),
                        volume: Some(65.0),
                        force: Some(true),
                        ..NotifyRequest::default()
                    });
                    let toast_id = notify_res
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let render_outcome = {
                        let n = bridge_smoke.notifier.clone();
                        let tid = toast_id.clone();
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        bridge_smoke.rt.spawn(async move {
                            let res = n.wait_for_rendered(&tid, "").await;
                            let _ = tx.send(res);
                        });
                        rx.await.ok()
                    };
                    let toast_ok = render_outcome
                        .as_ref()
                        .map(|r| r.rendered)
                        .unwrap_or(false);
                    let sound_status = render_outcome
                        .as_ref()
                        .and_then(|r| r.sound_status.clone())
                        .unwrap_or_else(|| "missing".to_string());
                    let _ = bridge_smoke.notifier.dismiss(&toast_id);

                    let working_set_mb = win32_overlay::process_working_set_mb();
                    let report = json!({
                        "ok": toast_ok,
                        "renderer": "gpui",
                        "phase": 9,
                        "notifierPort": notifier_port,
                        "toastRendered": toast_ok,
                        "soundStatus": sound_status,
                        "workingSetMb": working_set_mb,
                        "startupMs": started_at.elapsed().as_millis() as u64,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    );
                    if let Some(dir) = smoke_home_cleanup {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                    if !toast_ok {
                        std::process::exit(1);
                    }
                    cx.update(|cx| bridge_smoke.request_app_quit(cx));
                })
                .detach();
            }
        });

    // Cleanly stop all MCP servers, tunnels, LAN control, and background tasks on Tokio,
    // then release the single-instance guard and force-exit so no lingering OS/audio thread
    // can keep Latch.exe alive in Task Manager.
    rt.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(3), mgr_for_post_exit.shutdown()).await;
    });
    if let Ok(mut g) = notifier_shutdown_slot.lock() {
        if let Some(tx) = g.take() {
            let _ = tx.send(());
        }
    }
    rt.shutdown_timeout(Duration::from_millis(400));
    drop(_single_instance);
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn palette_tokens_preserve_dark_and_light_modes() {
        let dark = theme::LatchPalette::dark();
        let light = theme::LatchPalette::light();
        assert!(dark.is_dark);
        assert!(!light.is_dark);
        assert_ne!(dark.bg, light.bg);
        assert_ne!(dark.selected_bg, light.selected_bg);
    }

    #[::core::prelude::v1::test]
    fn layout_prefs_clamp_to_valid_bounds() {
        let prefs = state::persistence::UiLayoutPrefs {
            left_width: 10.0,
            right_width: 9999.0,
            left_open: true,
            right_open: true,
        }
        .clamped();
        assert_eq!(prefs.left_width, state::persistence::MIN_LEFT_WIDTH);
        assert_eq!(prefs.right_width, state::persistence::MAX_RIGHT_WIDTH);
    }

    #[::core::prelude::v1::test]
    fn instance_view_accepts_null_command_and_log_fields() {
        let payload = json!({
            "id": "inst-1",
            "name": "Demo",
            "logs": [
                { "seq": null, "ts": null, "source": "system", "level": "info", "message": "hi" }
            ],
            "commands": [
                {
                    "id": "cmd-1",
                    "command": "npm run dev",
                    "cwd": "D:/proj",
                    "status": "running",
                    "startTime": null,
                    "endTime": null,
                    "code": null,
                    "output": null,
                    "outputLength": null,
                    "outputTruncated": null
                }
            ]
        });
        let parsed = state::models::InstanceView::from_value(payload)
            .expect("InstanceView must deserialize commands with null endTime/startTime");
        assert_eq!(parsed.commands.len(), 1);
        assert_eq!(parsed.commands[0].ended_at, 0);
        assert_eq!(parsed.commands[0].started_at, 0);
        assert!(parsed.commands[0].is_running());
        assert_eq!(parsed.logs.len(), 1);
        assert_eq!(parsed.logs[0].ts, 0);
    }
}
