mod cache;
mod config;
mod diagnostics;
mod dpi;
mod launchd;
mod macos;
mod proxy;
mod server;
mod upstream;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::cache::DnsCache;
use crate::config::{Config, ProxyConfig};
use crate::dpi::DomainMatcher;
use crate::macos::ProxyGuard;
use crate::proxy::ProxyServer;
use crate::server::DnsServer;
use crate::upstream::DohPool;

#[derive(Debug, Parser)]
#[command(
    name = "viadns",
    about = "Ultra-fast local encrypted DNS resolver and DPI bypass proxy for macOS"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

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

    /// Automatically configure and restore macOS system HTTPS proxy while running
    #[arg(long, default_value_t = false)]
    system_proxy: bool,

    /// Explicit macOS network service name (e.g. Wi-Fi); auto-detected if omitted
    #[arg(long)]
    service: Option<String>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Enable macOS system HTTPS proxy pointing to viadns
    ProxyOn {
        #[arg(long)]
        service: Option<String>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
    /// Disable macOS system HTTPS proxy
    ProxyOff {
        #[arg(long)]
        service: Option<String>,
    },
    /// Manage the macOS launchd background agent
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Run DoH, Discord DPI bypass, UDP/STUN, and macOS diagnostics
    Doctor,
    /// Benchmark DoH upstream latency (warm steady-state RTT)
    Bench {
        /// Domain to resolve during the benchmark
        #[arg(long, default_value = "discord.com")]
        domain: String,
        /// Number of measured rounds per upstream
        #[arg(long, default_value_t = 5)]
        rounds: usize,
    },
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Install and start ~/Library/LaunchAgents/com.viadns.agent.plist
    Install {
        /// Extra arguments forwarded to viadns (pass after --)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Stop and remove the launchd agent
    Uninstall,
    /// Print launchd agent installation and runtime status
    Status,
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

    if let Some(cmd) = cli.command {
        return handle_command(cmd, &upstreams, cli.dpi_chunk_size).await;
    }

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

    let mut proxy_guard = if cli.system_proxy {
        if let Some(proxy_cfg) = &cfg.proxy {
            let service = macos::resolve_service_name(cli.service.as_deref())?;
            let host = proxy_cfg.listen_addr.ip().to_string();
            let port = proxy_cfg.listen_addr.port();
            Some(ProxyGuard::enable(&service, &host, port)?)
        } else {
            None
        }
    } else {
        None
    };

    let result = if let Some(proxy_cfg) = cfg.proxy {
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
    };

    if let Some(guard) = proxy_guard.as_mut() {
        guard.restore();
    }

    result
}

async fn handle_command(cmd: Commands, upstreams: &[String], dpi_chunk_size: usize) -> Result<()> {
    match cmd {
        Commands::ProxyOn {
            service,
            host,
            port,
        } => {
            let name = macos::resolve_service_name(service.as_deref())?;
            macos::set_secure_web_proxy(&name, &host, port)?;
            info!(service = %name, %host, port, "enabled macOS system HTTPS proxy");
            Ok(())
        }
        Commands::ProxyOff { service } => {
            let name = macos::resolve_service_name(service.as_deref())?;
            macos::disable_secure_web_proxy(&name)?;
            info!(service = %name, "disabled macOS system HTTPS proxy");
            Ok(())
        }
        Commands::Service { action } => match action {
            ServiceAction::Install { args } => {
                let path = launchd::install(&args)?;
                info!(plist = %path.display(), "installed and loaded launchd agent");
                Ok(())
            }
            ServiceAction::Uninstall => {
                launchd::uninstall()?;
                info!("uninstalled launchd agent");
                Ok(())
            }
            ServiceAction::Status => {
                println!("{}", launchd::status()?);
                Ok(())
            }
        },
        Commands::Doctor => diagnostics::run_doctor(upstreams, dpi_chunk_size).await,
        Commands::Bench { domain, rounds } => {
            diagnostics::run_bench(upstreams, &domain, rounds).await
        }
    }
}
