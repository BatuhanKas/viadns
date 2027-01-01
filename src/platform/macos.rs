use std::process::Command;

use anyhow::{anyhow, Result};

use super::ProxyState;

pub fn resolve_target(explicit: Option<&str>) -> Result<String> {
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

/// The service in use comes first. The others are included because macOS keeps a proxy per
/// service, so switching from Wi-Fi to a cable would otherwise leave viadns behind.
pub fn resolve_targets(explicit: Option<&str>) -> Result<Vec<String>> {
    let active = resolve_target(explicit)?;
    let mut targets = vec![active.clone()];
    if explicit.is_none() {
        let order = run_networksetup(&["-listnetworkserviceorder"]).unwrap_or_default();
        targets.extend(
            parse_device_services(&order)
                .into_iter()
                .filter(|service| *service != active),
        );
    }
    Ok(targets)
}

pub fn get_https_proxy(service: &str) -> Result<ProxyState> {
    let output = run_networksetup(&["-getsecurewebproxy", service])?;
    parse_secure_web_proxy(&output)
        .ok_or_else(|| anyhow!("failed to parse secure web proxy state for '{service}'"))
}

pub fn set_https_proxy(service: &str, host: &str, port: u16) -> Result<()> {
    let port_str = port.to_string();
    run_networksetup(&["-setsecurewebproxy", service, host, &port_str])?;
    run_networksetup(&["-setsecurewebproxystate", service, "on"])?;
    Ok(())
}

pub fn disable_https_proxy(service: &str) -> Result<()> {
    run_networksetup(&["-setsecurewebproxystate", service, "off"])?;
    Ok(())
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

/// Enabled services that belong to a network device. VPNs have none and may need their own proxy.
pub fn parse_device_services(order: &str) -> Vec<String> {
    let mut services = Vec::new();
    let mut name = None;
    for line in order.lines().map(str::trim) {
        if let Some((_, device)) = line
            .strip_prefix("(Hardware Port:")
            .and_then(|port| port.split_once("Device:"))
        {
            let has_device = !device.trim_end_matches(')').trim().is_empty();
            services.extend(name.take().filter(|_| has_device));
        } else if let Some((position, service)) = line
            .strip_prefix('(')
            .and_then(|line| line.split_once(") "))
        {
            // Disabled services have an asterisk instead of a number.
            name = position.parse::<u32>().ok().map(|_| service.to_string());
        }
    }
    services
}

pub fn parse_secure_web_proxy(output: &str) -> Option<ProxyState> {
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
        Some(ProxyState {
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
    fn finds_enabled_services_with_a_device() {
        let order = "\
An asterisk (*) denotes that a network service is disabled.
(1) USB 10/100/1000 LAN (2)
(Hardware Port: USB 10/100/1000 LAN, Device: en7)

(*) Thunderbolt Bridge
(Hardware Port: Thunderbolt Bridge, Device: bridge0)

(2) Work VPN
(Hardware Port: com.example.vpn, Device: )

(3) Wi-Fi
(Hardware Port: Wi-Fi, Device: en0)
";
        assert_eq!(
            parse_device_services(order),
            vec!["USB 10/100/1000 LAN (2)", "Wi-Fi"]
        );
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
            Some(ProxyState {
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
            Some(ProxyState {
                enabled: false,
                server: String::new(),
                port: 0,
            })
        );
    }
}
