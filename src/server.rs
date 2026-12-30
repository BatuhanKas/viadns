use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use hickory_proto::op::{Message, ResponseCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tracing::{debug, info, warn};

use crate::cache::DnsCache;
use crate::upstream::DohPool;

pub struct DnsServer {
    udp: Arc<UdpSocket>,
    tcp: TcpListener,
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
}

impl DnsServer {
    pub async fn bind(
        listen_addr: SocketAddr,
        pool: Arc<DohPool>,
        cache: Arc<DnsCache>,
    ) -> Result<Self> {
        let context = || format!("cannot listen for DNS on {listen_addr}");
        let udp = UdpSocket::bind(listen_addr).await.with_context(context)?;
        let tcp = TcpListener::bind(listen_addr).await.with_context(context)?;
        info!(addr = %listen_addr, "viadns listening on UDP and TCP");

        Ok(Self {
            udp: Arc::new(udp),
            tcp,
            pool,
            cache,
        })
    }

    pub async fn run(self) -> Result<()> {
        let Self {
            udp,
            tcp,
            pool,
            cache,
        } = self;

        // Not spawned, so dropping this future closes both sockets.
        let udp_loop = {
            let pool = Arc::clone(&pool);
            let cache = Arc::clone(&cache);
            async move {
                let mut buf = vec![0u8; 4096];
                loop {
                    match udp.recv_from(&mut buf).await {
                        Ok((len, peer)) => {
                            let packet = buf[..len].to_vec();
                            let udp = Arc::clone(&udp);
                            let pool = Arc::clone(&pool);
                            let cache = Arc::clone(&cache);
                            tokio::spawn(async move {
                                if let Some(resp) = handle_query(&packet, &pool, &cache).await {
                                    if let Err(e) = udp.send_to(&resp, peer).await {
                                        debug!(%peer, error = %e, "UDP send failed");
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            warn!(error = %e, "UDP recv error");
                        }
                    }
                }
            }
        };

        let tcp_loop = async move {
            loop {
                match tcp.accept().await {
                    Ok((stream, peer)) => {
                        let pool = Arc::clone(&pool);
                        let cache = Arc::clone(&cache);
                        tokio::spawn(async move {
                            if let Err(e) = handle_tcp_conn(stream, pool, cache).await {
                                debug!(%peer, error = %e, "TCP connection ended");
                            }
                        });
                    }
                    Err(e) => {
                        warn!(error = %e, "TCP accept error");
                    }
                }
            }
        };

        tokio::select! {
            () = udp_loop => {}
            () = tcp_loop => {}
        }

        Ok(())
    }
}

async fn handle_tcp_conn(
    mut stream: TcpStream,
    pool: Arc<DohPool>,
    cache: Arc<DnsCache>,
) -> Result<()> {
    let _ = stream.set_nodelay(true);
    loop {
        let mut len_buf = [0u8; 2];
        if stream.read_exact(&mut len_buf).await.is_err() {
            return Ok(());
        }
        let msg_len = u16::from_be_bytes(len_buf) as usize;
        if msg_len == 0 || msg_len > 65535 {
            return Ok(());
        }

        let mut query = vec![0u8; msg_len];
        stream.read_exact(&mut query).await?;

        if let Some(resp) = handle_query(&query, &pool, &cache).await {
            let resp_len = (resp.len() as u16).to_be_bytes();
            stream.write_all(&resp_len).await?;
            stream.write_all(&resp).await?;
        }
    }
}

pub(crate) async fn handle_query(
    packet: &[u8],
    pool: &DohPool,
    cache: &DnsCache,
) -> Option<Vec<u8>> {
    let start = Instant::now();
    let query = Message::from_vec(packet).ok()?;
    let qname = query
        .queries()
        .first()
        .map(|q| format!("{} {:?}", q.name(), q.query_type()))
        .unwrap_or_else(|| "<empty>".to_string());

    if let Some(cached) = cache.get(&query) {
        debug!(query = %qname, elapsed_us = start.elapsed().as_micros(), "cache hit");
        return Some(cached);
    }

    match pool.resolve(packet).await {
        Ok((resp, upstream, elapsed)) => {
            cache.insert(&query, &resp);
            debug!(
                query = %qname,
                %upstream,
                elapsed_ms = elapsed.as_secs_f64() * 1000.0,
                "cache miss -> resolved"
            );
            Some(resp)
        }
        Err(e) => {
            warn!(query = %qname, error = %e, "resolution failed, returning SERVFAIL");
            let mut fail = Message::error_msg(query.id(), query.op_code(), ResponseCode::ServFail);
            fail.set_recursion_desired(query.recursion_desired());
            fail.set_recursion_available(true);
            fail.to_vec().ok()
        }
    }
}
