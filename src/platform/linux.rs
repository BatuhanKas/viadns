use std::process::Command;

use anyhow::{anyhow, Result};

use super::linux_proxy::{detect_target, parse_gsettings_https};
use super::ProxyState;

const PROXY_SCHEMA: &str = "org.gnome.system.proxy";
const HTTPS_SCHEMA: &str = "org.gnome.system.proxy.https";

pub fn resolve_target(explicit: Option<&str>) -> Result<String> {
    if let Some(name) = explicit {
        return Ok(name.to_string());
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    detect_target(&desktop, command_exists)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!(
            "no supported desktop proxy backend found (gsettings/kwriteconfig). Run without --system-proxy and export HTTPS_PROXY=http://127.0.0.1:8080"
        ))
}

pub fn get_https_proxy(target: &str) -> Result<ProxyState> {
    match target {
        "gnome" => {
            let mode = run_cmd("gsettings", &["get", PROXY_SCHEMA, "mode"])?;
            let host = run_cmd("gsettings", &["get", HTTPS_SCHEMA, "host"])?;
            let port = run_cmd("gsettings", &["get", HTTPS_SCHEMA, "port"])?;
            Ok(parse_gsettings_https(&mode, &host, &port))
        }
        "kde6" | "kde5" => {
            let reader = if target == "kde6" {
                "kreadconfig6"
            } else {
                "kreadconfig5"
            };
            let ptype = run_cmd(
                reader,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                ],
            )
            .unwrap_or_default();
            let raw = run_cmd(
                reader,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "httpsProxy",
                ],
            )
            .unwrap_or_default();
            Ok(parse_kde_https(&ptype, &raw))
        }
        other => Err(anyhow!("unsupported Linux proxy target '{other}'")),
    }
}

pub fn set_https_proxy(target: &str, host: &str, port: u16) -> Result<()> {
    let port_str = port.to_string();
    match target {
        "gnome" => {
            run_cmd("gsettings", &["set", HTTPS_SCHEMA, "host", host])?;
            run_cmd("gsettings", &["set", HTTPS_SCHEMA, "port", &port_str])?;
            run_cmd("gsettings", &["set", PROXY_SCHEMA, "mode", "manual"])?;
            Ok(())
        }
        "kde6" | "kde5" => {
            let writer = if target == "kde6" {
                "kwriteconfig6"
            } else {
                "kwriteconfig5"
            };
            let value = format!("http://{host} {port}");
            run_cmd(
                writer,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "1",
                ],
            )?;
            run_cmd(
                writer,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "httpsProxy",
                    &value,
                ],
            )?;
            notify_kde();
            Ok(())
        }
        other => Err(anyhow!("unsupported Linux proxy target '{other}'")),
    }
}

pub fn disable_https_proxy(target: &str) -> Result<()> {
    match target {
        "gnome" => {
            run_cmd("gsettings", &["set", PROXY_SCHEMA, "mode", "none"])?;
            Ok(())
        }
        "kde6" | "kde5" => {
            let writer = if target == "kde6" {
                "kwriteconfig6"
            } else {
                "kwriteconfig5"
            };
            run_cmd(
                writer,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "ProxyType",
                    "0",
                ],
            )?;
            notify_kde();
            Ok(())
        }
        other => Err(anyhow!("unsupported Linux proxy target '{other}'")),
    }
}

/// Asks running KDE apps to reload their proxy settings.
fn notify_kde() {
    let _ = run_cmd(
        "dbus-send",
        &[
            "--type=signal",
            "/KIO/Scheduler",
            "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
            "string:",
        ],
    );
}

fn parse_kde_https(proxy_type: &str, raw: &str) -> ProxyState {
    if proxy_type.trim() != "1" {
        return ProxyState {
            enabled: false,
            server: String::new(),
            port: 0,
        };
    }
    let cleaned = raw
        .trim()
        .strip_prefix("http://")
        .or_else(|| raw.trim().strip_prefix("https://"))
        .unwrap_or(raw.trim());
    let mut parts = cleaned.split_whitespace();
    if let (Some(host), Some(port_str)) = (parts.next(), parts.next()) {
        if let Ok(port) = port_str.parse::<u16>() {
            return ProxyState {
                enabled: true,
                server: host.to_string(),
                port,
            };
        }
    }
    ProxyState {
        enabled: false,
        server: String::new(),
        port: 0,
    }
}

fn command_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(bin).args(args).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("{bin} {:?} failed: {}", args, stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
