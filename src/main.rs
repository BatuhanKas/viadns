mod cache;
mod config;
mod dpi;
mod proxy;
mod server;
mod upstream;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::cache::DnsCache;
use crate::config::{Config, ProxyConfig};
use crate::dpi::DomainMatcher;
use crate::proxy::ProxyServer;
use crate::server::DnsServer;
use crate::upstream::DohPool;

#[derive(Debug, Parser)]
#[command(
    name = "viadns",
    about = "Ultra-fast local encrypted DNS resolver and DPI bypass proxy for macOS"
)]
struct Cli {
    /// Local UDP/TCP DNS listen address
    #[arg(short, long, default_value = "127.0.0.1:1053")]
    listen: SocketAddr,

    /// Custom DoH upstream URLs (can be passed multiple times)
    #[arg(short, long)]
    upstream: Vec<String>,

    /// Per-upstream request timeout in milliseconds
    #[arg(long, default_value_t = 2500)]
    timeout_ms: u64,

    /// Maximum cached DNS entries
    #[arg(long, default_value_t = 8192)]
    cache_size: usize,

    /// Local HTTP CONNECT DPI-bypass proxy listen address
    #[arg(long, default_value = "127.0.0.1:8080")]
    proxy_listen: SocketAddr,

    /// Disable the local DPI-bypass proxy
    #[arg(long, default_value_t = false)]
    no_proxy: bool,

    /// Leading fragment chunk size in bytes for TLS ClientHello splitting
    #[arg(long, default_value_t = 3)]
    dpi_chunk_size: usize,

    /// Apply TLS fragmentation to all proxied domains instead of only the bypass list
    #[arg(long, default_value_t = false)]
    bypass_all: bool,

    /// Extra domain suffixes to apply DPI bypass to (can be passed multiple times)
    #[arg(long)]
    bypass_domain: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    let upstreams = if cli.upstream.is_empty() {
        Config::default_upstreams()
    } else {
        cli.upstream
    };

    let proxy = if cli.no_proxy {
        None
    } else {
        let mut domains = Config::default_bypass_domains();
        domains.extend(cli.bypass_domain);
        Some(ProxyConfig {
            listen_addr: cli.proxy_listen,
            chunk_size: cli.dpi_chunk_size.max(1),
            bypass_all: cli.bypass_all,
            bypass_domains: domains,
        })
    };

    let cfg = Config {
        listen_addr: cli.listen,
        upstreams,
        timeout: Duration::from_millis(cli.timeout_ms),
        cache_capacity: cli.cache_size,
        min_ttl: Duration::from_secs(5),
        max_ttl: Duration::from_secs(3600),
        proxy,
    };

    let pool = Arc::new(DohPool::new(cfg.upstreams.clone(), cfg.timeout)?);
    let cache = Arc::new(DnsCache::new(cfg.cache_capacity, cfg.min_ttl, cfg.max_ttl));
    let dns_server = DnsServer::new(cfg.listen_addr, Arc::clone(&pool), Arc::clone(&cache));

    if let Some(proxy_cfg) = cfg.proxy {
        let matcher = Arc::new(DomainMatcher::new(
            proxy_cfg.bypass_all,
            proxy_cfg.bypass_domains,
        ));
        let proxy_server = ProxyServer::new(
            proxy_cfg.listen_addr,
            Arc::clone(&pool),
            Arc::clone(&cache),
            matcher,
            proxy_cfg.chunk_size,
        );

        tokio::select! {
            res = dns_server.run() => res,
            res = proxy_server.run() => res,
            _ = tokio::signal::ctrl_c() => {
                info!("shutdown signal received");
                Ok(())
            }
        }
    } else {
        dns_server.run().await
    }
}
