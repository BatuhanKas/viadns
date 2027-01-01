//! Explains in plain words why a site does not open.

use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use hickory_proto::rr::RecordType;
use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy, Url};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::cache::DnsCache;
use crate::diagnostics::{build_dns_query, extract_first_ipv4};
use crate::dpi::DomainMatcher;
use crate::exclusions;
use crate::proxy::{self, ProxyServer};
use crate::upstream::DohPool;

const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// Long enough for the proxy to give up on a split ClientHello and retry with an intact one.
const PAGE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_ERROR_CHARS: usize = 80;
const BROWSER_HINT: &str =
    "If it does not open in your browser, turn off any VPN there. A VPN app \
    or extension keeps the browser from using ViaDNS.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Opened,
    /// The connection got through, but to a server without a valid certificate for the site.
    BadCertificate,
    Failed,
}

#[derive(Debug, Clone, Copy)]
struct Probes {
    /// The way apps connect without viadns.
    normal: Outcome,
    /// Like `normal`, but with an address from encrypted DNS.
    encrypted_dns: Outcome,
    viadns: Outcome,
    server_reachable: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    NotBlocked,
    DnsBlocked,
    ConnectionBlocked,
    OnlyWithoutViadns,
    PrivateName,
    FailsEverywhere,
    NotResponding,
    NotFound,
    Offline,
}

pub async fn run(input: &str, upstreams: &[String], chunk_size: usize) -> Result<()> {
    let host =
        parse_host(input).ok_or_else(|| anyhow!("not a site address, use one like example.com"))?;
    let verdict = check(&host, upstreams, chunk_size).await?;
    println!("{}", describe(&host, &verdict));
    if exclusions::is_game(&host) {
        println!("\nViaDNS never touches connections to Riot Games, Steam, and FACEIT.");
    } else if exclusions::contains(&host) {
        println!("\nThis site is on your excluded list, so ViaDNS currently leaves it alone.");
    }
    Ok(())
}

pub fn parse_host(input: &str) -> Option<String> {
    let input = input.trim();
    if input.contains(char::is_whitespace) {
        return None;
    }
    let url = if input.contains("://") {
        Url::parse(input)
    } else {
        Url::parse(&format!("https://{input}"))
    }
    .ok()?;
    let host = url.domain()?.trim_end_matches('.');
    let (_, top_level) = host.rsplit_once('.')?;
    let is_name = top_level.len() >= 2 && !top_level.contains(|c: char| c.is_ascii_digit());
    (is_name || top_level.starts_with("xn--")).then(|| host.to_string())
}

async fn check(host: &str, upstreams: &[String], chunk_size: usize) -> Result<Verdict> {
    let pool = Arc::new(DohPool::new(upstreams.to_vec(), DNS_TIMEOUT)?);
    let query = build_dns_query(host, RecordType::A)?;
    let Ok((answer, _, _)) = pool.resolve(&query).await else {
        return Ok(Verdict::Offline);
    };
    let normal_client = client().no_proxy().build()?;
    let normal = open(host, &normal_client);
    let Some(ip) = extract_first_ipv4(&answer) else {
        return Ok(match normal.await {
            Outcome::Failed => Verdict::NotFound,
            Outcome::Opened | Outcome::BadCertificate => Verdict::PrivateName,
        });
    };

    let (normal, encrypted_dns, viadns, server_reachable) = tokio::join!(
        normal,
        open_at(host, ip),
        open_through_viadns(host, pool, chunk_size),
        is_reachable(ip),
    );
    Ok(decide(Probes {
        normal,
        encrypted_dns: encrypted_dns?,
        viadns: viadns?,
        server_reachable,
    }))
}

fn decide(probes: Probes) -> Verdict {
    use Outcome::{BadCertificate, Failed, Opened};

    // A bad certificate only means the site itself was reached if encrypted DNS leads to the same
    // one. Otherwise it is a block page behind a forged DNS answer.
    let opens_normally = match probes.normal {
        Opened => true,
        BadCertificate => probes.encrypted_dns == BadCertificate,
        Failed => false,
    };
    match (opens_normally, probes.viadns != Failed) {
        (true, true) => Verdict::NotBlocked,
        (true, false) => Verdict::OnlyWithoutViadns,
        (false, true) if probes.encrypted_dns != Failed => Verdict::DnsBlocked,
        (false, true) => Verdict::ConnectionBlocked,
        (false, false) if probes.server_reachable => Verdict::FailsEverywhere,
        (false, false) => Verdict::NotResponding,
    }
}

fn describe(host: &str, verdict: &Verdict) -> String {
    match verdict {
        Verdict::NotBlocked => format!(
            "{host} is not blocked.\n\n\
             It opens with and without ViaDNS. If it still does not load, restart your browser."
        ),
        Verdict::DnsBlocked => format!(
            "{host} is blocked on this network, but opens with ViaDNS.\n\n\
             The normal DNS lookup does not lead to the site. Keep ViaDNS on to use it.\n\n\
             {BROWSER_HINT}"
        ),
        Verdict::ConnectionBlocked => format!(
            "{host} is blocked on this network, but opens with ViaDNS.\n\n\
             The network cuts normal connections to the site. Keep ViaDNS on to use it.\n\n\
             {BROWSER_HINT}"
        ),
        Verdict::OnlyWithoutViadns => format!(
            "{host} opens normally, but not through ViaDNS.\n\n\
             This looks like a ViaDNS problem. Please send it with Report a Problem."
        ),
        Verdict::PrivateName => format!(
            "{host} only exists on this network.\n\n\
             Internal school or work sites like this open only while you are connected to their \
             network."
        ),
        Verdict::FailsEverywhere => format!(
            "{host} does not open, even with ViaDNS.\n\n\
             Its server can be reached, but the connection fails. Please send it with Report a \
             Problem."
        ),
        Verdict::NotResponding => format!(
            "{host} is not responding.\n\n\
             The site may be down, or its IP address may be blocked. ViaDNS cannot get around an \
             IP address block."
        ),
        Verdict::NotFound => format!(
            "{host} was not found.\n\n\
             Check the address for typos. Internal school or work sites only open on their own \
             network."
        ),
        Verdict::Offline => "ViaDNS could not reach its DNS servers.\n\n\
             Check your internet connection and try again."
            .to_string(),
    }
}

pub fn client() -> ClientBuilder {
    Client::builder()
        .use_rustls_tls()
        .redirect(Policy::none())
        .timeout(PAGE_TIMEOUT)
}

async fn open_at(host: &str, ip: Ipv4Addr) -> Result<Outcome> {
    let addr = SocketAddr::new(IpAddr::V4(ip), 443);
    let client = client().no_proxy().resolve(host, addr).build()?;
    Ok(open(host, &client).await)
}

/// Runs the real proxy on a free port, so the result matches what apps get.
async fn open_through_viadns(host: &str, pool: Arc<DohPool>, chunk_size: usize) -> Result<Outcome> {
    let listener = proxy::listen(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let address = format!("http://{}", listener.local_addr()?);
    let proxy = ProxyServer::new(
        listener,
        pool,
        Arc::new(DnsCache::new(16, Duration::ZERO, DNS_TIMEOUT)),
        Arc::new(DomainMatcher::new(true, Vec::new())),
        chunk_size,
        |_| false,
    );
    let client = client().proxy(Proxy::all(address)?).build()?;
    tokio::select! {
        outcome = open(host, &client) => Ok(outcome),
        result = proxy.run() => Err(result.err().unwrap_or_else(|| anyhow!("proxy stopped"))),
    }
}

/// Any HTTP response counts, because even an error page means the site was reached.
pub async fn open(host: &str, client: &Client) -> Outcome {
    match client.get(format!("https://{host}/")).send().await {
        Ok(_) => Outcome::Opened,
        Err(err) if is_certificate_error(&err) => Outcome::BadCertificate,
        Err(_) => Outcome::Failed,
    }
}

/// Like `open`, in words for a problem report: the innermost cause is the useful one.
pub async fn describe_attempt(host: &str, client: &Client) -> String {
    let err = match client.get(format!("https://{host}/")).send().await {
        Ok(_) => return "opened".to_string(),
        Err(err) if err.is_timeout() => return "no answer".to_string(),
        Err(err) => err,
    };
    let mut cause: &dyn Error = &err;
    while let Some(source) = cause.source() {
        cause = source;
    }
    cause.to_string().chars().take(MAX_ERROR_CHARS).collect()
}

fn is_certificate_error(err: &reqwest::Error) -> bool {
    let mut source = err.source();
    while let Some(err) = source {
        if err.to_string().contains("invalid peer certificate") {
            return true;
        }
        source = err.source();
    }
    false
}

async fn is_reachable(ip: Ipv4Addr) -> bool {
    matches!(
        timeout(CONNECT_TIMEOUT, TcpStream::connect((ip, 443))).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
mod tests {
    use super::Outcome::{BadCertificate, Failed, Opened};
    use super::*;

    #[test]
    fn finds_the_host_in_copied_text() {
        let host = |input| parse_host(input);
        let expected = Some("posta.marun.edu.tr".to_string());
        assert_eq!(host("posta.marun.edu.tr"), expected);
        assert_eq!(host(" https://posta.marun.edu.tr/owa/?a=b#c\n"), expected);
        assert_eq!(host("HTTP://user@Posta.Marun.edu.tr:8443/x"), expected);
        assert_eq!(host("bücher.de"), Some("xn--bcher-kva.de".to_string()));
        for rejected in [
            "",
            "hello",
            "two words.com",
            "a.com\nb.com",
            "192.168.1.1",
            "https://[::1]/",
            "localhost:8080",
            "version 1.2",
            "1.2.5b1",
        ] {
            assert_eq!(host(rejected), None, "{rejected}");
        }
    }

    #[test]
    fn decides_from_probe_outcomes() {
        let verdict = |normal, encrypted_dns, viadns, server_reachable| {
            decide(Probes {
                normal,
                encrypted_dns,
                viadns,
                server_reachable,
            })
        };
        assert_eq!(verdict(Opened, Opened, Opened, true), Verdict::NotBlocked);
        assert_eq!(verdict(Failed, Opened, Opened, true), Verdict::DnsBlocked);
        assert_eq!(
            verdict(Failed, Failed, Opened, true),
            Verdict::ConnectionBlocked
        );
        assert_eq!(
            verdict(Opened, Opened, Failed, true),
            Verdict::OnlyWithoutViadns
        );
        assert_eq!(
            verdict(Failed, Failed, Failed, true),
            Verdict::FailsEverywhere
        );
        assert_eq!(
            verdict(Failed, Failed, Failed, false),
            Verdict::NotResponding
        );
    }

    #[test]
    fn tells_block_pages_from_sites_with_bad_certificates() {
        let verdict = |normal, encrypted_dns| {
            decide(Probes {
                normal,
                encrypted_dns,
                viadns: encrypted_dns,
                server_reachable: true,
            })
        };
        assert_eq!(verdict(BadCertificate, Opened), Verdict::DnsBlocked);
        assert_eq!(verdict(BadCertificate, BadCertificate), Verdict::NotBlocked);
    }
}
