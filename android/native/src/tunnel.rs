use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ipstack::{IpStack, IpStackConfig, IpStackStream, IpStackTcpStream, IpStackUdpStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use crate::cache::DnsCache;
use crate::config::Config;
use crate::dpi::{disguise_host_header, find_client_hello_sni};
use crate::proxy::{send_client_hello, MethodMemory};
use crate::server::handle_query;
use crate::tun::TunDevice;
use crate::upstream::DohPool;

/// Must match the values in `ViaVpnService.java`.
const MTU: u16 = 1500;
const DNS_ADDR: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 111, 222, 2));

const DNS_PORT: u16 = 53;
const HTTP_PORT: u16 = 80;
const QUIC_PORT: u16 = 443;
const DOH_TIMEOUT: Duration = Duration::from_millis(2500);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HELLO_COMPLETION_TIMEOUT: Duration = Duration::from_secs(2);
const UDP_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const TLS_RECORD_HANDSHAKE: u8 = 0x16;
const MAX_TLS_RECORD: usize = 5 + 16 * 1024;

#[derive(Clone)]
pub struct Tunnel {
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
    memory: Arc<MethodMemory>,
}

impl Tunnel {
    pub fn new() -> Result<Self> {
        Ok(Self {
            pool: Arc::new(DohPool::new(Config::default_upstreams(), DOH_TIMEOUT)?),
            cache: Arc::new(DnsCache::new(
                2048,
                Duration::from_secs(5),
                Duration::from_secs(3600),
            )),
            memory: Arc::default(),
        })
    }

    pub async fn run(self, device: TunDevice) -> Result<()> {
        let mut config = IpStackConfig::default();
        config.mtu(MTU)?.udp_timeout(UDP_IDLE_TIMEOUT);
        let mut stack = IpStack::new(config, device);
        log::info!("tunnel running");

        loop {
            let tunnel = self.clone();
            match stack.accept().await? {
                IpStackStream::Tcp(stream) => {
                    tokio::spawn(async move {
                        let peer = stream.peer_addr();
                        if let Err(err) = tunnel.relay_tcp(stream).await {
                            log::debug!("TCP {peer} ended: {err:#}");
                        }
                    });
                }
                IpStackStream::Udp(stream) => {
                    tokio::spawn(async move {
                        let peer = stream.peer_addr();
                        if let Err(err) = tunnel.relay_udp(stream).await {
                            log::debug!("UDP {peer} ended: {err:#}");
                        }
                    });
                }
                _ => {}
            }
        }
    }

    async fn relay_tcp(&self, mut app: IpStackTcpStream) -> Result<()> {
        let peer = app.peer_addr();
        if peer.port() == DNS_PORT {
            return self.serve_dns_tcp(app).await;
        }
        if peer.ip() == DNS_ADDR {
            return Ok(());
        }

        let mut upstream = timeout(CONNECT_TIMEOUT, TcpStream::connect(peer)).await??;
        let _ = upstream.set_nodelay(true);

        let mut peeked = [0u8; 1];
        let mut first = vec![0u8; 4096];
        let app_first = tokio::select! {
            read = app.read(&mut first) => Some(read?),
            _ = upstream.peek(&mut peeked) => None,
        };
        if let Some(n) = app_first {
            if n == 0 {
                return Ok(());
            }
            first.truncate(n);
            complete_tls_record(&mut app, &mut first).await?;
            if let Some(sni) = find_client_hello_sni(&first) {
                let host = String::from_utf8_lossy(&first[sni]).into_owned();
                let response;
                (upstream, response) =
                    send_client_hello(upstream, &host, &first, 1, &self.memory).await?;
                app.write_all(&response).await?;
            } else {
                if peer.port() == HTTP_PORT {
                    disguise_host_header(&mut first);
                }
                upstream.write_all(&first).await?;
            }
        }

        let copied = tokio::io::copy_bidirectional(&mut app, &mut upstream).await;
        log::debug!("TCP {peer} relayed: {copied:?}");
        let _ = app.shutdown().await;
        Ok(())
    }

    async fn serve_dns_tcp(&self, mut app: IpStackTcpStream) -> Result<()> {
        loop {
            let len = app.read_u16().await?;
            let mut query = vec![0u8; len as usize];
            app.read_exact(&mut query).await?;
            let Some(response) = handle_query(&query, &self.pool, &self.cache).await else {
                return Ok(());
            };
            app.write_u16(response.len() as u16).await?;
            app.write_all(&response).await?;
        }
    }

    async fn relay_udp(&self, mut app: IpStackUdpStream) -> Result<()> {
        let peer = app.peer_addr();
        if peer.port() == DNS_PORT {
            let mut buf = vec![0u8; MTU as usize];
            loop {
                let n = app.read(&mut buf).await?;
                if n == 0 {
                    return Ok(());
                }
                if let Some(response) = handle_query(&buf[..n], &self.pool, &self.cache).await {
                    app.write_all(&response).await?;
                }
            }
        }
        // Dropping QUIC makes apps fall back to TCP, where the ClientHello can be split.
        if peer.port() == QUIC_PORT || peer.ip() == DNS_ADDR {
            return Ok(());
        }

        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?;
        socket.connect(peer).await?;
        let mut from_app = vec![0u8; MTU as usize];
        let mut from_peer = vec![0u8; u16::MAX as usize];
        loop {
            tokio::select! {
                read = app.read(&mut from_app) => match read? {
                    0 => return Ok(()),
                    n => { socket.send(&from_app[..n]).await?; }
                },
                received = socket.recv(&mut from_peer) => {
                    app.write_all(&from_peer[..received?]).await?;
                }
            }
        }
    }
}

/// A ClientHello with post-quantum keys spans several packets, but it can only be split as a whole.
async fn complete_tls_record(app: &mut IpStackTcpStream, buf: &mut Vec<u8>) -> Result<()> {
    if buf[0] != TLS_RECORD_HANDSHAKE {
        return Ok(());
    }
    let read_rest = async {
        while buf.len() < 5 || buf.len() < record_len(buf) {
            if app.read_buf(buf).await? == 0 {
                break;
            }
        }
        std::io::Result::Ok(())
    };
    // On timeout the bytes received so far are forwarded unsplit.
    timeout(HELLO_COMPLETION_TIMEOUT, read_rest)
        .await
        .unwrap_or(Ok(()))?;
    Ok(())
}

fn record_len(buf: &[u8]) -> usize {
    (5 + u16::from_be_bytes([buf[3], buf[4]]) as usize).min(MAX_TLS_RECORD)
}
