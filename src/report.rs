//! Collects what is needed to look into a problem. Nothing is sent without the user asking for it.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Result};
use reqwest::{Proxy, StatusCode, Url};

use crate::browser;
use crate::exclusions;
use crate::methods::{self, DISCORD_HOSTS};
use crate::platform;
use crate::proxy::{ACTIVITY_ANSWER, ACTIVITY_REQUEST};
use crate::recovery::is_viadns;
use crate::site_check::{client, describe_attempt};
use crate::verify::running_proxy;

const NEW_ISSUE_URL: &str = "https://github.com/BatuhanKas/viadns/issues/new";
/// Passes reports on to the developer, see `report-relay/`.
const RELAY_URL: &str = "https://viadns-report.batuhannkas.workers.dev/report";
// Browsers and Windows limit the length of an address.
const MAX_DETAILS_CHARS: usize = 800;
/// The relay does not accept more.
const MAX_REPORT_BYTES: usize = 3000;
const ACTIVITY_TIMEOUT: Duration = Duration::from_secs(2);

/// Nothing is sent: `open` shows the report on GitHub, where the user decides to submit it or not.
pub async fn run(details: &str, open: bool, upstreams: &[String]) -> Result<()> {
    let proxy = running_proxy();
    // First, so that the tests below do not count.
    let connections = activity(proxy.as_deref());
    let (methods, with_viadns) =
        tokio::join!(methods::summary(upstreams), try_discord(proxy.as_deref()));
    // Afterwards, because some networks block a server for a while after seeing its name.
    let without_viadns = try_discord(None).await?;
    let with_viadns = if proxy.is_some() {
        with_viadns?
    } else {
        vec!["ViaDNS is off".to_string(); DISCORD_HOSTS.len()]
    };
    // Hosts with the same result share a line, because the report has to fit on the screen.
    let mut results: Vec<(String, Vec<&str>)> = Vec::new();
    for (host, (without, with)) in DISCORD_HOSTS
        .into_iter()
        .zip(without_viadns.iter().zip(&with_viadns))
    {
        let result = format!("{without} / {with}");
        match results.iter_mut().find(|(known, _)| *known == result) {
            Some((_, hosts)) => hosts.push(host),
            None => results.push((result, vec![host])),
        }
    }
    let results: Vec<String> = results
        .into_iter()
        .map(|(result, hosts)| format!("{result}: {}", hosts.join(", ")))
        .collect();

    let report = compose(
        &[
            ("ViaDNS", env!("CARGO_PKG_VERSION").to_string()),
            (
                "System",
                format!("{} ({})", system_name(), env::consts::ARCH),
            ),
            ("Protection", protection_status()),
            ("Excluded sites", exclusions::list().len().to_string()),
            ("Discord app", discord_app_status().to_string()),
            ("Discord opens with", methods),
            (
                "Discord without / with ViaDNS",
                format!("\n{}", results.join("\n")),
            ),
            (
                "Connections since ViaDNS started",
                format!("\n{connections}"),
            ),
        ],
        details,
    );
    println!("{report}");
    if open {
        browser::open(&issue_url(&report)?)?;
    }
    Ok(())
}

/// Opens the Discord hosts the way an app does, through the proxy if there is one.
async fn try_discord(proxy: Option<&str>) -> Result<Vec<String>> {
    let client = match proxy {
        Some(proxy) => client().proxy(Proxy::all(proxy)?),
        None => client().no_proxy(),
    }
    .build()?;
    let [a, b, c, d, e] = DISCORD_HOSTS.map(|host| describe_attempt(host, &client));
    let (a, b, c, d, e) = tokio::join!(a, b, c, d, e);
    Ok(vec![a, b, c, d, e])
}

/// What the running viadns remembers about its connections.
fn activity(proxy: Option<&str>) -> String {
    proxy
        .and_then(|proxy| ask_activity(proxy.trim_start_matches("http://")).ok())
        .and_then(|answer| answer.strip_prefix(ACTIVITY_ANSWER).map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".to_string())
}

fn ask_activity(address: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(address)?;
    stream.set_read_timeout(Some(ACTIVITY_TIMEOUT))?;
    stream.write_all(ACTIVITY_REQUEST)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

fn discord_app_status() -> &'static str {
    let process = if cfg!(target_os = "windows") {
        output_of("tasklist", &["/NH", "/FI", "IMAGENAME eq Discord.exe"])
            .filter(|list| list.contains("Discord.exe"))
    } else {
        output_of("pgrep", &["-x", "Discord"])
    };
    if process.is_some() {
        "running"
    } else {
        "not running"
    }
}

/// Sends exactly this text to the developer.
pub async fn send(report: &str) -> Result<()> {
    let mut clients = vec![client().no_proxy().build()?];
    // First, because the provider may block the relay as well.
    if let Some(proxy) = running_proxy() {
        clients.insert(0, client().proxy(Proxy::all(proxy)?).build()?);
    }
    for client in clients {
        let Ok(response) = client.post(RELAY_URL).body(report.to_string()).send().await else {
            continue;
        };
        match response.status() {
            StatusCode::OK => {
                println!("The report was sent.");
                return Ok(());
            }
            StatusCode::TOO_MANY_REQUESTS => bail!("too many reports, try again in a minute"),
            _ => {}
        }
    }
    bail!("the report could not be sent, check your internet connection")
}

fn compose(facts: &[(&str, String)], details: &str) -> String {
    let mut report: String = facts
        .iter()
        .map(|(name, value)| match value.strip_prefix('\n') {
            Some(lines) => format!("\n{name}:\n{lines}\n"),
            None => format!("{name}: {value}\n"),
        })
        .collect();
    let details = hide_user_name(details.trim());
    if !details.is_empty() {
        report.push('\n');
        report.extend(details.chars().take(MAX_DETAILS_CHARS));
    }
    while report.len() > MAX_REPORT_BYTES {
        report.pop();
    }
    report.trim_end().to_string()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_a_report_without_the_user_name() {
        let home = env::var("HOME")
            .or_else(|_| env::var("USERPROFILE"))
            .unwrap();
        let details = format!("cannot open {home}/x\n{}", "a".repeat(5000));
        let report = compose(
            &[
                ("System", "TestOS 1".to_string()),
                ("Hosts", "\na: b".to_string()),
            ],
            &details,
        );
        assert!(report.starts_with("System: TestOS 1\n\nHosts:\na: b\n\ncannot open"));
        assert!(report.contains("cannot open ~/x"));
        assert!(!report.contains(&home));
        assert!(report.len() < 1100);
        let long = compose(&[("Long", "ş".repeat(5000))], "");
        assert!(long.len() <= MAX_REPORT_BYTES && long.ends_with('ş'));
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
