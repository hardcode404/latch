pub mod assets;
pub mod dispatcher;
pub mod ext_sync;
pub mod instances;
pub mod lan_server;
pub mod notifier;
pub mod power;
pub mod storage;
pub mod tunnels;

pub use assets::{AssetResponse, AssetResolver};
pub use dispatcher::{CoreAction, CoreState, DispatchOutcome};
pub use ext_sync::{
    detect_chromium_browsers, discover_source_extension_dir, get_chrome_extension_info,
    open_browser_extensions_page, sync_chrome_extension,
};
pub use instances::{
    CoreEvent, EventSink, InstanceConfig, InstanceManager, StorageHygieneReport,
};
pub use lan_server::{hash_password, verify_password, LanControlHandle};
pub use notifier::{
    sanitize_browser_process, sanitize_kind, sanitize_preset, NotifierHandle, NotifierUiCommand,
    NotifyRequest, DEFAULT_NOTIFIER_PORT,
};
pub use power::{execute_system_power_action, get_power_command_spec, normalize_power_action};
pub use storage::{migrate_legacy_home_if_needed, MigrationReport};
pub use tunnels::{
    build_tailscale_funnel_args, build_tailscale_funnel_off_args, build_tailscale_public_url,
    build_tailscale_public_url_with_path, cleanup_stale_tailscale_funnel_paths,
    compute_tunnel_backoff_ms, ensure_cloudflared_binary, extract_tailscale_action_url,
    extract_trycloudflare_url, find_cloudflared_binary, find_stale_tailscale_paths,
    find_tailscale_binary, generate_random_tailscale_path, get_tailscale_status,
    rotate_tailscale_hostname, sanitize_tailscale_hostname, sanitize_tailscale_path, ActiveTunnel,
    TAILSCALE_HTTPS_PORTS,
};
