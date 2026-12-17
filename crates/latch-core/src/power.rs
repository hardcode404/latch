use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::Command as TokioCommand;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerCommandSpec {
    pub file: String,
    pub args: Vec<String>,
    pub label: String,
}

pub fn normalize_power_action(action: &str) -> Result<&'static str, String> {
    match action.trim().to_ascii_lowercase().as_str() {
        "sleep" => Ok("sleep"),
        "hibernate" => Ok("hibernate"),
        "shutdown" => Ok("shutdown"),
        _ => Err(
            "Invalid power action. Must be \"sleep\", \"hibernate\", or \"shutdown\".".to_string(),
        ),
    }
}

pub fn get_power_command_spec(action: &str, platform: &str) -> Result<PowerCommandSpec, String> {
    let clean = normalize_power_action(action)?;

    if platform == "win32" || platform == "windows" {
        return Ok(match clean {
            "sleep" => PowerCommandSpec {
                file: "powershell.exe".to_string(),
                args: vec![
                    "-NoProfile".to_string(),
                    "-NonInteractive".to_string(),
                    "-WindowStyle".to_string(),
                    "Hidden".to_string(),
                    "-Command".to_string(),
                    "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Application]::SetSuspendState([System.Windows.Forms.PowerState]::Suspend, $false, $false) | Out-Null".to_string(),
                ],
                label: "Sleep PC".to_string(),
            },
            "hibernate" => PowerCommandSpec {
                file: "shutdown.exe".to_string(),
                args: vec!["/h".to_string()],
                label: "Hibernate PC".to_string(),
            },
            _ => PowerCommandSpec {
                file: "shutdown.exe".to_string(),
                args: vec!["/s".to_string(), "/t".to_string(), "3".to_string()],
                label: "Shut Down PC".to_string(),
            },
        });
    }

    if platform == "darwin" || platform == "macos" {
        return Ok(match clean {
            "sleep" => PowerCommandSpec {
                file: "pmset".to_string(),
                args: vec!["sleepnow".to_string()],
                label: "Sleep Mac".to_string(),
            },
            "hibernate" => PowerCommandSpec {
                file: "pmset".to_string(),
                args: vec!["sleepnow".to_string()],
                label: "Hibernate / Sleep Mac".to_string(),
            },
            _ => PowerCommandSpec {
                file: "osascript".to_string(),
                args: vec![
                    "-e".to_string(),
                    "tell application \"System Events\" to shut down".to_string(),
                ],
                label: "Shut Down Mac".to_string(),
            },
        });
    }

    Ok(match clean {
        "sleep" => PowerCommandSpec {
            file: "systemctl".to_string(),
            args: vec!["suspend".to_string()],
            label: "Suspend PC".to_string(),
        },
        "hibernate" => PowerCommandSpec {
            file: "systemctl".to_string(),
            args: vec!["hibernate".to_string()],
            label: "Hibernate PC".to_string(),
        },
        _ => PowerCommandSpec {
            file: "systemctl".to_string(),
            args: vec!["poweroff".to_string()],
            label: "Shut Down PC".to_string(),
        },
    })
}

async fn run_power_spec(spec: PowerCommandSpec) -> Result<(), String> {
    let mut cmd = TokioCommand::new(&spec.file);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "Power command timed out".to_string())?
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "Power command failed".to_string()
        })
    }
}

pub async fn execute_system_power_action(
    rt_handle: &tokio::runtime::Handle,
    action: &str,
    delay_ms: u64,
) -> Result<Value, String> {
    let clean = normalize_power_action(action)?;
    let spec = get_power_command_spec(clean, std::env::consts::OS)?;
    let delay = delay_ms.min(5000);

    if delay == 0 {
        return match run_power_spec(spec.clone()).await {
            Ok(()) => Ok(json!({
                "ok": true,
                "action": clean,
                "label": spec.label,
                "scheduledInMs": 0,
                "error": ""
            })),
            Err(err) => Ok(json!({
                "ok": false,
                "action": clean,
                "label": spec.label,
                "scheduledInMs": 0,
                "error": err
            })),
        };
    }

    let label = spec.label.clone();
    rt_handle.spawn(async move {
        tokio::time::sleep(Duration::from_millis(delay)).await;
        let _ = run_power_spec(spec).await;
    });

    Ok(json!({
        "ok": true,
        "action": clean,
        "label": label,
        "scheduledInMs": delay
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_and_rejects_invalid_power_actions() {
        assert_eq!(normalize_power_action(" SLEEP ").unwrap(), "sleep");
        assert_eq!(normalize_power_action("Hibernate").unwrap(), "hibernate");
        assert_eq!(normalize_power_action("shutdown").unwrap(), "shutdown");
        assert!(normalize_power_action("reboot").is_err());
        assert!(normalize_power_action("").is_err());
    }

    #[test]
    fn generates_expected_windows_and_linux_specs() {
        let win_sleep = get_power_command_spec("sleep", "windows").unwrap();
        assert_eq!(win_sleep.file, "powershell.exe");
        assert_eq!(win_sleep.label, "Sleep PC");

        let win_hib = get_power_command_spec("hibernate", "win32").unwrap();
        assert_eq!(win_hib.file, "shutdown.exe");
        assert_eq!(win_hib.args, vec!["/h"]);

        let win_sd = get_power_command_spec("shutdown", "windows").unwrap();
        assert_eq!(win_sd.args, vec!["/s", "/t", "3"]);

        let lin_sd = get_power_command_spec("shutdown", "linux").unwrap();
        assert_eq!(lin_sd.file, "systemctl");
        assert_eq!(lin_sd.args, vec!["poweroff"]);
    }
}
