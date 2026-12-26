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
