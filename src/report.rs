//! Collects what is needed to look into a problem and opens a prefilled GitHub issue.

use std::env;
use std::fs;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use reqwest::Url;

use crate::exclusions;
use crate::platform;
use crate::recovery::is_viadns;

const NEW_ISSUE_URL: &str = "https://github.com/BatuhanKas/viadns/issues/new";
// Browsers and Windows limit the length of an address.
const MAX_DETAILS_CHARS: usize = 800;

/// Nothing is sent: the page shows the report, and the user decides whether to submit it.
pub fn run(details: &str, open: bool) -> Result<()> {
    let report = compose(&system_name(), &protection_status(), details);
    println!("{report}");
    if open {
        open_in_browser(&issue_url(&report)?)?;
    }
    Ok(())
}

fn compose(system: &str, protection: &str, details: &str) -> String {
    let mut report = format!(
        "ViaDNS: {}\nSystem: {system} ({})\nProtection: {protection}\nExcluded sites: {}",
        env!("CARGO_PKG_VERSION"),
        env::consts::ARCH,
        exclusions::list().len()
    );
    let details = hide_user_name(details.trim());
    if !details.is_empty() {
        let details: String = details.chars().take(MAX_DETAILS_CHARS).collect();
        report.push_str("\n\n");
        report.push_str(&details);
    }
    report
}

/// Error messages can contain paths, and those contain the name of the user.
fn hide_user_name(text: &str) -> String {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(|name| env::var(name).ok())
        .filter(|home| home.len() > 1)
        .fold(text.to_string(), |text, home| text.replace(&home, "~"))
}

fn issue_url(report: &str) -> Result<Url> {
    let body = format!("What happened?\n\n\n\n---\n```\n{report}\n```");
    Ok(Url::parse_with_params(
        NEW_ISSUE_URL,
        [("title", "Problem: "), ("body", &body)],
    )?)
}

fn protection_status() -> String {
    let state =
        platform::resolve_target(None).and_then(|target| platform::get_https_proxy(&target));
    match state {
        Err(_) => "unknown".to_string(),
        Ok(state) if !state.enabled => "off".to_string(),
        Ok(state) if is_viadns(&state.server, state.port) => format!("on (port {})", state.port),
        Ok(state) if state.server == "127.0.0.1" => {
            format!("off, but the system uses port {}", state.port)
        }
        Ok(_) => "off, another proxy is configured".to_string(),
    }
}

fn system_name() -> String {
    let name = if cfg!(target_os = "macos") {
        output_of("sw_vers", &["-productVersion"]).map(|version| format!("macOS {version}"))
    } else if cfg!(target_os = "windows") {
        output_of("cmd", &["/C", "ver"])
    } else {
        fs::read_to_string("/etc/os-release").ok().map(|release| {
            let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            format!("{} {desktop}", pretty_name(&release).unwrap_or("Linux"))
                .trim()
                .to_string()
        })
    };
    name.unwrap_or_else(|| env::consts::OS.to_string())
}

fn pretty_name(os_release: &str) -> Option<&str> {
    os_release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|name| name.trim_matches('"'))
}

fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !text.is_empty()).then_some(text)
}

fn open_in_browser(url: &Url) -> Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(target_os = "windows") {
        // Unlike `start`, this does not need the special characters of the URL to be escaped.
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new("xdg-open")
    };
    command
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot open the browser")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_a_report_without_the_user_name() {
        let home = env::var("HOME")
            .or_else(|_| env::var("USERPROFILE"))
            .unwrap();
        let details = format!("cannot open {home}/x\n{}", "a".repeat(5000));
        let report = compose("TestOS 1", "on (port 8080)", &details);
        assert!(report.contains("System: TestOS 1 ("));
        assert!(report.contains("Protection: on (port 8080)"));
        assert!(report.contains("cannot open ~/x"));
        assert!(!report.contains(&home));
        assert!(report.len() < 1100);
    }

    #[test]
    fn puts_the_report_into_the_issue_page() {
        let url = issue_url("ViaDNS: 1 & 2\nSystem: x").unwrap();
        assert!(url.as_str().starts_with(NEW_ISSUE_URL));
        let body = url
            .query_pairs()
            .find(|(name, _)| name == "body")
            .unwrap()
            .1;
        assert!(body.contains("ViaDNS: 1 & 2\nSystem: x"));
    }

    #[test]
    fn reads_the_linux_distribution_name() {
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n";
        assert_eq!(pretty_name(release), Some("Ubuntu 24.04 LTS"));
    }
}
