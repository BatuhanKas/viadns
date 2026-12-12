mod cache;
mod config;
mod server;
mod upstream;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::cache::DnsCache;
use crate::config::Config;
use crate::server::DnsServer;
use crate::upstream::DohPool;

#[derive(Debug, Parser)]
#[command(
    name = "viadns",
    about = "Ultra-fast local encrypted DNS resolver for macOS"
)]
struct Cli {
    /// Local UDP/TCP listen address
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

    let cfg = Config {
        listen_addr: cli.listen,
        upstreams,
        timeout: Duration::from_millis(cli.timeout_ms),
        cache_capacity: cli.cache_size,
        min_ttl: Duration::from_secs(5),
        max_ttl: Duration::from_secs(3600),
    };

    let pool = Arc::new(DohPool::new(cfg.upstreams.clone(), cfg.timeout)?);
    let cache = Arc::new(DnsCache::new(cfg.cache_capacity, cfg.min_ttl, cfg.max_ttl));
    let server = DnsServer::new(cfg.listen_addr, pool, cache);

    server.run().await
}
