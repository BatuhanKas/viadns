use std::collections::HashSet;
use std::iter;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{Name, RData, RecordType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::{debug, warn};

use crate::activity::Activity;
use crate::cache::DnsCache;
use crate::dpi::{disguise_host_header, split_tls_record, write_fragmented, DomainMatcher, Method};
use crate::upstream::DohPool;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const NEXT_ADDRESS_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ADDRESSES: usize = 4;
const FIRST_SERVER_HELLO_TIMEOUT: Duration = Duration::from_secs(3);
const RETRY_SERVER_HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the intact ClientHello may stay unanswered before the other methods are tried too.
const SEARCH_DELAY: Duration = Duration::from_secs(2);
const MAX_REMEMBERED_HOSTS: usize = 4096;
const TLS_RECORD_HANDSHAKE: u8 = 0x16;
const HTTP_PORT: u16 = 80;
const PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(200);
/// Tried in this order, so that viadns usually gets the same port again and apps that remember
/// the proxy address keep working.
const FALLBACK_PORTS: [u16; 4] = [18080, 28080, 38080, 48080];
/// The answer to anything that is not a proxy request. Also how viadns recognizes itself.
pub const METHOD_NOT_ALLOWED: &[u8] =
    b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n";
/// Asks the running viadns for its `Activity`. Websites cannot send this method to a local address.
pub const ACTIVITY_REQUEST: &[u8] = b"VIADNS /activity HTTP/1.1\r\n\r\n";
/// What comes before the text in the answer to `ACTIVITY_REQUEST`.
pub const ACTIVITY_ANSWER: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
const CONNECT_ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";

/// Which method to start with. Forgotten when viadns stops, because networks change.
#[derive(Default)]
pub(crate) struct MethodMemory(RwLock<KnownMethods>);

#[derive(Default)]
struct KnownMethods {
    /// Gets past the inspection of the current network.
    network: Method,
    /// Hosts whose servers reject a ClientHello split across TLS records.
    split_intolerant: HashSet<String>,
}

impl MethodMemory {
    fn network_method(&self) -> Method {
        self.0.read().map(|known| known.network).unwrap_or_default()
    }

    fn set_network_method(&self, method: Method) {
        if let Ok(mut known) = self.0.write() {
            known.network = method;
        }
    }

    fn is_split_intolerant(&self, host: &str) -> bool {
        self.0
            .read()
            .is_ok_and(|known| known.split_intolerant.contains(host))
    }

    fn set_split_intolerant(&self, host: &str, intolerant: bool) {
        let Ok(mut known) = self.0.write() else {
            return;
        };
        let hosts = &mut known.split_intolerant;
        if !intolerant {
            hosts.remove(host);
            return;
        }
        if hosts.len() >= MAX_REMEMBERED_HOSTS {
            hosts.clear();
        }
        hosts.insert(host.to_string());
    }
}

pub async fn listen(addr: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(addr)
        .await
        .with_context(|| format!("cannot listen for proxy connections on {addr}"))
}

/// Like `listen`, but moves to another port if a different program uses the wanted one.
pub async fn listen_on_free_port(wanted: SocketAddr) -> Result<TcpListener> {
    for port in iter::once(wanted.port()).chain(FALLBACK_PORTS) {
        let addr = SocketAddr::new(wanted.ip(), port);
        if is_taken(addr).await {
            continue;
        }
        if let Ok(listener) = listen(addr).await {
            return Ok(listener);
        }
    }
    // Port 0 lets the system pick any free port.
    listen(SocketAddr::new(wanted.ip(), 0)).await
}

/// Binding alone is not enough: next to a program that listens on all addresses it can succeed
/// and take that program's local connections away.
async fn is_taken(addr: SocketAddr) -> bool {
    matches!(
        timeout(PORT_PROBE_TIMEOUT, TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

#[derive(Clone, Copy)]
struct Options {
    chunk_size: usize,
    relay_only: bool,
    is_excluded: fn(&str) -> bool,
}

pub struct ProxyServer {
    listener: TcpListener,
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
    matcher: Arc<DomainMatcher>,
    chunk_size: usize,
    is_excluded: fn(&str) -> bool,
    relay_only: Arc<AtomicBool>,
}

impl ProxyServer {
    pub fn new(
        listener: TcpListener,
        pool: Arc<DohPool>,
        cache: Arc<DnsCache>,
        matcher: Arc<DomainMatcher>,
        chunk_size: usize,
        is_excluded: fn(&str) -> bool,
    ) -> Self {
        Self {
            listener,
            pool,
            cache,
            matcher,
            chunk_size,
            is_excluded,
            relay_only: Arc::default(),
        }
    }

    /// Once set, new connections are passed through as if there were no proxy.
    pub fn relay_only_switch(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.relay_only)
    }

    pub async fn run(self) -> Result<()> {
        let memory = Arc::new(MethodMemory::default());
        let activity = Arc::new(Activity::default());

        loop {
            match self.listener.accept().await {
                Ok((stream, peer)) => {
                    let pool = Arc::clone(&self.pool);
                    let cache = Arc::clone(&self.cache);
                    let matcher = Arc::clone(&self.matcher);
                    let memory = Arc::clone(&memory);
                    let activity = Arc::clone(&activity);
                    let options = Options {
                        chunk_size: self.chunk_size,
                        relay_only: self.relay_only.load(Ordering::Relaxed),
                        is_excluded: self.is_excluded,
                    };
                    tokio::spawn(async move {
                        if let Err(err) =
                            handle_client(stream, pool, cache, matcher, memory, activity, options)
                                .await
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
    memory: Arc<MethodMemory>,
    activity: Arc<Activity>,
    options: Options,
) -> Result<()> {
    let _ = client.set_nodelay(true);

    let header = read_http_header(&mut client).await?;
    if let Some((host, port, mut request)) = rewrite_http_request(&header) {
        let is_local = !host.contains('.') || host.parse::<IpAddr>().is_ok();
        let is_untouched = options.relay_only || (options.is_excluded)(&host) || is_local;
        if is_untouched || !matcher.should_bypass(&host) {
            let mut upstream = connect_directly(&mut client, &host, port).await?;
            upstream.write_all(&request).await?;
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            return Ok(());
        }
        disguise_host_header(&mut request);
        let (_, connected) = connect_upstream(&host, port, &pool, &cache).await;
        let upstream = accept_or_refuse(&mut client, &host, connected, &activity).await?;
        return relay_http_request(client, upstream, &host, port, &request, &activity).await;
    }

    let header_str = std::str::from_utf8(&header)?;
    let request_line = header_str
        .lines()
        .next()
        .ok_or_else(|| anyhow!("empty HTTP request"))?;

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if header == ACTIVITY_REQUEST {
        let method = memory.network_method().name();
        let body = format!("{}\nmethod in use: {method}", activity.summary());
        let answer = format!("{ACTIVITY_ANSWER}{body}");
        client.write_all(answer.as_bytes()).await?;
        return Ok(());
    }
    if method != "CONNECT" {
        let _ = client.write_all(METHOD_NOT_ALLOWED).await;
        return Ok(());
    }

    let Some((host, port)) = parse_host_port(target) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    if options.relay_only || (options.is_excluded)(&host) {
        let mut upstream = connect_directly(&mut client, &host, port).await?;
        client.write_all(CONNECT_ESTABLISHED).await?;
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Ok(());
    }

    let (ips, connected) = connect_upstream(&host, port, &pool, &cache).await;
    let mut upstream = accept_or_refuse(&mut client, &host, connected, &activity).await?;

    client.write_all(CONNECT_ESTABLISHED).await?;

    if matcher.should_bypass(&host) {
        let mut first = vec![0u8; 4096];
        let mut peeked = [0u8; 1];
        let client_first = tokio::select! {
            read = client.read(&mut first) => Some(read?),
            // Server-first protocols such as SMTP have no ClientHello to wait for.
            _ = upstream.peek(&mut peeked) => None,
        };
        match client_first {
            Some(0) => return Ok(()),
            Some(n) => {
                let hello = &first[..n];
                let sent =
                    send_client_hello(upstream, &host, hello, options.chunk_size, &memory).await;
                let failed = match &sent {
                    Ok((_, response)) => response
                        .first()
                        .is_some_and(|&kind| kind != TLS_RECORD_HANDSHAKE),
                    Err(_) => true,
                };
                let normal = if failed {
                    send_hello_normally(&host, port, &ips, hello).await
                } else {
                    None
                };
                let response;
                match (&normal, &sent) {
                    (None, Err(err)) => activity.failed(&host, &err.to_string()),
                    (None, Ok(_)) if failed => activity.failed(&host, "refused by the server"),
                    _ => activity.opened(&host),
                }
                (upstream, response) = match normal {
                    Some(opened) => opened,
                    None => sent?,
                };
                client.write_all(&response).await?;
            }
            None => {}
        }
    }

    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Connects to an address from DoH, or the normal way if that is not possible. Also returns the
/// addresses from DoH.
async fn connect_upstream(
    host: &str,
    port: u16,
    pool: &DohPool,
    cache: &DnsCache,
) -> (Vec<IpAddr>, Result<TcpStream>) {
    let (ips, connected) = match resolve_host(host, pool, cache).await {
        Ok(ips) => {
            let connected = connect_to_any(&ips, port).await;
            (ips, connected)
        }
        Err(err) => (Vec::new(), Err(err)),
    };
    let connected = match connected {
        Ok(stream) => Ok(stream),
        Err(err) => connect_normally(host, port, &ips).await.ok_or(err),
    };
    (ips, connected)
}

/// Tells the client if there is no connection.
async fn accept_or_refuse(
    client: &mut TcpStream,
    host: &str,
    connected: Result<TcpStream>,
    activity: &Activity,
) -> Result<TcpStream> {
    match connected {
        Ok(upstream) => {
            let _ = upstream.set_nodelay(true);
            Ok(upstream)
        }
        Err(err) => {
            debug!(%host, error = %err, "proxy connection failed");
            activity.failed(host, &err.to_string());
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            Err(err)
        }
    }
}

async fn relay_http_request(
    mut client: TcpStream,
    mut upstream: TcpStream,
    host: &str,
    port: u16,
    request: &[u8],
    activity: &Activity,
) -> Result<()> {
    upstream.write_all(request).await?;
    if let (Some(location), HTTP_PORT) = (https_location(host, request), port) {
        let mut response = vec![0u8; 4096];
        match upstream.read(&mut response).await {
            Ok(n) if n > 0 => {
                activity.opened(host);
                client.write_all(&response[..n]).await?;
            }
            // Blocked anyway. Over HTTPS there are more ways to get through.
            _ => {
                activity.failed(host, "http blocked, sent to https");
                let redirect = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
                client.write_all(redirect.as_bytes()).await?;
                return Ok(());
            }
        }
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Where a page is over HTTPS. Only for GET, which is safe to send again.
fn https_location(host: &str, request: &[u8]) -> Option<String> {
    let line = request.split(|&byte| byte == b'\r').next()?;
    let path = std::str::from_utf8(line)
        .ok()?
        .strip_prefix("GET ")?
        .split(' ')
        .next()?;
    Some(format!("https://{host}{path}"))
}

/// The last resort for sites viadns cannot open: the addresses an app without viadns would use,
/// unless they were already tried. Covers names that only exist on the local network.
async fn connect_normally(host: &str, port: u16, tried: &[IpAddr]) -> Option<TcpStream> {
    let addrs = timeout(CONNECT_TIMEOUT, lookup_host((host, port)))
        .await
        .ok()?
        .ok()?;
    let ips: Vec<IpAddr> = addrs
        .map(|addr| addr.ip())
        .filter(|ip| !tried.contains(ip))
        .collect();
    let stream = connect_to_any(&ips, port).await.ok()?;
    debug!(%host, "opened the normal way");
    Some(stream)
}

async fn send_hello_normally(
    host: &str,
    port: u16,
    tried: &[IpAddr],
    hello: &[u8],
) -> Option<(TcpStream, Vec<u8>)> {
    split_tls_record(hello)?;
    let mut upstream = connect_normally(host, port, tried).await?;
    let _ = upstream.set_nodelay(true);
    let response = exchange_hello(
        &mut upstream,
        hello,
        Method::Plain,
        FIRST_SERVER_HELLO_TIMEOUT,
    )
    .await
    .ok()?;
    (response[0] == TLS_RECORD_HANDSHAKE).then_some((upstream, response))
}

/// Connects the way an app without a proxy would. Using the system resolver keeps LAN hostnames
/// and captive portals working.
async fn connect_directly(client: &mut TcpStream, host: &str, port: u16) -> Result<TcpStream> {
    let connected = timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| anyhow!("connect timeout to {host}:{port}"))
        .and_then(|res| res.map_err(Into::into));
    match connected {
        Ok(stream) => {
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
        Err(err) => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            Err(err)
        }
    }
}

/// Turns a proxy request (`GET http://host/path`) into the form origin servers expect.
/// Forces `Connection: close` because the client may send its next request for another host.
fn rewrite_http_request(request: &[u8]) -> Option<(String, u16, Vec<u8>)> {
    let head_end = request.windows(4).position(|w| w == b"\r\n\r\n")?;
    let (head, body) = (&request[..head_end], &request[head_end + 4..]);
    let line_end = head
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(head.len());

    let mut parts = std::str::from_utf8(&head[..line_end]).ok()?.split(' ');
    let (method, uri, version) = (parts.next()?, parts.next()?, parts.next()?);
    let (scheme, rest) = uri.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, port) =
        parse_host_port(authority).or_else(|| parse_host_port(&format!("{authority}:80")))?;

    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut out = format!("{method} {slash}{path} {version}\r\n").into_bytes();
    for line in head[line_end..].split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let name = line.split(|&b| b == b':').next().unwrap_or_default();
        let hop_by_hop = [&b"connection"[..], b"proxy-connection", b"keep-alive"]
            .iter()
            .any(|header| name.eq_ignore_ascii_case(header));
        if !line.is_empty() && !hop_by_hop {
            out.extend_from_slice(line);
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(body);
    Some((host, port, out))
}

/// Sends the ClientHello with the method that works on this network, or intact for hosts known to
/// reject split ones. If the server does not answer with a handshake, tries the other form, and if
/// that is blocked as well, all remaining methods.
/// Returns the usable connection and any server bytes already read from it.
pub(crate) async fn send_client_hello(
    mut upstream: TcpStream,
    host: &str,
    hello: &[u8],
    chunk_size: usize,
    memory: &MethodMemory,
) -> Result<(TcpStream, Vec<u8>)> {
    if split_tls_record(hello).is_none() {
        write_fragmented(&mut upstream, hello, chunk_size).await?;
        return Ok((upstream, Vec::new()));
    }

    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let network_method = memory.network_method();
    let split_first = !memory.is_split_intolerant(&host);
    let (first, second) = if split_first {
        (network_method, Method::Plain)
    } else {
        (Method::Plain, network_method)
    };

    let remote_addr = upstream.peer_addr()?;
    let attempt = exchange_hello(&mut upstream, hello, first, FIRST_SERVER_HELLO_TIMEOUT).await;
    if let Ok(response) = attempt {
        if response[0] == TLS_RECORD_HANDSHAKE {
            return Ok((upstream, response));
        }
    }
    drop(upstream);

    debug!(%host, ?first, "ClientHello rejected, retrying in the other form");
    let retry = open_with(second, remote_addr, hello, RETRY_SERVER_HELLO_TIMEOUT);
    tokio::pin!(retry);
    let mut result = timeout(SEARCH_DELAY, &mut retry).await.ok();
    // An answer of any kind means that the server was reached, so nothing is blocked.
    if split_first && !matches!(result, Some(Ok(_))) {
        if let Some((method, opened)) = find_method(remote_addr, hello, network_method).await {
            debug!(%host, ?method, "found a method that works on this network");
            memory.set_network_method(method);
            return Ok(opened);
        }
    }
    if result.is_none() {
        result = Some(retry.await);
    }
    let (upstream, response) = result.ok_or_else(|| anyhow!("no response to ClientHello"))??;
    if response[0] == TLS_RECORD_HANDSHAKE {
        memory.set_split_intolerant(&host, split_first);
    }
    Ok((upstream, response))
}

/// Tries all methods at the same time, except those that just failed. The fastest one wins.
async fn find_method(
    addr: SocketAddr,
    hello: &[u8],
    failed: Method,
) -> Option<(Method, (TcpStream, Vec<u8>))> {
    let hello: Arc<[u8]> = hello.into();
    let mut attempts = JoinSet::new();
    for method in Method::ALL {
        if method != failed && method != Method::Plain {
            let hello = Arc::clone(&hello);
            attempts.spawn(async move {
                let opened = open_with(method, addr, &hello, FIRST_SERVER_HELLO_TIMEOUT).await;
                (method, opened)
            });
        }
    }
    // Dropping the set closes the connections that are not needed any more.
    while let Some(attempt) = attempts.join_next().await {
        if let Ok((method, Ok(opened))) = attempt {
            if opened.1[0] == TLS_RECORD_HANDSHAKE {
                return Some((method, opened));
            }
        }
    }
    None
}

/// Opens a new connection and sends the ClientHello with the method.
async fn open_with(
    method: Method,
    addr: SocketAddr,
    hello: &[u8],
    limit: Duration,
) -> Result<(TcpStream, Vec<u8>)> {
    let mut upstream = timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await??;
    let _ = upstream.set_nodelay(true);
    let response = exchange_hello(&mut upstream, hello, method, limit).await?;
    Ok((upstream, response))
}

/// Returns the first bytes the server sends back, which are never empty.
async fn exchange_hello(
    upstream: &mut TcpStream,
    hello: &[u8],
    method: Method,
    limit: Duration,
) -> Result<Vec<u8>> {
    method.send(upstream, hello).await?;
    let mut response = vec![0u8; 4096];
    let n = timeout(limit, upstream.read(&mut response))
        .await
        .map_err(|_| anyhow!("no response to ClientHello"))??;
    if n == 0 {
        return Err(anyhow!("connection closed after ClientHello"));
    }
    response.truncate(n);
    Ok(response)
}

async fn read_http_header(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 1024];

    loop {
        let n = timeout(HEADER_READ_TIMEOUT, stream.read(&mut tmp))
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

/// Tries the addresses of a site in order, as browsers do, because one of them may be down.
async fn connect_to_any(ips: &[IpAddr], port: u16) -> Result<TcpStream> {
    let ips = &ips[..ips.len().min(MAX_ADDRESSES)];
    let mut last_err = anyhow!("no address to connect to");
    for (index, &ip) in ips.iter().enumerate() {
        let is_last = index + 1 == ips.len();
        let limit = if is_last {
            CONNECT_TIMEOUT
        } else {
            NEXT_ADDRESS_TIMEOUT
        };
        let addr = SocketAddr::new(ip, port);
        match timeout(limit, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(err)) => last_err = anyhow!("cannot connect to {addr}: {err}"),
            Err(_) => last_err = anyhow!("connect timeout to {addr}"),
        }
    }
    Err(last_err)
}

async fn resolve_host(host: &str, pool: &DohPool, cache: &DnsCache) -> Result<Vec<IpAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }

    let name = Name::from_str(&format!("{}.", host.trim_end_matches('.')))?;
    for record_type in [RecordType::A, RecordType::AAAA] {
        let ips = query_records(&name, record_type, pool, cache).await?;
        if !ips.is_empty() {
            return Ok(ips);
        }
    }

    Err(anyhow!("no address found"))
}

async fn query_records(
    name: &Name,
    record_type: RecordType,
    pool: &DohPool,
    cache: &DnsCache,
) -> Result<Vec<IpAddr>> {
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
    let ips = resp
        .answers()
        .iter()
        .filter_map(|record| match record.data() {
            Some(RData::A(v4)) => Some(IpAddr::V4(v4.0)),
            Some(RData::AAAA(v6)) => Some(IpAddr::V6(v6.0)),
            _ => None,
        })
        .collect();
    Ok(ips)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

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

    #[derive(Clone, Copy)]
    enum Peer {
        AcceptsAnything,
        RejectsSplitHello,
        RejectsIntactHello,
        StallsOnSplitHello,
        /// A network that joins two records but gives up on more, and drops the connection.
        BlocksUpToTwoRecords,
        /// The same, but it never answers.
        SwallowsUpToTwoRecords,
        BlocksEverything,
    }

    /// Fake TLS server that answers a ClientHello the way real servers and DPI boxes do.
    async fn spawn_tls_peer(peer: Peer) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&connections);
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut record = [0u8; 5];
                    stream.read_exact(&mut record).await.unwrap();
                    let len = u16::from_be_bytes([record[3], record[4]]) as usize;
                    let mut payload = vec![0u8; len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let handshake_len = u16::from_be_bytes([payload[2], payload[3]]) as usize;
                    let split = handshake_len + 4 > len;

                    match (peer, split) {
                        (Peer::RejectsSplitHello, true) | (Peer::RejectsIntactHello, false) => {
                            stream.write_all(&[0x15, 3, 3, 0, 2, 2, 47]).await.unwrap();
                        }
                        (Peer::StallsOnSplitHello, true) => std::future::pending().await,
                        (Peer::BlocksEverything, _) => {}
                        (Peer::BlocksUpToTwoRecords | Peer::SwallowsUpToTwoRecords, _)
                            if records_in_hello(&mut stream, &payload).await <= 2 =>
                        {
                            if matches!(peer, Peer::SwallowsUpToTwoRecords) {
                                std::future::pending::<()>().await;
                            }
                        }
                        _ => {
                            stream.write_all(SERVER_HELLO).await.unwrap();
                            let mut rest = Vec::new();
                            let _ = stream.read_to_end(&mut rest).await;
                        }
                    }
                });
            }
        });
        (addr, connections)
    }

    /// Reads the rest of a ClientHello of which the first record is already there.
    async fn records_in_hello(stream: &mut TcpStream, first: &[u8]) -> usize {
        let hello_len = 4 + usize::from(u16::from_be_bytes([first[2], first[3]]));
        let (mut received, mut records) = (first.len(), 1);
        while received < hello_len {
            let mut header = [0u8; 5];
            stream.read_exact(&mut header).await.unwrap();
            let len = usize::from(u16::from_be_bytes([header[3], header[4]]));
            stream.read_exact(&mut vec![0u8; len]).await.unwrap();
            received += len;
            records += 1;
        }
        records
    }

    const SERVER_HELLO: &[u8] = &[0x16, 3, 3, 0, 1, 2];

    async fn first_response(peer: SocketAddr, host: &str, hosts: &MethodMemory) -> Vec<u8> {
        let upstream = TcpStream::connect(peer).await.unwrap();
        let hello = crate::dpi::tests::build_client_hello(host);
        let (_, response) = send_client_hello(upstream, host, &hello, 3, hosts)
            .await
            .unwrap();
        response
    }

    #[tokio::test]
    async fn opens_sites_the_normal_way_when_doh_does_not_know_them() {
        // DoH is unreachable in these tests, so only the system can resolve this name.
        let (addr, _) = spawn_tls_peer(Peer::AcceptsAnything).await;
        let target = format!("localhost:{}", addr.port());
        let mut client = connect_through_proxy(&target, false, |_| false).await;

        let mut established = vec![0u8; CONNECT_ESTABLISHED.len()];
        client.read_exact(&mut established).await.unwrap();
        assert_eq!(established, CONNECT_ESTABLISHED);
        let hello = crate::dpi::tests::build_client_hello("localhost");
        client.write_all(&hello).await.unwrap();
        let mut response = vec![0u8; SERVER_HELLO.len()];
        client.read_exact(&mut response).await.unwrap();
        assert_eq!(response, SERVER_HELLO);
    }

    #[tokio::test]
    async fn sends_hello_normally_only_to_addresses_not_tried_before() {
        let (addr, connections) = spawn_tls_peer(Peer::RejectsSplitHello).await;
        let hello = crate::dpi::tests::build_client_hello("localhost");
        let send = |tried: Vec<IpAddr>, hello: Vec<u8>| async move {
            send_hello_normally("localhost", addr.port(), &tried, &hello)
                .await
                .map(|(_, response)| response)
        };
        assert_eq!(
            send(Vec::new(), hello.clone()).await.as_deref(),
            Some(SERVER_HELLO)
        );
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        let loopback = vec![addr.ip(), IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1])];
        assert_eq!(send(loopback, hello).await, None);
        assert_eq!(send(Vec::new(), b"not tls".to_vec()).await, None);
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn connects_to_the_next_address_when_one_is_down() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // Nothing listens on this port of the IPv6 loopback address.
        let down = IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1]);

        let stream = connect_to_any(&[down, addr.ip()], addr.port())
            .await
            .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), addr);
        assert!(connect_to_any(&[down], addr.port()).await.is_err());
        assert!(connect_to_any(&[], addr.port()).await.is_err());
    }

    #[tokio::test]
    async fn moves_to_another_port_when_the_wanted_one_is_taken() {
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wanted = free.local_addr().unwrap();
        drop(free);
        let listener = listen_on_free_port(wanted).await.unwrap();
        assert_eq!(listener.local_addr().unwrap(), wanted);
        drop(listener);

        // Listening on all addresses, as development servers often do.
        let _other = TcpListener::bind(("0.0.0.0", wanted.port())).await.unwrap();
        let listener = listen_on_free_port(wanted).await.unwrap();
        let moved = listener.local_addr().unwrap();
        assert_eq!(moved.ip(), wanted.ip());
        assert_ne!(moved.port(), wanted.port());
    }

    #[test]
    fn rewrites_absolute_http_request_for_origin() {
        let request = b"POST http://example.com/a?b=1 HTTP/1.1\r\nHost: example.com\r\n\
            Proxy-Connection: keep-alive\r\nconnection: keep-alive\r\nX-Raw: \xff\r\n\r\nbody\xfe";
        let (host, port, rewritten) = rewrite_http_request(request).unwrap();
        assert_eq!((host.as_str(), port), ("example.com", 80));
        assert_eq!(
            rewritten,
            b"POST /a?b=1 HTTP/1.1\r\nHost: example.com\r\nX-Raw: \xff\r\n\
            Connection: close\r\n\r\nbody\xfe"
        );
    }

    #[test]
    fn parses_http_authority_variants() {
        let target = |uri: &str| {
            let request = format!("GET {uri} HTTP/1.1\r\n\r\n");
            rewrite_http_request(request.as_bytes()).map(|(host, port, bytes)| {
                let line = String::from_utf8(bytes).unwrap();
                let path = line.split(' ').nth(1).unwrap().to_string();
                (host, port, path)
            })
        };
        let expect = |host: &str, port, path: &str| Some((host.into(), port, path.into()));
        assert_eq!(target("http://a.com"), expect("a.com", 80, "/"));
        assert_eq!(target("HTTP://a.com:81/x"), expect("a.com", 81, "/x"));
        assert_eq!(target("http://a.com?q=/1"), expect("a.com", 80, "/?q=/1"));
        assert_eq!(target("http://[::1]/x"), expect("::1", 80, "/x"));
        assert_eq!(target("http://[::1]:81/x"), expect("::1", 81, "/x"));
        assert_eq!(target("/x"), None);
        assert_eq!(target("https://a.com/"), None);
        assert_eq!(target("http:///x"), None);
    }

    async fn connect_through_proxy(
        target: &str,
        relay_only: bool,
        is_excluded: fn(&str) -> bool,
    ) -> TcpStream {
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(proxy.local_addr().unwrap())
            .await
            .unwrap();
        let (accepted, _) = proxy.accept().await.unwrap();
        let pool = DohPool::new(vec!["https://127.0.0.1/".into()], CONNECT_TIMEOUT).unwrap();
        let cache = DnsCache::new(1, Duration::ZERO, Duration::ZERO);
        tokio::spawn(handle_client(
            accepted,
            Arc::new(pool),
            Arc::new(cache),
            Arc::new(DomainMatcher::new(true, Vec::new())),
            Arc::default(),
            Arc::default(),
            Options {
                chunk_size: 3,
                relay_only,
                is_excluded,
            },
        ));
        let request = format!("CONNECT {target} HTTP/1.1\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        client
    }

    #[tokio::test]
    async fn relay_only_and_excluded_sites_pass_hello_through_unsplit_and_without_doh() {
        passes_hello_through_untouched(true, |_| false).await;
        passes_hello_through_untouched(false, |host| host == "localhost").await;
    }

    async fn passes_hello_through_untouched(relay_only: bool, is_excluded: fn(&str) -> bool) {
        let (addr, connections) = spawn_tls_peer(Peer::RejectsSplitHello).await;
        let target = format!("localhost:{}", addr.port());
        let mut client = connect_through_proxy(&target, relay_only, is_excluded).await;

        let mut established = vec![0u8; CONNECT_ESTABLISHED.len()];
        client.read_exact(&mut established).await.unwrap();
        assert_eq!(established, CONNECT_ESTABLISHED);

        let hello = crate::dpi::tests::build_client_hello("discord.com");
        client.write_all(&hello).await.unwrap();
        let mut response = vec![0u8; SERVER_HELLO.len()];
        client.read_exact(&mut response).await.unwrap();
        assert_eq!(response, SERVER_HELLO);
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn relays_server_first_protocols_without_waiting_for_client() {
        let remote = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let remote_addr = remote.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = remote.accept().await.unwrap();
            stream.write_all(b"220 ready").await.unwrap();
        });

        let mut client = connect_through_proxy(&remote_addr.to_string(), false, |_| false).await;
        let mut reply = String::new();
        timeout(Duration::from_secs(2), client.read_to_string(&mut reply))
            .await
            .expect("banner should be relayed immediately")
            .unwrap();
        assert!(reply.ends_with("\r\n\r\n220 ready"));
    }

    #[tokio::test]
    async fn keeps_split_hello_when_server_accepts_it() {
        let hosts = MethodMemory::default();
        let (addr, connections) = spawn_tls_peer(Peer::RejectsIntactHello).await;
        assert_eq!(
            first_response(addr, "discord.com", &hosts).await,
            SERVER_HELLO
        );
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        let (addr, connections) = spawn_tls_peer(Peer::AcceptsAnything).await;
        assert_eq!(
            first_response(addr, "example.com", &hosts).await,
            SERVER_HELLO
        );
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn retries_intact_hello_and_remembers_intolerant_host() {
        for peer in [Peer::RejectsSplitHello, Peer::StallsOnSplitHello] {
            let hosts = MethodMemory::default();
            let (addr, connections) = spawn_tls_peer(peer).await;
            assert_eq!(
                first_response(addr, "posta.edu.tr", &hosts).await,
                SERVER_HELLO
            );
            assert_eq!(connections.load(Ordering::SeqCst), 2);

            assert_eq!(
                first_response(addr, "posta.edu.tr", &hosts).await,
                SERVER_HELLO
            );
            assert_eq!(connections.load(Ordering::SeqCst), 3);
        }
    }

    #[tokio::test]
    async fn returns_to_split_hello_when_remembered_host_gets_blocked() {
        let hosts = MethodMemory::default();
        hosts.set_split_intolerant("discord.com", true);
        let (addr, _) = spawn_tls_peer(Peer::RejectsIntactHello).await;
        assert_eq!(
            first_response(addr, "discord.com", &hosts).await,
            SERVER_HELLO
        );
        assert!(!hosts.is_split_intolerant("discord.com"));
    }

    #[tokio::test]
    async fn finds_another_method_when_the_usual_one_is_blocked_and_keeps_it() {
        for peer in [Peer::BlocksUpToTwoRecords, Peer::SwallowsUpToTwoRecords] {
            let memory = MethodMemory::default();
            let (addr, connections) = spawn_tls_peer(peer).await;
            assert_eq!(
                first_response(addr, "gateway.discord.gg", &memory).await,
                SERVER_HELLO
            );
            assert_eq!(memory.network_method(), Method::ManyRecords);
            assert!(!memory.is_split_intolerant("gateway.discord.gg"));

            let used = connections.load(Ordering::SeqCst);
            assert_eq!(
                first_response(addr, "cdn.discordapp.com", &memory).await,
                SERVER_HELLO
            );
            assert_eq!(connections.load(Ordering::SeqCst), used + 1);
        }
    }

    #[tokio::test]
    async fn keeps_the_method_when_nothing_gets_through() {
        let memory = MethodMemory::default();
        let (addr, _) = spawn_tls_peer(Peer::BlocksEverything).await;
        let upstream = TcpStream::connect(addr).await.unwrap();
        let hello = crate::dpi::tests::build_client_hello("discord.com");
        assert!(
            send_client_hello(upstream, "discord.com", &hello, 3, &memory)
                .await
                .is_err()
        );
        assert_eq!(memory.network_method(), Method::Records);
        assert!(!memory.is_split_intolerant("discord.com"));
    }

    #[tokio::test]
    async fn tells_what_happened_to_discord_connections() {
        let (addr, _) = spawn_tls_peer(Peer::AcceptsAnything).await;
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let pool = DohPool::new(vec!["https://127.0.0.1/".into()], CONNECT_TIMEOUT).unwrap();
        let server = ProxyServer::new(
            proxy,
            Arc::new(pool),
            Arc::new(DnsCache::new(1, Duration::ZERO, Duration::ZERO)),
            Arc::new(DomainMatcher::new(true, Vec::new())),
            3,
            |_| false,
        );
        tokio::spawn(server.run());

        let mut client = TcpStream::connect(proxy_addr).await.unwrap();
        let request = format!("CONNECT localhost:{} HTTP/1.1\r\n\r\n", addr.port());
        client.write_all(request.as_bytes()).await.unwrap();
        let mut established = vec![0u8; CONNECT_ESTABLISHED.len()];
        client.read_exact(&mut established).await.unwrap();
        let hello = crate::dpi::tests::build_client_hello("localhost");
        client.write_all(&hello).await.unwrap();
        client.read_exact(&mut [0u8; 6]).await.unwrap();

        let mut client = TcpStream::connect(proxy_addr).await.unwrap();
        client.write_all(ACTIVITY_REQUEST).await.unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).await.unwrap();
        assert_eq!(
            answer.strip_prefix(ACTIVITY_ANSWER),
            Some("none to Discord\nother sites: 1 opened\nmethod in use: records (default)")
        );
    }

    async fn answer_to_http_request(answer: Option<&'static [u8]>) -> (String, String) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let received = tokio::spawn(async move {
            let (mut stream, _) = server.accept().await.unwrap();
            let request = read_http_header(&mut stream).await.unwrap();
            if let Some(answer) = answer {
                stream.write_all(answer).await.unwrap();
            }
            String::from_utf8(request).unwrap()
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut app = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (client, _) = listener.accept().await.unwrap();
        let upstream = TcpStream::connect(addr).await.unwrap();
        let mut request = b"GET /a?b=1 HTTP/1.1\r\nHost: example.com\r\n\r\n".to_vec();
        disguise_host_header(&mut request);
        let activity = Activity::default();
        // Ends only when the app closes its side, so it must not hold up reading the reply.
        let relay = relay_http_request(
            client,
            upstream,
            "example.com",
            HTTP_PORT,
            &request,
            &activity,
        );
        let read = async {
            let mut reply = String::new();
            app.read_to_string(&mut reply).await.unwrap();
            drop(app);
            reply
        };
        let (relayed, reply) = tokio::join!(relay, read);
        relayed.unwrap();
        (received.await.unwrap(), reply)
    }

    #[tokio::test]
    async fn opens_http_pages_or_sends_them_to_https_when_blocked() {
        let page = b"HTTP/1.1 200 OK\r\n\r\nhello";
        let (request, reply) = answer_to_http_request(Some(page)).await;
        assert!(request.contains("\r\nhoSt: example.com\r\n"));
        assert_eq!(reply.as_bytes(), page);

        let (_, reply) = answer_to_http_request(None).await;
        assert!(reply.starts_with("HTTP/1.1 307 "));
        assert!(reply.contains("\r\nLocation: https://example.com/a?b=1\r\n"));
    }
}
