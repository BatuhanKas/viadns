//! Tries every known way to send the ClientHello and shows which ones get past the local network.
//! Providers inspect connections differently, so a method that works on one may fail on another.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use hickory_proto::rr::RecordType;
use tokio::io::{copy_bidirectional, AsyncReadExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::diagnostics::{build_dns_query, extract_first_ipv4};
use crate::dpi::Method;
use crate::site_check::{client, open, parse_host, Outcome};
use crate::upstream::DohPool;

/// What the Discord website and app need: pages, chat, app updates, and downloads.
pub const DISCORD_HOSTS: [&str; 5] = [
    "discord.com",
    "gateway.discord.gg",
    "updates.discord.com",
    "cdn.discordapp.com",
    "dl.discordapp.net",
];
/// Enough to tell whether Discord gets through.
const QUICK_TEST_HOSTS: [&str; 2] = ["discord.com", "gateway.discord.gg"];
const QUICK_DNS_TIMEOUT: Duration = Duration::from_secs(5);
const ATTEMPTS: usize = 2;
const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn run(site: Option<&str>, upstreams: &[String]) -> Result<()> {
    let hosts = match site {
        Some(site) => vec![parse_host(site)
            .ok_or_else(|| anyhow!("not a site address, use one like example.com"))?],
        None => DISCORD_HOSTS.map(ToOwned::to_owned).to_vec(),
    };
    let targets = resolve(&hosts, upstreams).await?;

    println!(
        "ViaDNS {} method test ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    );
    for (number, (host, ip)) in targets.iter().enumerate() {
        println!("{}. {host} ({ip})", number + 1);
    }
    println!("\nSuccessful attempts out of {ATTEMPTS} per site, this takes up to a minute:");
    let mut working = Vec::new();
    for method in Method::ALL {
        let counts = try_method(method, &targets).await;
        let results: Vec<String> = counts.iter().map(ToString::to_string).collect();
        println!("{:<22}{}", method.name(), results.join("  "));
        if counts.iter().all(|&count| count == ATTEMPTS) {
            working.push(method.name());
        }
    }
    println!(
        "\nOpens everything: {}",
        if working.is_empty() {
            "none".to_string()
        } else {
            working.join("; ")
        }
    );
    Ok(())
}

/// A quick version for problem reports: the names of the methods that open Discord here.
pub async fn summary(upstreams: &[String]) -> String {
    let hosts = QUICK_TEST_HOSTS.map(ToOwned::to_owned);
    let Ok(Ok(targets)) = timeout(QUICK_DNS_TIMEOUT, resolve(&hosts, upstreams)).await else {
        return "not tested, Discord was not found".to_string();
    };
    let targets: Arc<[(String, Ipv4Addr)]> = targets.into();
    let mut tests = JoinSet::new();
    for (index, method) in Method::ALL.into_iter().enumerate() {
        let targets = Arc::clone(&targets);
        tests.spawn(async move {
            let opened = try_once(method, &targets).await;
            (index, opened.into_iter().all(|opened| opened))
        });
    }
    let mut working: Vec<usize> = tests
        .join_all()
        .await
        .into_iter()
        .filter_map(|(index, works)| works.then_some(index))
        .collect();
    working.sort_unstable();
    if working.is_empty() {
        return format!("none of {} methods", Method::ALL.len());
    }
    let names: Vec<&str> = working
        .into_iter()
        .map(|index| Method::ALL[index].name())
        .collect();
    names.join("; ")
}

async fn resolve(hosts: &[String], upstreams: &[String]) -> Result<Vec<(String, Ipv4Addr)>> {
    let pool = DohPool::new(upstreams.to_vec(), DNS_TIMEOUT)?;
    let mut targets = Vec::new();
    for host in hosts {
        let (answer, _, _) = pool.resolve(&build_dns_query(host, RecordType::A)?).await?;
        let ip = extract_first_ipv4(&answer).ok_or_else(|| anyhow!("{host} was not found"))?;
        targets.push((host.clone(), ip));
    }
    Ok(targets)
}

/// How often the method opened each target.
async fn try_method(method: Method, targets: &[(String, Ipv4Addr)]) -> Vec<usize> {
    let targets: Arc<[(String, Ipv4Addr)]> = targets.into();
    let mut counts = vec![0; targets.len()];
    for _ in 0..ATTEMPTS {
        for (count, opened) in counts.iter_mut().zip(try_once(method, &targets).await) {
            *count += usize::from(opened);
        }
    }
    counts
}

/// Whether the method opened each target, all tried at the same time.
async fn try_once(method: Method, targets: &Arc<[(String, Ipv4Addr)]>) -> Vec<bool> {
    let mut attempts = JoinSet::new();
    for index in 0..targets.len() {
        let targets = Arc::clone(targets);
        attempts.spawn(async move {
            let (host, ip) = &targets[index];
            let server = SocketAddr::from((*ip, 443));
            let opened = timeout(ATTEMPT_TIMEOUT, opens(method, host, server)).await;
            (index, matches!(opened, Ok(Ok(true))))
        });
    }
    let mut results = vec![false; targets.len()];
    while let Some(result) = attempts.join_next().await {
        if let Ok((index, opened)) = result {
            results[index] = opened;
        }
    }
    results
}

/// Opens the site for real, through a relay that sends the ClientHello with the method.
async fn opens(method: Method, host: &str, server: SocketAddr) -> Result<bool> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let relay_addr = listener.local_addr()?;
    let client = client().no_proxy().resolve(host, relay_addr).build()?;
    let address = format!("{host}:{}", relay_addr.port());
    tokio::select! {
        outcome = open(&address, &client) => Ok(outcome == Outcome::Opened),
        result = relay(&listener, method, server) => result.map(|()| false),
    }
}

async fn relay(listener: &TcpListener, method: Method, server: SocketAddr) -> Result<()> {
    let (mut local, _) = listener.accept().await?;
    let mut upstream = TcpStream::connect(server).await?;
    upstream.set_nodelay(true)?;
    let mut hello = vec![0u8; 16 * 1024];
    let len = local.read(&mut hello).await?;
    method.send(&mut upstream, &hello[..len]).await?;
    copy_bidirectional(&mut local, &mut upstream).await?;
    Ok(())
}
