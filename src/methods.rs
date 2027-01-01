//! Tries every known way to send the ClientHello and shows which ones get past the local network.
//! Providers inspect connections differently, so a method that works on one may fail on another.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use hickory_proto::rr::RecordType;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::diagnostics::{build_dns_query, extract_first_ipv4};
use crate::dpi::find_client_hello_sni;
use crate::site_check::{client, open, parse_host, Outcome};
use crate::upstream::DohPool;

/// What the Discord website and app need: pages, chat, app updates, and downloads.
const DISCORD_HOSTS: [&str; 5] = [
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
const PAUSE: Duration = Duration::from_millis(300);
const RECORD_HEADER_LEN: usize = 5;
/// Reaches the home router but not the provider.
const SHORT_TTL: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Plain,
    Records,
    RecordsInOnePacket,
    RecordsWithPause,
    TinyFirstRecord,
    ManyRecords,
    Packets,
    TinyFirstPacket,
    ReversedPackets,
    ReversedRecords,
}

impl Method {
    const ALL: [Self; 10] = [
        Self::Plain,
        Self::Records,
        Self::RecordsInOnePacket,
        Self::RecordsWithPause,
        Self::TinyFirstRecord,
        Self::ManyRecords,
        Self::Packets,
        Self::TinyFirstPacket,
        Self::ReversedPackets,
        Self::ReversedRecords,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Plain => "no method",
            Self::Records => "records (used now)",
            Self::RecordsInOnePacket => "records, one packet",
            Self::RecordsWithPause => "records, pause",
            Self::TinyFirstRecord => "tiny first record",
            Self::ManyRecords => "many records",
            Self::Packets => "packets",
            Self::TinyFirstPacket => "tiny first packet",
            Self::ReversedPackets => "reversed packets",
            Self::ReversedRecords => "reversed records",
        }
    }

    /// The parts to send one after the other, or `None` if this is not a ClientHello.
    fn parts(self, hello: &[u8]) -> Option<Vec<Vec<u8>>> {
        let sni = find_client_hello_sni(hello)?;
        let middle = sni.start + (sni.len() / 2).max(1);
        Some(match self {
            Self::Plain => vec![hello.to_vec()],
            Self::Records | Self::RecordsWithPause | Self::ReversedRecords => {
                split_records(hello, &[middle])?
            }
            Self::RecordsInOnePacket => vec![split_records(hello, &[middle])?.concat()],
            Self::TinyFirstRecord => split_records(hello, &[RECORD_HEADER_LEN + 1])?,
            Self::ManyRecords => {
                let cuts: Vec<usize> = (sni.start..sni.end).step_by(2).collect();
                vec![split_records(hello, &cuts)?.concat()]
            }
            Self::Packets | Self::ReversedPackets => split_bytes(hello, middle),
            Self::TinyFirstPacket => split_bytes(hello, 1),
        })
    }

    async fn send(self, stream: &mut TcpStream, hello: &[u8]) -> Result<()> {
        let parts = self
            .parts(hello)
            .ok_or_else(|| anyhow!("not a ClientHello"))?;
        let is_reversed = matches!(self, Self::ReversedPackets | Self::ReversedRecords);
        let has_pause = matches!(self, Self::RecordsWithPause | Self::TinyFirstPacket);

        let normal_ttl = stream.ttl()?;
        for (index, part) in parts.iter().enumerate() {
            if index == 1 && has_pause {
                sleep(PAUSE).await;
            }
            // The first part expires on the way and is sent again by the system, so an inspecting
            // network sees the parts in the wrong order while the server can still join them.
            if is_reversed {
                stream.set_ttl(if index == 0 { SHORT_TTL } else { normal_ttl })?;
            }
            stream.write_all(part).await?;
        }
        Ok(())
    }
}

/// Cuts the payload of a complete TLS record at the given positions in `hello`.
fn split_records(hello: &[u8], cuts: &[usize]) -> Option<Vec<Vec<u8>>> {
    let payload_len = usize::from(u16::from_be_bytes([*hello.get(3)?, *hello.get(4)?]));
    if hello.len() != RECORD_HEADER_LEN + payload_len {
        return None;
    }
    let mut records = Vec::new();
    let mut start = RECORD_HEADER_LEN;
    for &end in cuts.iter().chain([&hello.len()]) {
        let payload = hello.get(start..end).filter(|part| !part.is_empty())?;
        let mut record = hello[..3].to_vec();
        record.extend_from_slice(&u16::try_from(payload.len()).ok()?.to_be_bytes());
        record.extend_from_slice(payload);
        records.push(record);
        start = end;
    }
    Some(records)
}

fn split_bytes(hello: &[u8], at: usize) -> Vec<Vec<u8>> {
    let (first, second) = hello.split_at(at);
    vec![first.to_vec(), second.to_vec()]
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpi::tests::build_client_hello;

    #[test]
    fn every_method_keeps_the_hello_intact() {
        let hello = build_client_hello("gateway.discord.gg");
        for method in Method::ALL {
            let sent = method.parts(&hello).unwrap().concat();
            let mut payload = Vec::new();
            let mut rest = sent.as_slice();
            while !rest.is_empty() {
                assert_eq!(rest[..3], hello[..3], "{method:?}");
                let len = usize::from(u16::from_be_bytes([rest[3], rest[4]]));
                payload.extend_from_slice(&rest[RECORD_HEADER_LEN..RECORD_HEADER_LEN + len]);
                rest = &rest[RECORD_HEADER_LEN + len..];
            }
            assert_eq!(payload, hello[RECORD_HEADER_LEN..], "{method:?}");
        }
    }

    #[test]
    fn hides_the_name_from_every_single_part() {
        let name = b"gateway.discord.gg";
        let hello = build_client_hello("gateway.discord.gg");
        let shows_name = |part: &Vec<u8>| part.windows(name.len()).any(|window| window == name);
        for method in Method::ALL {
            let parts = method.parts(&hello).unwrap();
            let visible = parts.iter().any(shows_name);
            let keeps_name = matches!(
                method,
                Method::Plain | Method::TinyFirstRecord | Method::TinyFirstPacket
            );
            assert_eq!(visible, keeps_name, "{method:?}");
        }
        assert!(Method::Records.parts(b"GET / HTTP/1.1\r\n\r\n").is_none());
    }
}
