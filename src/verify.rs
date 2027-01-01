//! Checks once that usually blocked sites really open through the running viadns.

use std::time::Duration;

use anyhow::Result;
use reqwest::Proxy;
use tokio::time::sleep;

use crate::exclusions;
use crate::platform;
use crate::recovery::is_viadns;
use crate::site_check::{client, open, Outcome};

const BLOCKED_SITES: [&str; 2] = ["discord.com", "www.roblox.com"];
const REFERENCE_SITE: &str = "www.google.com";
const STARTUP_POLL: Duration = Duration::from_millis(200);
const STARTUP_POLLS: usize = 25;
/// At login the network is often not up yet.
const OFFLINE_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// Printed as a single word that the apps read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protection {
    Protected,
    Blocked,
    Offline,
    Off,
}

impl Protection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Protected => "protected",
            Self::Blocked => "blocked",
            Self::Offline => "offline",
            Self::Off => "off",
        }
    }
}

pub async fn run() -> Result<()> {
    println!("{}", verify().await?.as_str());
    Ok(())
}

async fn verify() -> Result<Protection> {
    let Some(proxy) = wait_for_proxy().await else {
        return Ok(Protection::Off);
    };
    let mut result = probe(&proxy).await?;
    for delay in OFFLINE_RETRY_DELAYS {
        if result != Protection::Offline {
            break;
        }
        sleep(delay).await;
        result = probe(&proxy).await?;
    }
    Ok(result)
}

/// Waits for a viadns that is just starting.
async fn wait_for_proxy() -> Option<String> {
    for _ in 0..STARTUP_POLLS {
        if let Some(proxy) = running_proxy() {
            return Some(proxy);
        }
        sleep(STARTUP_POLL).await;
    }
    None
}

/// The address of the running viadns, if the system uses it.
pub fn running_proxy() -> Option<String> {
    let target = platform::resolve_target(None).ok()?;
    let state = platform::get_https_proxy(&target).ok()?;
    (state.enabled && is_viadns(&state.server, state.port))
        .then(|| format!("http://{}:{}", state.server, state.port))
}

async fn probe(proxy: &str) -> Result<Protection> {
    let sites: Vec<&str> = BLOCKED_SITES
        .into_iter()
        .filter(|site| !exclusions::contains(site))
        .collect();
    let through_viadns = client().proxy(Proxy::all(proxy)?).build()?;
    for site in &sites {
        if open(site, &through_viadns).await == Outcome::Opened {
            return Ok(Protection::Protected);
        }
    }

    let reference = open(REFERENCE_SITE, &client().no_proxy().build()?).await;
    Ok(match reference {
        Outcome::Opened if sites.is_empty() => Protection::Protected,
        Outcome::Opened => Protection::Blocked,
        Outcome::BadCertificate | Outcome::Failed => Protection::Offline,
    })
}
