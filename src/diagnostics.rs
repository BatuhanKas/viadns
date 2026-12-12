use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::time::{Duration, Instant};

use anyhow::Result;
use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{Name, RData, RecordType};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::Client;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use crate::config::Config;
use crate::dpi::write_fragmented;
use crate::{launchd, macos};

const DNS_MESSAGE_MIME: &str = "application/dns-message";
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq)]
pub struct LatencySummary {
    pub ok: usize,
    pub failed: usize,
    pub min_ms: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
}

pub fn summarize_latencies(samples_ms: &[f64], failed: usize) -> LatencySummary {
    if samples_ms.is_empty() {
        return LatencySummary {
            ok: 0,
            failed,
            min_ms: 0.0,
            avg_ms: 0.0,
            max_ms: 0.0,
        };
    }

    let mut min_ms = f64::INFINITY;
    let mut max_ms = f64::NEG_INFINITY;
    let mut sum = 0.0;
    for &s in samples_ms {
        min_ms = min_ms.min(s);
        max_ms = max_ms.max(s);
        sum += s;
    }

    LatencySummary {
        ok: samples_ms.len(),
        failed,
        min_ms,
        avg_ms: sum / samples_ms.len() as f64,
        max_ms,
    }
}

pub fn build_dns_query(domain: &str, record_type: RecordType) -> Result<Vec<u8>> {
    let name = Name::from_str(&format!("{}.", domain.trim_end_matches('.')))?;
    let mut msg = Message::new();
    msg.set_id(0x1234);
    msg.set_message_type(MessageType::Query);
    msg.set_op_code(OpCode::Query);
    msg.set_recursion_desired(true);
    msg.add_query(Query::query(name, record_type));
    Ok(msg.to_vec()?)
}

/// Minimal RFC 5389 STUN Binding Request (20 bytes) to probe outbound UDP health.
fn build_stun_binding_request() -> [u8; 20] {
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    req[2..4].copy_from_slice(&0x0000u16.to_be_bytes()); // Message length
    req[4..8].copy_from_slice(&0x2112_A442u32.to_be_bytes()); // Magic cookie
    req[8..20].copy_from_slice(b"viadnsprobe!"); // Transaction ID (12 bytes)
    req
}

pub async fn run_bench(upstreams: &[String], domain: &str, rounds: usize) -> Result<()> {
    let client = build_client(PROBE_TIMEOUT)?;
    let wire = build_dns_query(domain, RecordType::A)?;
    let rounds = rounds.max(1);

    let mut rows = Vec::with_capacity(upstreams.len());
    for url in upstreams {
        // Warm up TCP/TLS/HTTP2 connection so rounds measure steady-state RTT.
        let _ = query_doh(&client, url, &wire).await;

        let mut samples = Vec::with_capacity(rounds);
        let mut failed = 0usize;
        for _ in 0..rounds {
            let start = Instant::now();
            match query_doh(&client, url, &wire).await {
                Ok(_) => samples.push(start.elapsed().as_secs_f64() * 1000.0),
                Err(_) => failed += 1,
            }
        }
        rows.push((url.clone(), summarize_latencies(&samples, failed)));
    }

    rows.sort_by(|a, b| {
        let key_a = (a.1.ok == 0, a.1.failed, a.1.avg_ms.to_bits());
        let key_b = (b.1.ok == 0, b.1.failed, b.1.avg_ms.to_bits());
        key_a.cmp(&key_b)
    });

    println!("Benchmark ({domain}, {rounds} warm rounds per upstream):");
    println!(
        "{:<30} {:>8} {:>9} {:>9} {:>9}",
        "UPSTREAM", "OK/ERR", "MIN(ms)", "AVG(ms)", "MAX(ms)"
    );
    for (url, s) in rows {
        if s.ok == 0 {
            println!(
                "{:<30} {:>3}/{:<4} {:>9} {:>9} {:>9}",
                url, s.ok, s.failed, "-", "-", "-"
            );
        } else {
            println!(
                "{:<30} {:>3}/{:<4} {:>9.1} {:>9.1} {:>9.1}",
                url, s.ok, s.failed, s.min_ms, s.avg_ms, s.max_ms
            );
        }
    }

    Ok(())
}

pub async fn run_doctor(upstreams: &[String], dpi_chunk_size: usize) -> Result<()> {
    let client = build_client(PROBE_TIMEOUT)?;
    let discord_wire = build_dns_query("discord.com", RecordType::A)?;

    println!("== 1. DoH Upstreams (discord.com A) ==");
    let mut discord_ip = None;
    for url in upstreams {
        let start = Instant::now();
        match query_doh(&client, url, &discord_wire).await {
            Ok(bytes) => {
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                if discord_ip.is_none() {
                    discord_ip = extract_first_ipv4(&bytes);
                }
                println!("  [OK]   {url} ({ms:.1} ms)");
            }
            Err(err) => {
                println!("  [FAIL] {url} ({err})");
            }
        }
    }

    println!("\n== 2. Discord TLS DPI Probe ==");
    if let Some(ip) = discord_ip {
        let addr = SocketAddr::new(IpAddr::V4(ip), 443);
        let plain = probe_tls(addr, "discord.com", false, dpi_chunk_size).await;
        let frag = probe_tls(addr, "discord.com", true, dpi_chunk_size).await;
        println!(
            "  Plain TLS ClientHello to {ip}:443 -> {}",
            format_probe_result(plain)
        );
        println!(
            "  Split TLS ClientHello to {ip}:443 -> {}",
            format_probe_result(frag)
        );
    } else {
        println!("  [SKIP] could not resolve discord.com via DoH");
    }

    println!("\n== 3. Outbound UDP / Voice Sanity Check (STUN) ==");
    let stun_wire = build_dns_query("stun.l.google.com", RecordType::A)?;
    let stun_ip = query_doh(&client, &Config::default_upstreams()[0], &stun_wire)
        .await
        .ok()
        .and_then(|b| extract_first_ipv4(&b));
    if let Some(ip) = stun_ip {
        match probe_udp_stun(SocketAddr::new(IpAddr::V4(ip), 19302)).await {
            Ok(ms) => println!("  [OK]   STUN UDP response from {ip}:19302 ({ms:.1} ms)"),
            Err(err) => println!("  [WARN] STUN UDP probe failed: {err}"),
        }
    } else {
        println!("  [SKIP] could not resolve stun.l.google.com");
    }

    println!("\n== 4. macOS System & Service Status ==");
    match macos::resolve_service_name(None) {
        Ok(service) => match macos::get_secure_web_proxy(&service) {
            Ok(state) => println!(
                "  Service: {service} | HTTPS proxy enabled={} server={} port={}",
                state.enabled, state.server, state.port
            ),
            Err(err) => println!("  Service: {service} | proxy query error: {err}"),
        },
        Err(err) => println!("  Service detection failed: {err}"),
    }
    match launchd::status() {
        Ok(status) => println!("  launchd: {status}"),
        Err(err) => println!("  launchd: error ({err})"),
    }

    Ok(())
}

async fn probe_tls(
    addr: SocketAddr,
    sni: &str,
    fragment: bool,
    chunk_size: usize,
) -> Result<(f64, &'static str)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let start = Instant::now();
    let mut stream = timeout(PROBE_TIMEOUT, TcpStream::connect(addr)).await??;
    let _ = stream.set_nodelay(true);

    let hello = build_minimal_client_hello(sni);
    if fragment {
        write_fragmented(&mut stream, &hello, chunk_size).await?;
    } else {
        stream.write_all(&hello).await?;
        stream.flush().await?;
    }

    let mut resp = [0u8; 5];
    let n = timeout(PROBE_TIMEOUT, stream.read(&mut resp)).await??;
    if n == 0 {
        return Err(anyhow::anyhow!("connection closed/reset by peer"));
    }
    match resp[0] {
        // 0x16 = ServerHello, 0x15 = TLS Alert (both prove the packet bypassed DPI and reached the server).
        0x16 => Ok((start.elapsed().as_secs_f64() * 1000.0, "ServerHello")),
        0x15 => Ok((
            start.elapsed().as_secs_f64() * 1000.0,
            "TLS Alert from server (DPI bypassed)",
        )),
        other => Err(anyhow::anyhow!("non-TLS response byte 0x{other:02x}")),
    }
}

async fn probe_udp_stun(addr: SocketAddr) -> Result<f64> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    let req = build_stun_binding_request();
    let start = Instant::now();
    socket.send_to(&req, addr).await?;
    let mut buf = [0u8; 512];
    let (n, _) = timeout(PROBE_TIMEOUT, socket.recv_from(&mut buf)).await??;
    if n >= 20 && buf[0] == 0x01 && buf[1] == 0x01 {
        Ok(start.elapsed().as_secs_f64() * 1000.0)
    } else {
        Err(anyhow::anyhow!("unexpected STUN response ({n} bytes)"))
    }
}

fn format_probe_result(res: Result<(f64, &'static str)>) -> String {
    match res {
        Ok((ms, label)) => format!("[OK] {label} ({ms:.1} ms)"),
        Err(err) => format!("[BLOCKED/ERR] {err}"),
    }
}

fn build_client(timeout_dur: Duration) -> Result<Client> {
    Ok(Client::builder()
        .use_rustls_tls()
        .timeout(timeout_dur)
        .connect_timeout(timeout_dur)
        .tcp_nodelay(true)
        .build()?)
}

async fn query_doh(client: &Client, url: &str, wire: &[u8]) -> Result<Vec<u8>> {
    let resp = client
        .post(url)
        .header(CONTENT_TYPE, DNS_MESSAGE_MIME)
        .header(ACCEPT, DNS_MESSAGE_MIME)
        .body(wire.to_vec())
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow::anyhow!("HTTP {}", resp.status()));
    }
    Ok(resp.bytes().await?.to_vec())
}

fn extract_first_ipv4(wire: &[u8]) -> Option<std::net::Ipv4Addr> {
    let msg = Message::from_vec(wire).ok()?;
    msg.answers().iter().find_map(|r| match r.data() {
        Some(RData::A(v4)) => Some(v4.0),
        _ => None,
    })
}

fn build_minimal_client_hello(sni: &str) -> Vec<u8> {
    let name = sni.as_bytes();
    let sni_entry_len = 1 + 2 + name.len();
    let sni_ext_data_len = 2 + sni_entry_len;
    let exts_len = 4 + sni_ext_data_len;

    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    body.extend_from_slice(&[0x42u8; 32]);
    body.push(0);
    body.extend_from_slice(&[0x00, 0x04, 0xc0, 0x2f, 0x13, 0x01]);
    body.extend_from_slice(&[0x01, 0x00]);
    body.extend_from_slice(&(exts_len as u16).to_be_bytes());
    body.extend_from_slice(&0x0000u16.to_be_bytes());
    body.extend_from_slice(&(sni_ext_data_len as u16).to_be_bytes());
    body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
    body.push(0x00);
    body.extend_from_slice(&(name.len() as u16).to_be_bytes());
    body.extend_from_slice(name);

    let hlen = body.len();
    let mut handshake = vec![
        0x01,
        ((hlen >> 16) & 0xff) as u8,
        ((hlen >> 8) & 0xff) as u8,
        (hlen & 0xff) as u8,
    ];
    handshake.extend_from_slice(&body);

    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_latency_samples_accurately() {
        let s = summarize_latencies(&[10.0, 20.0, 30.0], 1);
        assert_eq!(s.ok, 3);
        assert_eq!(s.failed, 1);
        assert_eq!(s.min_ms, 10.0);
        assert_eq!(s.avg_ms, 20.0);
        assert_eq!(s.max_ms, 30.0);
    }

    #[test]
    fn summarizes_empty_samples() {
        let s = summarize_latencies(&[], 2);
        assert_eq!(s.ok, 0);
        assert_eq!(s.failed, 2);
        assert_eq!(s.avg_ms, 0.0);
    }

    #[test]
    fn builds_valid_dns_query_packet() {
        let wire = build_dns_query("discord.com", RecordType::A).expect("query should encode");
        let parsed = Message::from_vec(&wire).expect("query should decode");
        assert_eq!(parsed.queries().len(), 1);
        assert_eq!(parsed.queries()[0].query_type(), RecordType::A);
    }
}
