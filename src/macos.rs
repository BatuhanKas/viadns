use std::process::Command;

use anyhow::{anyhow, Result};
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecureWebProxyState {
    pub enabled: bool,
    pub server: String,
    pub port: u16,
}

/// Restores the previous macOS HTTPS proxy configuration when dropped.
pub struct ProxyGuard {
    service: String,
    previous: SecureWebProxyState,
    restored: bool,
}

impl ProxyGuard {
    pub fn enable(service: &str, host: &str, port: u16) -> Result<Self> {
        let mut previous = get_secure_web_proxy(service)?;
        // Never snapshot our own proxy endpoint as the restore target,
        // otherwise stopping viadns leaves macOS pointing at a closed port.
        if should_disable_on_restore(&previous, host, port) {
            previous.enabled = false;
            previous.server.clear();
            previous.port = 0;
        }
        set_secure_web_proxy(service, host, port)?;
        info!(service, host, port, "enabled macOS system HTTPS proxy");
        Ok(Self {
            service: service.to_string(),
            previous,
            restored: false,
        })
    }

    pub fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;

        let res = restore_secure_web_proxy(&self.service, &self.previous);
        match res {
            Ok(()) => info!(service = %self.service, "restored macOS system HTTPS proxy"),
            Err(err) => {
                warn!(service = %self.service, error = %err, "failed to restore macOS HTTPS proxy")
            }
        }
    }
}

impl Drop for ProxyGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn resolve_service_name(explicit: Option<&str>) -> Result<String> {
    if let Some(name) = explicit {
        return Ok(name.to_string());
    }

    let output = run_networksetup(&["-listallnetworkservices"])?;
    let services = parse_network_services(&output);
    for service in &services {
        if let Ok(info) = run_networksetup(&["-getinfo", service]) {
            if info.lines().any(|line| {
                line.starts_with("IP address:")
                    && !line.contains("none")
                    && line.len() > "IP address:".len()
            }) {
                return Ok(service.clone());
            }
        }
    }

    services
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no enabled macOS network services found"))
}

pub fn get_secure_web_proxy(service: &str) -> Result<SecureWebProxyState> {
    let output = run_networksetup(&["-getsecurewebproxy", service])?;
    parse_secure_web_proxy(&output)
        .ok_or_else(|| anyhow!("failed to parse secure web proxy state for '{service}'"))
}

pub fn set_secure_web_proxy(service: &str, host: &str, port: u16) -> Result<()> {
    let port_str = port.to_string();
    run_networksetup(&["-setsecurewebproxy", service, host, &port_str])?;
    run_networksetup(&["-setsecurewebproxystate", service, "on"])?;
    Ok(())
}

pub fn disable_secure_web_proxy(service: &str) -> Result<()> {
    run_networksetup(&["-setsecurewebproxystate", service, "off"])?;
    Ok(())
}

fn should_disable_on_restore(state: &SecureWebProxyState, host: &str, port: u16) -> bool {
    !state.enabled || (state.server == host && state.port == port)
}

fn restore_secure_web_proxy(service: &str, state: &SecureWebProxyState) -> Result<()> {
    if state.enabled && !state.server.is_empty() && state.port > 0 {
        set_secure_web_proxy(service, &state.server, state.port)
    } else {
        disable_secure_web_proxy(service)
    }
}

fn run_networksetup(args: &[&str]) -> Result<String> {
    let output = Command::new("networksetup").args(args).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(anyhow!(
            "networksetup {:?} failed: {}{}",
            args,
            stderr.trim(),
            stdout.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn parse_network_services(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty() && !line.starts_with("An asterisk") && !line.starts_with('*')
        })
        .map(ToOwned::to_owned)
        .collect()
}

pub fn parse_secure_web_proxy(output: &str) -> Option<SecureWebProxyState> {
    let mut enabled = false;
    let mut server = String::new();
    let mut port = 0u16;
    let mut saw_enabled = false;

    for line in output.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let val = val.trim();
        match key.trim() {
            "Enabled" => {
                saw_enabled = true;
                enabled = val.eq_ignore_ascii_case("yes");
            }
            "Server" => {
                server = val.to_string();
            }
            "Port" => {
                port = val.parse::<u16>().unwrap_or(0);
            }
            _ => {}
        }
    }

    if saw_enabled {
        Some(SecureWebProxyState {
            enabled,
            server,
            port,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_network_services_skipping_header_and_disabled() {
        let sample = "\
An asterisk (*) denotes that a network service is disabled.
Wi-Fi
*Thunderbolt Bridge
Ethernet
";
        assert_eq!(parse_network_services(sample), vec!["Wi-Fi", "Ethernet"]);
    }

    #[test]
    fn avoids_restoring_own_proxy_endpoint() {
        let own = SecureWebProxyState {
            enabled: true,
            server: "127.0.0.1".to_string(),
            port: 8080,
        };
        assert!(should_disable_on_restore(&own, "127.0.0.1", 8080));

        let other = SecureWebProxyState {
            enabled: true,
            server: "10.0.0.1".to_string(),
            port: 3128,
        };
        assert!(!should_disable_on_restore(&other, "127.0.0.1", 8080));
    }

    #[test]
    fn parses_secure_web_proxy_output() {
        let enabled_sample = "\
Enabled: Yes
Server: 127.0.0.1
Port: 8080
Authenticated Proxy Enabled: 0
";
        assert_eq!(
            parse_secure_web_proxy(enabled_sample),
            Some(SecureWebProxyState {
                enabled: true,
                server: "127.0.0.1".to_string(),
                port: 8080,
            })
        );

        let disabled_sample = "\
Enabled: No
Server: 
Port: 0
";
        assert_eq!(
            parse_secure_web_proxy(disabled_sample),
            Some(SecureWebProxyState {
                enabled: false,
                server: String::new(),
                port: 0,
            })
        );
    }
}
