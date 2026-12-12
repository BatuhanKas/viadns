use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{Name, RData, RecordType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::cache::DnsCache;
use crate::dpi::{write_fragmented, DomainMatcher};
use crate::upstream::DohPool;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const CLIENT_HELLO_READ_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub struct ProxyServer {
    listen_addr: SocketAddr,
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
    matcher: Arc<DomainMatcher>,
    chunk_size: usize,
}

impl ProxyServer {
    pub fn new(
        listen_addr: SocketAddr,
        pool: Arc<DohPool>,
        cache: Arc<DnsCache>,
        matcher: Arc<DomainMatcher>,
        chunk_size: usize,
    ) -> Self {
        Self {
            listen_addr,
            pool,
            cache,
            matcher,
            chunk_size,
        }
    }

    pub async fn run(self) -> Result<()> {
        let listener = TcpListener::bind(self.listen_addr).await?;
        info!(addr = %self.listen_addr, chunk_size = self.chunk_size, "viadns DPI proxy listening");

        loop {
            match listener.accept().await {
                Ok((stream, peer)) => {
                    let pool = Arc::clone(&self.pool);
                    let cache = Arc::clone(&self.cache);
                    let matcher = Arc::clone(&self.matcher);
                    let chunk_size = self.chunk_size;
                    tokio::spawn(async move {
                        if let Err(err) =
                            handle_client(stream, pool, cache, matcher, chunk_size).await
                        {
                            debug!(%peer, error = %err, "proxy connection ended");
                        }
                    });
                }
                Err(err) => {
                    warn!(error = %err, "proxy accept error");
                }
            }
        }
    }
}

async fn handle_client(
    mut client: TcpStream,
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
    matcher: Arc<DomainMatcher>,
    chunk_size: usize,
) -> Result<()> {
    let _ = client.set_nodelay(true);

    let header = read_http_header(&mut client).await?;
    let header_str = std::str::from_utf8(&header)?;
    let request_line = header_str
        .lines()
        .next()
        .ok_or_else(|| anyhow!("empty HTTP request"))?;

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if method != "CONNECT" {
        let _ = client
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    let Some((host, port)) = parse_host_port(target) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let ip = match resolve_host(&host, &pool, &cache).await {
        Ok(ip) => ip,
        Err(err) => {
            debug!(%host, error = %err, "proxy DoH resolution failed");
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Err(err);
        }
    };

    let remote_addr = SocketAddr::new(ip, port);
    let mut upstream = match timeout(CONNECT_TIMEOUT, TcpStream::connect(remote_addr)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Err(err.into());
        }
        Err(_) => {
            let _ = client
                .write_all(b"HTTP/1.1 504 Gateway Timeout\r\nConnection: close\r\n\r\n")
                .await;
            return Err(anyhow!("connect timeout to {remote_addr}"));
        }
    };
    let _ = upstream.set_nodelay(true);

    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;

    if matcher.should_bypass(&host) {
        let mut first = vec![0u8; 4096];
        match timeout(CLIENT_HELLO_READ_TIMEOUT, client.read(&mut first)).await {
            Ok(Ok(0)) | Err(_) => return Ok(()),
            Ok(Ok(n)) => {
                debug!(%host, bytes = n, chunk_size, "fragmenting initial TLS packet");
                write_fragmented(&mut upstream, &first[..n], chunk_size).await?;
            }
            Ok(Err(err)) => return Err(err.into()),
        }
    }

    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

async fn read_http_header(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 1024];

    loop {
        let n = timeout(CLIENT_HELLO_READ_TIMEOUT, stream.read(&mut tmp))
            .await
            .map_err(|_| anyhow!("HTTP header read timeout"))??;
        if n == 0 {
            return Err(anyhow!("connection closed before header end"));
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(buf);
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(anyhow!("HTTP header exceeded limit"));
        }
    }
}

fn parse_host_port(target: &str) -> Option<(String, u16)> {
    if let Some(rest) = target.strip_prefix('[') {
        let (host, port_str) = rest.split_once("]:")?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_string(), port));
    }
    let (host, port_str) = target.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    Some((host.to_string(), port))
}

async fn resolve_host(host: &str, pool: &DohPool, cache: &DnsCache) -> Result<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }

    let name = Name::from_str(&format!("{}.", host.trim_end_matches('.')))?;
    if let Some(ip) = query_record(&name, RecordType::A, pool, cache).await? {
        return Ok(ip);
    }
    if let Some(ip) = query_record(&name, RecordType::AAAA, pool, cache).await? {
        return Ok(ip);
    }

    Err(anyhow!("no A or AAAA record found for {host}"))
}

async fn query_record(
    name: &Name,
    record_type: RecordType,
    pool: &DohPool,
    cache: &DnsCache,
) -> Result<Option<IpAddr>> {
    let mut query = Message::new();
    query.set_id(1);
    query.set_message_type(MessageType::Query);
    query.set_op_code(OpCode::Query);
    query.set_recursion_desired(true);
    query.add_query(Query::query(name.clone(), record_type));

    let resp_bytes = if let Some(cached) = cache.get(&query) {
        cached
    } else {
        let wire = query.to_vec()?;
        let (bytes, _, _) = pool.resolve(&wire).await?;
        cache.insert(&query, &bytes);
        bytes
    };

    let resp = Message::from_vec(&resp_bytes)?;
    let ip = resp
        .answers()
        .iter()
        .find_map(|record| match record.data() {
            Some(RData::A(v4)) => Some(IpAddr::V4(v4.0)),
            Some(RData::AAAA(v6)) => Some(IpAddr::V6(v6.0)),
            _ => None,
        });
    Ok(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_host_port_variants() {
        assert_eq!(
            parse_host_port("discord.com:443"),
            Some(("discord.com".to_string(), 443))
        );
        assert_eq!(
            parse_host_port("[2001:db8::1]:443"),
            Some(("2001:db8::1".to_string(), 443))
        );
        assert_eq!(parse_host_port("badtarget"), None);
        assert_eq!(parse_host_port(":443"), None);
    }
}
