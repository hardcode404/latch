pub mod browser_tools;
pub mod context;
pub mod intel;
pub mod jobs;
pub mod mcp_hub;
pub mod mcp_oauth;
pub mod policy;
pub mod sandbox;
pub mod state;
pub mod tools;
pub mod transport;

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use latch_protocol::{ParentControlMsg, ServerControlMsg};

use crate::sandbox::{prune_trash_dir, unix_ms, TRASH_MAX_AGE_MS, TRASH_MAX_BYTES};
use crate::state::McpState;

/// Parsed CLI configuration mirroring `secure-folder-mcp/server.js`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerConfig {
    pub root_dir: Option<String>,
    pub http_port: Option<u16>,
    pub control_stdio: bool,
    pub auth_token: Option<String>,
    pub no_auth: bool,
    pub read_only: bool,
    pub allow_env: bool,
    pub disable_shell: bool,
    pub approval_mode: String,
    pub context_budget: Option<u64>,
}

impl McpServerConfig {
    pub fn parse_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let argv: Vec<String> = args.into_iter().map(Into::into).collect();
        let mut cfg = Self {
            approval_mode: "default".to_string(),
            ..Self::default()
        };
        let mut i = 0;
        while i < argv.len() {
            let arg = argv[i].as_str();
            match arg {
                "--read-only" => cfg.read_only = true,
                "--allow-env" => cfg.allow_env = true,
                "--no-auth" => cfg.no_auth = true,
                "--disable-shell" => cfg.disable_shell = true,
                "--control-stdio" => cfg.control_stdio = true,
                "--http" => {
                    i += 1;
                    cfg.http_port = argv
                        .get(i)
                        .and_then(|v| v.parse::<u16>().ok())
                        .or(Some(3000));
                }
                "--token" => {
                    i += 1;
                    cfg.auth_token = argv.get(i).cloned().filter(|s| !s.is_empty());
                }
                "--approval-mode" => {
                    i += 1;
                    if let Some(m) = argv.get(i) {
                        cfg.approval_mode = m.clone();
                    }
                }
                "--context-budget" => {
                    i += 1;
                    cfg.context_budget = argv.get(i).and_then(|v| v.parse::<u64>().ok());
                }
                _ if arg.starts_with("--approval-mode=") => {
                    cfg.approval_mode = arg["--approval-mode=".len()..].to_string();
                }
                _ if arg.starts_with("--context-budget=") => {
                    cfg.context_budget = arg["--context-budget=".len()..].parse::<u64>().ok();
                }
                _ if !arg.starts_with('-') && cfg.root_dir.is_none() => {
                    cfg.root_dir = Some(arg.to_string());
                }
                _ => {}
            }
            i += 1;
        }
        if cfg.http_port.is_none() {
            cfg.control_stdio = false;
        }
        cfg
    }
}

/// JSON-RPC 2.0 request envelope for MCP stdio/HTTP transport.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

/// JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

/// Entrypoint for `latch-desktop --mcp-server`.
pub fn run_mcp_server_cli(args: &[String]) -> i32 {
    let cfg = McpServerConfig::parse_args(args.iter().cloned());
    let mcp_state = McpState::from_config(&cfg);
    if cfg.http_port.is_some() {
        if cfg.no_auth {
            mcp_state.log_info("Warning: Running HTTP server with authentication disabled (--no-auth).");
        } else if cfg.auth_token.is_none()
            && std::env::var("LATCH_TOKEN").is_err()
            && std::env::var("LATCH_AUTH_TOKEN").is_err()
        {
            if let Some(ref tok) = mcp_state.auth_token {
                mcp_state.log_info(&format!("Security: Generated session Bearer auth token: {tok}"));
            }
        } else {
            mcp_state.log_info("Security: Bearer authentication enabled with configured token.");
        }
        if cfg.disable_shell {
            mcp_state.log_info("Security: Remote shell execution disabled (--disable-shell).");
        }
    }

    let latch_home = mcp_state.latch_home_dir.clone();
    let shared = Arc::new(Mutex::new(mcp_state));

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[LATCH-MCP] Failed to initialize Tokio runtime: {e}");
            return 1;
        }
    };

    rt.block_on(async move {
        // Hydrate initial external MCPs from LATCH_EXTERNAL_MCPS if configured.
        if let Ok(raw_ext) = std::env::var("LATCH_EXTERNAL_MCPS") {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw_ext) {
                let hub = shared.lock().unwrap().mcp_hub.clone();
                hub.configure(&parsed).await;
                let hub_warm = hub.clone();
                tokio::spawn(async move {
                    hub_warm.warmup().await;
                });
            }
        }

        // Non-blocking startup hygiene: prune expired/oversized Latch trash entries.
        let bh = latch_home.clone();
        let st_log = shared.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let report = prune_trash_dir(&bh, unix_ms(), TRASH_MAX_AGE_MS, TRASH_MAX_BYTES);
            if report.removed_entries > 0 {
                let mb = (report.freed_bytes as f64) / 1_048_576.0;
                let suffix = if report.removed_entries == 1 { "y" } else { "ies" };
                st_log.lock().unwrap().log_info(&format!(
                    "Pruned {} expired/oversized trash entr{suffix} ({mb:.1} MB freed).",
                    report.removed_entries
                ));
            }
        });

        if let Some(port) = cfg.http_port {
            transport::run_http_server(shared, port, cfg.control_stdio).await
        } else {
            transport::run_stdio_server(shared).await
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_and_control_stdio_flags() {
        let cfg = McpServerConfig::parse_args([
            "D:\\Projects\\demo",
            "--http",
            "3737",
            "--token",
            "abc123",
            "--control-stdio",
            "--approval-mode=turbo",
            "--context-budget",
            "512000",
        ]);
        assert_eq!(cfg.root_dir.as_deref(), Some("D:\\Projects\\demo"));
        assert_eq!(cfg.http_port, Some(3737));
        assert!(cfg.control_stdio);
        assert_eq!(cfg.auth_token.as_deref(), Some("abc123"));
        assert_eq!(cfg.approval_mode, "turbo");
        assert_eq!(cfg.context_budget, Some(512_000));
    }

    #[test]
    fn ignores_control_stdio_without_http() {
        let cfg = McpServerConfig::parse_args(["/workspace", "--control-stdio"]);
        assert_eq!(cfg.http_port, None);
        assert!(!cfg.control_stdio);
    }
}
